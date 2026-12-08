use crate::schema::*;
use crate::units::*;
use arrow::compute::concat_batches;
use arrow::csv::ReaderBuilder;
use arrow::csv::reader::Decoder;
use arrow::datatypes::{DataType, Field, FieldRef, Schema, SchemaBuilder, SchemaRef};
use arrow::record_batch::RecordBatch;
use log::{info, trace, warn};
use regex::{Regex, RegexSet};
use std::io::BufRead;
use std::sync::LazyLock;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DynonParserError {
    #[error("I/O error reading input")]
    Io(#[from] std::io::Error),

    #[error("not a Dynon file: expected first column \"{SESSION_TIME}\", found {found:?}")]
    NotDynon { found: String },

    #[error("Could not read header from file")]
    NoHeader,

    #[error("bad session time on line {line}")]
    BadSessionTime {
        line: usize,
        #[source]
        source: std::num::ParseFloatError,
    },

    #[error(transparent)]
    Arrow(#[from] arrow::error::ArrowError),
}

pub const SESSION_TIME: &str = "Session Time";
pub const DYNON_VENDOR: &str = "Dynon";

pub fn parse_as_dynon(reader: &mut impl BufRead) -> Result<Vec<RecordBatch>, DynonParserError> {
    // Batch 16k rows for reading at a time.
    const BATCH_SIZE: usize = 16 * 1024;
    parse_file(reader, BATCH_SIZE)
}

struct Header {
    schema: SchemaRef,
    num_fields: usize,
    fields_to_parse: Vec<usize>,
}

fn parse_file(
    reader: &mut impl BufRead,
    batch_size: usize,
) -> Result<Vec<RecordBatch>, DynonParserError> {
    trace!("Reading header");
    let header = parse_header(reader)?;
    let schema: SchemaRef = header.schema.clone();
    trace!("Read header, constructing CSV reader");
    trace!("Schema: {schema}, metadata: {:?}", schema.metadata());
    trace!("Fields to parse: {:?}", header.fields_to_parse);
    let record_batches = parse_csv(reader, &header, batch_size)?;
    info!(
        "Dynon file parsed, {} sessions detected",
        record_batches.len()
    );
    Ok(record_batches)
}

enum FieldKind {
    Parsed(Field),
    Skipped,
    Unknown,
    UnknownUnit(Field),
}

fn parse_header(file_buf: &mut impl BufRead) -> Result<Header, DynonParserError> {
    let mut lines = file_buf.lines();

    let header = lines.next().ok_or(DynonParserError::NoHeader)??;

    let num_fields = header.matches(',').count() + 1;
    let fields = header.split(',').map(|s| s.trim());
    let mut fields_to_parse: Vec<usize> = Vec::new();

    let mut schema_builder = SchemaBuilder::new();
    schema_builder
        .metadata_mut()
        .insert(VENDOR_KEY, DYNON_VENDOR);
    for (i, f) in fields.enumerate() {
        if i == 0 && f != SESSION_TIME {
            return Err(DynonParserError::NotDynon {
                found: f.chars().take(40).collect(),
            });
        }
        if f.is_empty() {
            continue;
        }
        let field = match field_from_header(f) {
            FieldKind::Parsed(f) => f,
            FieldKind::UnknownUnit(f) => {
                warn!(
                    "Could not parse unit {:?} for {}",
                    f.metadata().get(RAW_UNIT_KEY),
                    f.name()
                );
                f
            }
            FieldKind::Skipped => {
                trace!("Skipping {f}");
                continue;
            }
            FieldKind::Unknown => {
                warn!("Unknown field {f}, skipping");
                continue;
            }
        };
        schema_builder.push(field);
        fields_to_parse.push(i);
    }
    Ok(Header {
        schema: schema_builder.finish().into(),
        num_fields,
        fields_to_parse,
    })
}

#[derive(Clone)]
struct ColumnSpec {
    data_type: DataType,
    unit: Option<Measurement>,
}

enum UnitKind {
    Unit(Measurement),
    NoUnit,
    UnknownUnit,
}

enum ColumnKind {
    Parsed(ColumnSpec),
    Skipped,
    Unknown,
}

fn field_from_header(field_header: &str) -> FieldKind {
    trace!("Parsing {field_header}");
    let (field_name, unit_str) = split_name_and_unit(field_header);
    let (data_type, opt_unit) = match classify_column(field_name) {
        ColumnKind::Unknown => return FieldKind::Unknown,
        ColumnKind::Skipped => return FieldKind::Skipped,
        ColumnKind::Parsed(column_spec) => (column_spec.data_type, column_spec.unit),
    };
    let mut field = Field::new(field_name, data_type, field_name != SESSION_TIME);
    if let Some(raw_unit_str) = unit_str {
        field.metadata_mut().insert(RAW_UNIT_KEY, raw_unit_str);
    }
    let unit: Option<Measurement> = match unit_str {
        Some(unit_str) => {
            if opt_unit.is_some() {
                warn!(
                    "Inferred unit {:?} and explicit unit {:?} both provided, will attempt to use provided unit",
                    opt_unit, unit_str
                );
            }
            match parse_unit_str(unit_str) {
                UnitKind::Unit(unit) => Some(unit),
                UnitKind::NoUnit => None,
                UnitKind::UnknownUnit => return FieldKind::UnknownUnit(field),
            }
        }
        None => opt_unit,
    };
    if let Some(unit) = unit {
        field.metadata_mut().insert(UNIT_KEY, unit.as_str());
    }
    FieldKind::Parsed(field)
}

fn split_name_and_unit(field: &str) -> (&str, Option<&str>) {
    match field.strip_suffix(')').and_then(|s| s.rsplit_once('(')) {
        Some((name, unit)) => (name.trim_end(), Some(unit)),
        None => (field, None),
    }
}

fn parse_unit_str(unit_str: &str) -> UnitKind {
    match unit_str {
        "deg" => UnitKind::Unit(Measurement::Angle(AngleUnit::Degree)),
        "feet" | "ft" => UnitKind::Unit(Measurement::Length(LengthUnit::Foot)),
        "NM" => UnitKind::Unit(Measurement::Length(LengthUnit::NauticalMile)),
        "knots" => UnitKind::Unit(Measurement::Velocity(VelocityUnit::Knot)),
        "ft/min" => UnitKind::Unit(Measurement::Velocity(VelocityUnit::FootPerMinute)),
        "deg/s" => UnitKind::Unit(Measurement::AngularVelocity(
            AngularVelocityUnit::DegreePerSecond,
        )),
        "g" => UnitKind::Unit(Measurement::Acceleration(AccelerationUnit::StandardGravity)),
        "%" => UnitKind::Unit(Measurement::Ratio(RatioUnit::Percent)),
        "deg C" => UnitKind::Unit(Measurement::Temperature(TemperatureUnit::DegreeCelsius)),
        "deg F" => UnitKind::Unit(Measurement::Temperature(TemperatureUnit::DegreeFahrenheit)),
        "inHg" => UnitKind::Unit(Measurement::Pressure(PressureUnit::InchOfMercury)),
        "PSI" => UnitKind::Unit(Measurement::Pressure(PressureUnit::PoundForcePerSquareInch)),
        "gal/hr" => UnitKind::Unit(Measurement::VolumeRate(VolumeRateUnit::GallonPerHour)),
        "gal" => UnitKind::Unit(Measurement::Volume(VolumeUnit::Gallon)),
        "Sensor V" | "V" => {
            UnitKind::Unit(Measurement::ElectricPotential(ElectricPotentialUnit::Volt))
        }
        "steps" | "octal" | "bool" => UnitKind::NoUnit,
        _ => UnitKind::UnknownUnit,
    }
}

fn classify_column(field_name: &str) -> ColumnKind {
    fn classify_column_by_pattern(field_name: &str) -> ColumnKind {
        static SKIP_REGEXES: LazyLock<RegexSet> = LazyLock::new(|| {
            RegexSet::new(vec![
                r"^CDI.+$",
                r"^Transponder.+$",
                r"^Thermocouple.+$",
                r"^GP Input.+$",
                r"^(LEFT|RIGHT) LEVEL$",
                r"^OIL (PRESSURE|TEMPERATURE)$",
            ])
            .unwrap()
        });

        static COLUMN_REGEXES: LazyLock<Vec<(Regex, ColumnSpec)>> = LazyLock::new(|| {
            vec![
                (
                    Regex::new(r"^AP (Roll|Pitch|Yaw) (Force|Position)$").unwrap(),
                    ColumnSpec {
                        data_type: DataType::Int16,
                        unit: None,
                    },
                ),
                (
                    Regex::new(r"^AP (Roll|Pitch|Yaw) Slip$").unwrap(),
                    ColumnSpec {
                        data_type: DataType::UInt8,
                        unit: None,
                    },
                ),
                (
                    Regex::new(r"^RPM [LR]$").unwrap(),
                    ColumnSpec {
                        data_type: DataType::UInt16,
                        unit: Some(Measurement::AngularVelocity(
                            AngularVelocityUnit::RevolutionPerMinute,
                        )),
                    },
                ),
                (
                    Regex::new(r"^(Total )?Fuel Flow( \d+)?$").unwrap(),
                    ColumnSpec {
                        data_type: SINGLE_DECIMAL_TYPE,
                        unit: None,
                    },
                ),
                (
                    Regex::new(r"^Fuel Level [LR]$").unwrap(),
                    ColumnSpec {
                        data_type: SINGLE_DECIMAL_TYPE,
                        unit: None,
                    },
                ),
                (
                    Regex::new(r"^Volts \d+$").unwrap(),
                    ColumnSpec {
                        data_type: SINGLE_DECIMAL_TYPE,
                        unit: Some(Measurement::ElectricPotential(ElectricPotentialUnit::Volt)),
                    },
                ),
                (
                    Regex::new(r"^(CHT|EGT) \d+$").unwrap(),
                    ColumnSpec {
                        data_type: DataType::Int16,
                        unit: None,
                    },
                ),
            ]
        });

        if SKIP_REGEXES.is_match(field_name) {
            return ColumnKind::Skipped;
        }
        let Some(column_spec) = COLUMN_REGEXES
            .iter()
            .find(|(re, _)| re.is_match(field_name))
            .map(|(_, cs)| cs)
        else {
            return ColumnKind::Unknown;
        };
        ColumnKind::Parsed(column_spec.clone())
    }

    match field_name {
        "GPS Fix Quality"
        | "Number of Satellites"
        | "Cross Track Error"
        | "Destination Waypoint ID"
        | "Range to Destination"
        | "Bearing to Destination"
        | "System Time"
        | "Angle of Attack"
        | "OAT"
        | "Barometer Setting"
        | "Density Altitude"
        | "Wind Direction"
        | "Wind Speed"
        | "Heading Bug"
        | "Altitude Bug"
        | "Airspeed Bug"
        | "Vertical Speed Bug"
        | "Course"
        | "Glideslope"
        | "ELEV POSITION"
        | "FLAPS POSITION"
        | "PHEAT CONTACT"
        | "FUEL PRESSURE"
        | "Contacts"
        | "EGT Leaning State" => ColumnKind::Skipped,
        SESSION_TIME => ColumnKind::Parsed(ColumnSpec {
            data_type: DOUBLE_DECIMAL_TYPE,
            unit: Some(Measurement::Time(TimeUnit::Second)),
        }),
        "Lateral Accel" => ColumnKind::Parsed(ColumnSpec {
            data_type: DOUBLE_DECIMAL_TYPE,
            unit: None,
        }),
        "Latitude" | "Longitude" => ColumnKind::Parsed(ColumnSpec {
            data_type: LAT_LONG_TYPE,
            unit: None,
        }),
        "GPS Altitude" | "Pressure Altitude" => ColumnKind::Parsed(ColumnSpec {
            data_type: DataType::Int32,
            unit: None,
        }),
        "Ground Speed" | "Indicated Airspeed" | "True Airspeed" | "Turn Rate"
        | "Vertical Speed" => ColumnKind::Parsed(ColumnSpec {
            data_type: RATE_TYPE,
            unit: None,
        }),
        "Ground Track" | "Magnetic Heading" | "Mag Var" | "Pitch" | "Roll" => {
            ColumnKind::Parsed(ColumnSpec {
                data_type: ANGLE_TYPE,
                unit: None,
            })
        }
        "Vertical Accel" | "Manifold Pressure" | "Fuel Pressure" | "Fuel Remaining" => {
            ColumnKind::Parsed(ColumnSpec {
                data_type: SINGLE_DECIMAL_TYPE,
                unit: None,
            })
        }
        "Amps" => ColumnKind::Parsed(ColumnSpec {
            data_type: SINGLE_DECIMAL_TYPE,
            unit: Some(Measurement::ElectricCurrent(ElectricCurrentUnit::Ampere)),
        }),
        "Hobbs Time" | "Tach Time" => ColumnKind::Parsed(ColumnSpec {
            data_type: SINGLE_DECIMAL_TYPE,
            unit: Some(Measurement::Time(TimeUnit::Hour)),
        }),
        "AP Engaged" | "AP Roll Mode" => ColumnKind::Parsed(ColumnSpec {
            data_type: DataType::UInt8,
            unit: None,
        }),
        "Oil Pressure" | "Oil Temp" => ColumnKind::Parsed(ColumnSpec {
            data_type: DataType::Int16,
            unit: None,
        }),
        "Percent Power" => ColumnKind::Parsed(ColumnSpec {
            data_type: DataType::UInt8,
            unit: Some(Measurement::Ratio(RatioUnit::Percent)),
        }),
        "GPS Date & Time" => ColumnKind::Parsed(ColumnSpec {
            data_type: DataType::Timestamp(arrow::datatypes::TimeUnit::Second, Some("UTC".into())),
            unit: None,
        }),
        _ => classify_column_by_pattern(field_name),
    }
}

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
            .build_decoder();
        SessionBuilder {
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

fn parse_csv(
    file_buf: &mut impl BufRead,
    header: &Header,
    batch_size: usize,
) -> Result<Vec<RecordBatch>, DynonParserError> {
    let num_commas = header.num_fields - 1;
    let mut session_builder = SessionBuilder::new(header, batch_size);

    let mut prev_session_time: f32 = 0.0;
    let mut skipped_lines: usize = 0;
    for (line_no, line) in (2..).zip(file_buf.lines()) {
        let line = line?;
        if line.matches(',').count() != num_commas {
            trace!("Skipping incomplete line {line_no}");
            skipped_lines += 1;
            continue;
        }
        let session_time = line
            .split(',')
            .next()
            .unwrap_or_default()
            .parse::<f32>()
            .map_err(|source| DynonParserError::BadSessionTime {
                line: line_no,
                source,
            })?;
        if session_time < prev_session_time {
            trace!(
                "Session time rollback found at line {line_no}, {prev_session_time} ⇒ {session_time}, flushing records"
            );
            session_builder.end_session()?;
            trace!("Flush complete, RecordBatch created");
        }
        prev_session_time = session_time;

        session_builder.push_line(line.as_str())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::AsArray;
    use arrow::datatypes::{Decimal32Type, TimestampSecondType};
    use std::io::Cursor;

    #[test]
    fn non_dynon_file_is_rejected() {
        let mut cursor = Cursor::new("Foo,Bar\n15,243.9");
        let err = parse_file(&mut cursor, 5).unwrap_err();
        match err {
            DynonParserError::NotDynon { found: f } => {
                assert_eq!(f, "Foo")
            }
            err => panic!("Incorrect error type, expected NotDynon, got {}", err),
        }
    }

    #[test]
    fn unknown_column_is_ignored() -> Result<(), DynonParserError> {
        let mut cursor = Cursor::new(
            "Session Time,Foo,Latitude (deg)\n0.06,aardvark,\n1.06,chameleon,47.32756\n",
        );
        let res = parse_file(&mut cursor, 5)?;
        assert_eq!(res.len(), 1);
        let res = &res[0];
        assert_eq!(
            res.schema()
                .fields()
                .iter()
                .map(|f| f.name())
                .collect::<Vec<&String>>(),
            vec![SESSION_TIME, "Latitude"]
        );
        assert_eq!(
            res.column_by_name(SESSION_TIME)
                .unwrap()
                .as_primitive::<Decimal32Type>()
                .iter()
                .map(|v| { v.expect("not null") })
                .collect::<Vec<i32>>(),
            vec![6, 106]
        );
        assert_eq!(
            res.column_by_name("Latitude")
                .unwrap()
                .as_primitive::<Decimal32Type>()
                .iter()
                .collect::<Vec<Option<i32>>>(),
            vec![None, Some(47_32756)]
        );
        Ok(())
    }

    #[test]
    fn session_time_rollback_starts_new_session() -> Result<(), DynonParserError> {
        let lines = concat!(
            "Session Time,GPS Date & Time,\n",
            "0.06,2026-12-03 12:06:01,\n",
            "1.24,2026-12-03 12:06:02,\n",
            "0.05,2026-12-15 17:36:53,\n",
            "1.06,2026-12-15 17:36:54,\n",
            "2.56,2026-12-15 17:36:56,\n",
        );
        let mut cursor = Cursor::new(lines);
        let res = parse_file(&mut cursor, 8)?;
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].num_rows(), 2);
        assert_eq!(res[1].num_rows(), 3);
        assert_eq!(
            res[0]
                .column(1)
                .as_primitive::<TimestampSecondType>()
                .value(0),
            1796299561
        );
        assert_eq!(
            res[1]
                .column(1)
                .as_primitive::<TimestampSecondType>()
                .value(0),
            1797356213
        );
        Ok(())
    }

    #[test]
    fn incomplete_lines_are_skipped() -> Result<(), DynonParserError> {
        let lines = concat!(
            "Session Time,Mag Var (deg),\n",
            "0.06,14.9,\n",
            "1.24,14.\n",
            "0.05,16.0,\n",
            "1.06,15.8,\n",
            "2.56,1\n",
        );
        let mut cursor = Cursor::new(lines);
        let res = parse_file(&mut cursor, 8)?;
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].num_rows(), 1);
        assert_eq!(res[1].num_rows(), 2);
        assert_eq!(
            res[0].column(1).as_primitive::<Decimal32Type>().value(0),
            149
        );
        assert_eq!(
            res[1].column(1).as_primitive::<Decimal32Type>().value(0),
            160
        );
        Ok(())
    }

    #[test]
    fn sample_dynon_file_parses_with_batching() -> Result<(), DynonParserError> {
        let mut cursor = Cursor::new(include_str!("../../tests/data/dynon-sample-1.csv"));
        let res = parse_file(&mut cursor, 4)?;
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].num_rows(), 8);
        assert_eq!(res[1].num_rows(), 2);
        Ok(())
    }
}
