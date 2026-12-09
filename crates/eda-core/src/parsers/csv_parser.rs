use arrow::compute::concat_batches;
use arrow::csv::reader::{Decoder, ReaderBuilder};
use arrow::datatypes::{DataType, Field, FieldRef, Schema, SchemaRef};
use arrow::record_batch::RecordBatch;
use log::{info, trace, warn};
use std::io::BufRead;

pub trait CsvParser {
    type Error: std::error::Error;

    fn parse(reader: &mut impl BufRead) -> Result<Vec<RecordBatch>, Self::Error> {
        const BATCH_SIZE: usize = 16 * 1024;
        Self::parse_with_batch_size(reader, BATCH_SIZE)
    }

    fn parse_with_batch_size(
        reader: &mut impl BufRead,
        batch_size: usize,
    ) -> Result<Vec<RecordBatch>, Self::Error> {
        trace!("Reading header");
        let header = Self::parse_header(reader)?;
        let schema: SchemaRef = header.schema.clone();
        trace!("Read header, constructing CSV reader");
        trace!("Schema: {schema}, metadata: {:?}", schema.metadata());
        trace!("Fields to parse: {:?}", header.fields_to_parse);
        let record_batches = Self::parse_data(reader, &header, batch_size)?;
        info!("File parsed, {} sessions detected", record_batches.len());
        Ok(record_batches)
    }

    fn parse_header(reader: &mut impl BufRead) -> Result<Header, Self::Error>;
    fn parse_data(
        reader: &mut impl BufRead,
        header: &Header,
        batch_size: usize,
    ) -> Result<Vec<RecordBatch>, Self::Error>;
}

pub struct Header {
    pub schema: SchemaRef,
    pub num_fields: usize,
    pub fields_to_parse: Vec<usize>,
}

pub struct SessionBuilder {
    decoder: Decoder,
    chunks: Vec<RecordBatch>,
    sessions: Vec<RecordBatch>,
}

impl SessionBuilder {
    pub fn new(header: &Header, batch_size: usize) -> Self {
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
            .build_decoder();
        Self {
            decoder,
            chunks: Vec::new(),
            sessions: Vec::new(),
        }
    }

    pub fn push_line(&mut self, line: &str) -> arrow::error::Result<()> {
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

    pub fn end_session(&mut self) -> arrow::error::Result<()> {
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

    pub fn finish(mut self) -> arrow::error::Result<Vec<RecordBatch>> {
        self.end_session()?;
        Ok(self.sessions)
    }
}
