use super::parser::{Parser, ParserError, ParserOutcome};
use crate::schema::*;
use crate::units::*;
use arrow::compute::concat_batches;
use arrow::csv::reader::{Decoder, ReaderBuilder};
use arrow::datatypes::{DataType, Field, FieldRef, Schema, SchemaRef};
use arrow::record_batch::RecordBatch;
use log::{info, trace, warn};
use regex::Regex;
use std::io::BufRead;

#[derive(Debug)]
pub(super) enum ParseHeaderOutcome {
    Parsed((Header, usize)),
    NotThisFormat,
}

#[derive(Debug)]
pub(super) enum RowDecision {
    Parse,
    Skip,
    StartNewSession,
}

pub(super) trait CsvFormat: Send + Sync {
    type DataParserState: Default;

    fn name(&self) -> &'static str;

    fn parse_with_batch_size(
        &self,
        reader: &mut dyn BufRead,
        batch_size: usize,
    ) -> Result<ParserOutcome, Box<dyn std::error::Error + Send + Sync>> {
        trace!("Reading header");
        let (header, lines_parsed) = match self.parse_header(reader)? {
            ParseHeaderOutcome::Parsed(header) => header,
            ParseHeaderOutcome::NotThisFormat => return Ok(ParserOutcome::NotThisFormat),
        };
        let schema: SchemaRef = header.schema.clone();
        trace!("Read header, constructing CSV reader");
        trace!("Schema: {schema}, metadata: {:?}", schema.metadata());
        trace!("Fields to parse: {:?}", header.fields_to_parse);
        let record_batches = self.parse_data(reader, &header, lines_parsed + 1, batch_size)?;
        info!("File parsed, {} sessions detected", record_batches.len());
        Ok(ParserOutcome::Parsed(record_batches))
    }

    fn parse_header(
        &self,
        reader: &mut dyn BufRead,
    ) -> Result<ParseHeaderOutcome, Box<dyn std::error::Error + Send + Sync>>;

    fn parse_data(
        &self,
        reader: &mut dyn BufRead,
        header: &Header,
        starting_line_no: usize,
        batch_size: usize,
    ) -> Result<Vec<RecordBatch>, Box<dyn std::error::Error + Send + Sync>> {
        let num_commas = header.num_fields - 1;
        let mut session_builder = SessionBuilder::new(header, batch_size);
        let mut parser_state = Self::DataParserState::default();

        let mut skipped_lines: usize = 0;
        for (line_no, line) in (starting_line_no..).zip(reader.lines()) {
            let line = line?;
            if line.matches(',').count() != num_commas {
                trace!("Skipping incomplete line {line_no}");
                skipped_lines += 1;
                continue;
            }
            match self.get_row_decision(&mut parser_state, line_no, &line)? {
                RowDecision::Parse => session_builder.push_line(&line)?,
                RowDecision::StartNewSession => {
                    session_builder.end_session()?;
                    session_builder.push_line(&line)?
                }
                RowDecision::Skip => {
                    trace!("Skipping line {line_no}");
                    skipped_lines += 1;
                    continue;
                }
            }
        }
        let sessions = session_builder.finish()?;

        // We can have up to one broken line per session (at the end of the session).
        if skipped_lines > sessions.len() {
            warn!(
                "Skipped {skipped_lines} incomplete lines, found only {} sessions",
                sessions.len()
            );
        }
        Ok(sessions)
    }

    fn get_field(field_name: &str, unit: Option<&str>) -> Option<Field> {
        let formatted_field = match unit {
            Some(unit) => format!("{field_name} ({unit})"),
            None => field_name.to_string(),
        };
        let (data_type, opt_unit, nullable) = match Self::classify_column(field_name) {
            ColumnKind::Unknown => {
                warn!("Unknown field {formatted_field}, skipping");
                return None;
            }
            ColumnKind::Skipped => {
                trace!("Skipping field {formatted_field}");
                return None;
            }
            ColumnKind::Parsed(column_spec) => {
                trace!("Detected field {formatted_field}");
                (
                    column_spec.data_type,
                    column_spec.unit,
                    column_spec.nullable,
                )
            }
        };
        let mut field = Field::new(field_name, data_type, nullable);
        if let Some(raw_unit_str) = unit {
            field.metadata_mut().insert(RAW_UNIT_KEY, raw_unit_str);
        }
        let unit: Option<Measurement> = match unit {
            Some(unit) => {
                if opt_unit.is_some() {
                    warn!(
                        "Inferred unit {opt_unit:?} and explicit unit {unit:?} both provided, will attempt to use provided unit",
                    );
                }
                match Self::classify_unit(unit) {
                    UnitKind::Unit(unit) => Some(unit),
                    UnitKind::NoUnit => None,
                    UnitKind::UnknownUnit => {
                        warn!("Could not parse unit {unit} for {field_name}");
                        return Some(field);
                    }
                }
            }
            None => opt_unit,
        };
        if let Some(unit) = unit {
            field.metadata_mut().insert(UNIT_KEY, unit.as_str());
        }
        Some(field)
    }

