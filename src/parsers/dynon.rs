use crate::schema::*;
use crate::units::*;
use arrow::compute::concat_batches;
use arrow::csv::ReaderBuilder;
use arrow::datatypes::{DataType, Field, FieldRef, Schema, SchemaBuilder, SchemaRef};
use arrow::record_batch::RecordBatch;
use log::{error, info, trace, warn};
use regex::{Regex, RegexSet};
use std::collections::HashMap;
use std::io::BufRead;
use std::sync::LazyLock;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DynonParserError {
    #[error("I/O error reading input")]
    Io(#[from] std::io::Error),

    #[error("not a Dynon file: expected first column \"Session Time\", found {found:?}")]
    NotDynon { found: String },

    #[error("Could not read header from file")]
    NoHeader,

    #[error("Could not parse column {0:?}")]
    CannotParseColumn(String),

    #[error("unrecognized unit {unit:?}")]
    UnknownUnit { unit: String },

    #[error("bad session time on line {line}")]
    BadSessionTime {
        line: usize,
        #[source]
        source: std::num::ParseFloatError,
    },

    #[error(transparent)]
    Arrow(#[from] arrow::error::ArrowError),
}

pub fn try_parse_dynon(
    mut reader: &mut impl BufRead,
) -> Result<Vec<RecordBatch>, DynonParserError> {
    trace!("Reading header");
    let (schema, num_fields, columns_to_parse) = parse_header(&mut reader)?;
    let schema: SchemaRef = schema.into();
    trace!("Read header, constructing CSV reader");
    trace!("Schema: {schema}, metadata: {:?}", schema.metadata());
    trace!("Columns to parse: {:?}", columns_to_parse);
    let record_batches = parse_csv(&mut reader, &schema, num_fields, columns_to_parse)?;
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

fn parse_header(
    file_buf: &mut impl BufRead,
) -> Result<(Schema, usize, Vec<usize>), DynonParserError> {
    let mut lines = file_buf.lines();

    let header = match lines.next() {
        Some(Ok(header)) => header,
        Some(Err(error)) => return Err(DynonParserError::Io(error)),
        None => {
            return Err(DynonParserError::NoHeader);
        }
    };

    let num_fields = header.matches(',').count() + 1;

    let fields = header.split(',').map(|s| s.trim());
    let mut fields_to_parse: Vec<usize> = Vec::new();

    let mut schema_builder = SchemaBuilder::new();
    schema_builder.metadata_mut().insert("vendor", "Dynon");
    for (i, f) in fields.enumerate() {
        if i == 0 && f != "Session Time" {
            return Err(DynonParserError::NotDynon {
                found: f.to_string(),
            });
        }
        if f.is_empty() {
            continue;
        }
        let field = match field_from_header(f)? {
            FieldKind::Parsed(f) => f,
            FieldKind::UnknownUnit(f) => {
                warn!(
                    "Could not parse unit {:?} for {}",
                    f.metadata().get("unit_raw"),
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
    Ok((schema_builder.finish(), num_fields, fields_to_parse))
}

enum ColumnKind {
    Parsed(DataType),
    Skipped,
    Unknown,
}

enum UnitKind {
    Unit(Measurement),
    NoUnit,
    UnknownUnit,
}

fn field_from_header(field_header: &str) -> Result<FieldKind, DynonParserError> {
    trace!("Parsing {field_header}");
    let Some((field_name, unit_str)) = split_name_and_unit_for_field(field_header) else {
        return Err(DynonParserError::CannotParseColumn(
            field_header.to_string(),
        ));
    };
    let data_type = match get_datatype_for_field(field_name) {
        ColumnKind::Unknown => {
            error!("Unknown column {field_name}");
            return Ok(FieldKind::Unknown);
        }
        ColumnKind::Skipped => return Ok(FieldKind::Skipped),
        ColumnKind::Parsed(data_type) => data_type,
    };
    let mut field = Field::new(field_name, data_type, field_name != "Session Time");
    let unit: Option<Measurement> = match unit_str {
        Some(unit_str) => match parse_unit_str(unit_str) {
            UnitKind::Unit(unit) => Some(unit),
            UnitKind::NoUnit => None,
            UnitKind::UnknownUnit => {
                field.metadata_mut().insert("unit_raw", unit_str);
                return Ok(FieldKind::UnknownUnit(field));
            }
        },
        None => infer_implicit_unit_for_field(field_name),
    };
    if let Some(unit) = unit {
        field.metadata_mut().insert("unit", unit.as_str());
    }
    Ok(FieldKind::Parsed(field))
}

fn split_name_and_unit_for_field(field: &str) -> Option<(&str, Option<&str>)> {
    static SPLIT_REGEX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*?)\s*(?:\((.*?)\))?$").unwrap());
    let captures = SPLIT_REGEX.captures(field).unwrap();
    assert!(captures.len() <= 3, "Assertion {} <= 3", captures.len());
    let field_name: &str = captures.get(1)?.as_str();
    let unit: Option<&str> = captures.get(2).map(|m| m.as_str());
    Some((field_name, unit))
}

fn parse_unit_str(unit_str: &str) -> UnitKind {
    match unit_str {
        "deg" => UnitKind::Unit(Measurement::Angle(AngleUnit::Degree)),
        "feet" => UnitKind::Unit(Measurement::Length(LengthUnit::Foot)),
        "ft" => UnitKind::Unit(Measurement::Length(LengthUnit::Foot)),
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
        "Sensor V" => UnitKind::Unit(Measurement::ElectricPotential(ElectricPotentialUnit::Volt)),
        "V" => UnitKind::Unit(Measurement::ElectricPotential(ElectricPotentialUnit::Volt)),
        "steps" | "octal" | "bool" => UnitKind::NoUnit,
        _ => UnitKind::UnknownUnit,
    }
}

fn get_datatype_for_field(field_name: &str) -> ColumnKind {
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

    static COLUMN_DATATYPE_REGEXES: LazyLock<Vec<(Regex, DataType)>> = LazyLock::new(|| {
        vec![
            (
                Regex::new(r"^AP (Roll|Pitch|Yaw) (Force|Position)$").unwrap(),
                DataType::Int16,
            ),
            (
                Regex::new(r"^AP (Roll|Pitch|Yaw) Slip$").unwrap(),
                DataType::UInt8,
            ),
            (Regex::new(r"^RPM [LR]$").unwrap(), DataType::UInt16),
            (
                Regex::new(r"^(Total )?Fuel Flow( \d+)?$").unwrap(),
                SINGLE_DECIMAL_TYPE,
            ),
            (
                Regex::new(r"^Fuel Level [LR]$").unwrap(),
                SINGLE_DECIMAL_TYPE,
            ),
            (Regex::new(r"^Volts \d+$").unwrap(), SINGLE_DECIMAL_TYPE),
            (Regex::new(r"^(CHT|EGT) \d+$").unwrap(), DataType::Int16),
        ]
    });

    let data_type = match field_name {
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
        | "EGT Leaning State" => return ColumnKind::Skipped,
        "Session Time" | "Lateral Accel" => Some(DOUBLE_DECIMAL_TYPE),
        "Latitude" | "Longitude" => Some(LAT_LONG_TYPE),
        "GPS Altitude" | "Pressure Altitude" => Some(DataType::Int32),
        "Ground Speed" | "Indicated Airspeed" | "True Airspeed" | "Turn Rate"
        | "Vertical Speed" => Some(SPEED_TYPE),
        "Ground Track" | "Magnetic Heading" | "Mag Var" | "Pitch" | "Roll" => {
            Some(COMPASS_HEADING_TYPE)
        }
        "Vertical Accel" | "Manifold Pressure" | "Fuel Pressure" | "Fuel Remaining" | "Amps"
        | "Hobbs Time" | "Tach Time" => Some(SINGLE_DECIMAL_TYPE),
        "AP Engaged" | "AP Roll Mode" => Some(DataType::UInt8),
        "Oil Pressure" | "Oil Temp" => Some(DataType::Int16),
        "Percent Power" => Some(DataType::UInt8),
        "GPS Date & Time" => Some(DataType::Timestamp(
            arrow::datatypes::TimeUnit::Second,
            Some("UTC".into()),
        )),
        _ => {
            if SKIP_REGEXES.is_match(field_name) {
                return ColumnKind::Skipped;
            }
            COLUMN_DATATYPE_REGEXES
                .iter()
                .find(|(re, _)| re.is_match(field_name))
                .map(|(_, data_type)| data_type.clone())
        }
    };
    let Some(data_type) = data_type else {
        return ColumnKind::Unknown;
    };

    ColumnKind::Parsed(data_type)
}

fn infer_implicit_unit_for_field(field_name: &str) -> Option<Measurement> {
    static COLUMN_IMPLICIT_UNIT: LazyLock<HashMap<&str, Measurement>> = LazyLock::new(|| {
        HashMap::from([(
            "Amps",
            Measurement::ElectricCurrent(ElectricCurrentUnit::Ampere),
        )])
    });

    static COLUMN_IMPLICIT_UNIT_REGEXES: LazyLock<Vec<(Regex, Measurement)>> =
        LazyLock::new(|| {
            vec![
                (
                    Regex::new(r"^(Hobbs|Tach|Session) Time$").unwrap(),
                    Measurement::Time(TimeUnit::Second),
                ),
                (
                    Regex::new(r"^RPM [LR]$").unwrap(),
                    Measurement::AngularVelocity(AngularVelocityUnit::RevolutionPerMinute),
                ),
                (
                    Regex::new(r"^Volts \d+$").unwrap(),
                    Measurement::ElectricPotential(ElectricPotentialUnit::Volt),
                ),
            ]
        });

    if let Some(unit) = COLUMN_IMPLICIT_UNIT.get(field_name) {
        return Some(*unit);
    }

    COLUMN_IMPLICIT_UNIT_REGEXES
        .iter()
        .find(|(re, _)| re.is_match(field_name))
        .map(|(_, unit)| *unit)
}

fn parse_csv(
    file_buf: &mut impl BufRead,
    schema: &SchemaRef,
    num_fields: usize,
    fields_to_parse: Vec<usize>,
) -> Result<Vec<RecordBatch>, DynonParserError> {
    let mut csv_decoder = get_csv_decoder(schema, num_fields, fields_to_parse);
    let num_commas = num_fields - 1;
    let mut record_batches: Vec<RecordBatch> = Vec::new();

    let mut pending_records: Vec<RecordBatch> = Vec::new();

    let mut prev_session_time: f32 = 0.0;
    for (index, line_) in file_buf.lines().enumerate().map(|(i, l)| (i + 2, l)) {
        let line = line_?;
        if line.matches(',').count() != num_commas {
            trace!("Skipping incomplete line at index {index}");
            continue;
        }

        let session_time = line
            .split(',')
            .next()
            .unwrap()
            .parse::<f32>()
            .map_err(|source| DynonParserError::BadSessionTime {
                line: index,
                source,
            })?;
        if session_time < prev_session_time {
            trace!(
                "System time rollback found at line {index}, {prev_session_time} ⇒ {session_time}, flushing records"
            );
            flush_csv_decoder(&mut csv_decoder, &mut pending_records, &mut record_batches)?;
            trace!("Flush complete, RecordBatch created");
        }
        prev_session_time = session_time;

        if csv_decoder.capacity() == 0 {
            trace!("CSV decoder full, flushing");
            pending_records.push(csv_decoder.flush()?.unwrap());
        }

        let consumed = csv_decoder.decode(line.as_bytes())?;
        debug_assert_eq!(consumed, line.len());
        let consumed = csv_decoder.decode(b"\n")?;
        debug_assert_eq!(consumed, 1);
    }

    flush_csv_decoder(&mut csv_decoder, &mut pending_records, &mut record_batches)?;
    Ok(record_batches)
}

fn get_csv_decoder(
    schema: &SchemaRef,
    num_fields: usize,
    fields_to_parse: Vec<usize>,
) -> arrow::csv::reader::Decoder {
    // The size of fields should match the size of the vector of fields to be parsed.
    assert_eq!(schema.fields().len(), fields_to_parse.len());

    // Allocate 16k rows of capacity.
    const BUFFER_SIZE: usize = 16 * 1024;

    // Construct a new schema that's padded to the maximum number of fields
    let mut padded_fields: Vec<FieldRef> = (0..num_fields)
        .map(|i| Field::new(format!("_pad_{i}"), DataType::Null, true).into())
        .collect();
    for (i, f) in fields_to_parse.iter().zip(schema.fields().iter()) {
        padded_fields[*i] = f.clone();
    }

    let padded_schema: SchemaRef = Schema::new(padded_fields).into();
    ReaderBuilder::new(padded_schema)
        .with_header(false)
        .with_batch_size(BUFFER_SIZE)
        .with_projection(fields_to_parse)
        .build_decoder()
}

fn flush_csv_decoder(
    csv_decoder: &mut arrow::csv::reader::Decoder,
    pending_records: &mut Vec<RecordBatch>,
    record_batches: &mut Vec<RecordBatch>,
) -> Result<(), DynonParserError> {
    trace!("Flushing CSV decoder");
    if let Some(opt_record) = csv_decoder.flush()? {
        pending_records.push(opt_record);
    }
    if !pending_records.is_empty() {
        record_batches.push(concat_batches(
            &pending_records[0].schema(),
            &*pending_records,
        )?);
        pending_records.clear();
    } else {
        warn!("No data found, record was not added");
    }
    Ok(())
}