    fn classify_column(field_name: &str) -> ColumnKind;

    fn classify_unit(unit: &str) -> UnitKind;

    fn get_row_decision(
        &self,
        parser_state: &mut Self::DataParserState,
        line_no: usize,
        line: &str,
    ) -> Result<RowDecision, Box<dyn std::error::Error + Send + Sync>>;
}

impl<T: CsvFormat> Parser for T {
    fn name(&self) -> &'static str {
        self.name()
    }

    fn parse(&self, reader: &mut dyn BufRead) -> Result<ParserOutcome, ParserError> {
        const BATCH_SIZE: usize = 16 * 1024;
        self.parse_with_batch_size(reader, BATCH_SIZE)
            .map_err(|e| ParserError::from_vendor(self.name(), e))
    }

    fn supported_extensions(&self) -> &'static [&'static str] {
        &["csv"]
    }
}

#[derive(Debug)]
pub(super) struct Header {
    pub schema: SchemaRef,
    pub num_fields: usize,
    pub fields_to_parse: Vec<usize>,
}

#[derive(Debug)]
struct SessionBuilder {
    decoder: Decoder,
    chunks: Vec<RecordBatch>,
    sessions: Vec<RecordBatch>,
}

impl SessionBuilder {
    fn new(header: &Header, batch_size: usize) -> Self {
        // The size of fields should match the size of the vector of fields to be parsed.
        assert_eq!(header.schema.fields().len(), header.fields_to_parse.len());

        // Construct a new schema that's padded to the maximum number of fields
        let mut padded_fields: Vec<FieldRef> = (0..header.num_fields)
            .map(|i| Field::new(format!("_pad_{i}"), DataType::Null, true).into())
            .collect();
        for (&i, f) in header
            .fields_to_parse
            .iter()
            .zip(header.schema.fields().iter())
        {
            padded_fields[i] = f.clone();
        }

        let padded_schema: SchemaRef = Schema::new(padded_fields).into();
        let decoder = ReaderBuilder::new(padded_schema)
            .with_header(false)
            .with_batch_size(batch_size)
            .with_projection(header.fields_to_parse.clone())
            .with_null_regex(Regex::new(r"^\s*$").unwrap())
            .build_decoder();
        Self {
            decoder,
            chunks: Vec::new(),
            sessions: Vec::new(),
        }
    }

    fn push_line(&mut self, line: &str) -> arrow::error::Result<()> {
        if self.decoder.capacity() == 0 {
            trace!("CSV decoder full, flushing");
            self.chunks.extend(self.decoder.flush()?);
        }
        let consumed = self.decoder.decode(line.as_bytes())?;
        debug_assert_eq!(consumed, line.len());
        let consumed = self.decoder.decode(b"\n")?;
        debug_assert_eq!(consumed, 1);
        Ok(())
    }

    fn end_session(&mut self) -> arrow::error::Result<()> {
        trace!("Flushing CSV decoder");
        if let Some(record) = self.decoder.flush()? {
            self.chunks.push(record);
        }
        if !self.chunks.is_empty() {
            self.sessions.push(concat_batches(
                &self.chunks[0].schema(),
                self.chunks.iter(),
            )?);
            self.chunks.clear();
        } else {
            warn!("No data found, record was not added");
        }
        Ok(())
    }

    fn finish(mut self) -> arrow::error::Result<Vec<RecordBatch>> {
        self.end_session()?;
        Ok(self.sessions)
    }
}

#[derive(Clone)]
pub(super) struct ColumnSpec {
    pub(super) data_type: DataType,
    pub(super) unit: Option<Measurement>,
    pub(super) nullable: bool,
}

impl ColumnSpec {
    pub(super) fn new(data_type: DataType) -> Self {
        Self {
            data_type,
            unit: None,
            nullable: true,
        }
    }

    pub(super) fn new_with_unit(data_type: DataType, unit: Measurement) -> Self {
        Self {
            data_type,
            unit: Some(unit),
            nullable: true,
        }
    }

    pub(super) fn new_not_null(data_type: DataType) -> Self {
        Self {
            data_type,
            unit: None,
            nullable: false,
        }
    }

    pub(super) fn new_not_null_with_unit(data_type: DataType, unit: Measurement) -> Self {
        Self {
            data_type,
            unit: Some(unit),
            nullable: false,
        }
    }
}

pub(super) enum UnitKind {
    Unit(Measurement),
    NoUnit,
    UnknownUnit,
}

pub(super) enum ColumnKind {
    Parsed(ColumnSpec),
    Skipped,
    Unknown,
}
