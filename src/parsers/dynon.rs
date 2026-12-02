use crate::schema::*;
use crate::units::*;
use arrow::compute::concat_batches;
use arrow::csv::ReaderBuilder;
use arrow::datatypes::{DataType, Field, Schema, SchemaBuilder};
use arrow::record_batch::RecordBatch;
use regex::{Regex, RegexSet};
use spdlog::prelude::{debug, error, trace, warn};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::Deref;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DynonParseError {
    #[error("I/O error reading input")]
    Io(#[from] std::io::Error),

    #[error("not a Dynon file: expected first column \"Session Time\", found {found:?}")]
    NotDynon { found: String },

    #[error("Could not read header from file")]
    NoHeader,

    #[error("unknown column {0:?}")]
    UnknownColumn(String),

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

pub fn try_parse_dynon<P>(file_path: P) -> Result<Vec<RecordBatch>, DynonParseError>
where
    P: AsRef<Path> + std::fmt::Debug,
{
    let mut file_buf = open_file(&file_path)?;
    debug!("Reading header from {:?}", file_path);
    let (schema_, num_fields, columns_to_parse) = parse_header(&mut file_buf)?;
    let schema = Arc::new(schema_);
    debug!("Read header, constructing CSV reader");
    trace!("Schema: {schema}, metadata: {:?}", schema.metadata());
    trace!("Columns to parse: {:?}", &columns_to_parse);
    let record_batches = parse_csv(
        &mut file_buf,
        schema.clone(),
        num_fields,
        columns_to_parse.clone(),
    )?;
    trace!("CSV parsed, {:?} sessions detected", record_batches.len());
    Ok(record_batches)
}

fn open_file<P>(file_path: P) -> Result<BufReader<File>, DynonParseError>
where
    P: AsRef<Path>,
{
    let file = File::open(file_path)?;
    Ok(BufReader::new(file))
}

fn parse_header(
    file_buf: &mut BufReader<File>,
) -> Result<(Schema, usize, Vec<usize>), DynonParseError> {
    let mut lines = file_buf.lines();

    let header = match lines.next() {
        Some(Ok(header)) => header,
        Some(Err(error)) => return Err(DynonParseError::Io(error)),
        None => {
            return Err(DynonParseError::NoHeader);
        }
    };

    let num_fields = header.matches(',').count() + 1;

    let fields = header.split(',').map(|s| s.trim());
    let mut fields_to_parse: Vec<usize> = Vec::new();

    let mut schema_builder = SchemaBuilder::new();
    schema_builder.metadata_mut().insert("vendor", "Dynon");
    for (i, f) in fields.enumerate() {
        if i == 0 && f != "Session Time" {
            return Err(DynonParseError::NotDynon {
                found: f.to_string(),
            });
        }
        if f.is_empty() {
            continue;
        }
        let field_ = field_from_header(f);
        match field_ {
            Ok(Some(field)) => {
                schema_builder.push(field);
                fields_to_parse.push(i);
            }
            Ok(None) => {
                trace!("Skipping field {f}");
            }
            Err(e) => {
                error!("{e}");
                continue;
            }
        }
    }
    Ok((schema_builder.finish(), num_fields, fields_to_parse))
}

fn field_from_header(field_header: &str) -> Result<Option<Field>, DynonParseError> {
    trace!("Parsing {field_header}");
    let Some((field_name, unit_str)) = split_name_and_unit_for_field(field_header) else {
        return Err(DynonParseError::UnknownColumn(field_header.to_string()));
    };
    let Some(data_type) = get_datatype_for_field(field_name)? else {
        return Ok(None);
    };
    let mut field = Field::new(field_name, data_type, true);
    let unit: Option<Measurement> = match unit_str {
        Some(unit_str_) => parse_unit_str(unit_str_)?,
        None => infer_implicit_unit_for_field(field_name),
    };
    if let Some(unit_unwrapped) = unit {
        field.metadata_mut().insert("unit", unit_unwrapped.as_str());
    }
    Ok(Some(field))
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

fn parse_unit_str(unit_str: &str) -> Result<Option<Measurement>, DynonParseError> {
    static UNIT_PARSER_MAP: LazyLock<HashMap<&str, Measurement>> = LazyLock::new(|| {
        HashMap::from([
            ("deg", Measurement::Angle(AngleUnit::Degree)),
            ("feet", Measurement::Length(LengthUnit::Foot)),
            ("ft", Measurement::Length(LengthUnit::Foot)),
            ("NM", Measurement::Length(LengthUnit::NauticalMile)),
            ("knots", Measurement::Velocity(VelocityUnit::Knot)),
            ("ft/min", Measurement::Velocity(VelocityUnit::FootPerMinute)),
            (
                "deg/s",
                Measurement::AngularVelocity(AngularVelocityUnit::DegreePerSecond),
            ),
            (
                "g",
                Measurement::Acceleration(AccelerationUnit::StandardGravity),
            ),
            ("%", Measurement::Ratio(RatioUnit::Percent)),
            (
                "deg C",
                Measurement::Temperature(TemperatureUnit::DegreeCelsius),
            ),
            (
                "deg F",
                Measurement::Temperature(TemperatureUnit::DegreeFahrenheit),
            ),
            ("inHg", Measurement::Pressure(PressureUnit::InchOfMercury)),
            (
                "PSI",
                Measurement::Pressure(PressureUnit::PoundForcePerSquareInch),
            ),
            (
                "gal/hr",
                Measurement::VolumeRate(VolumeRateUnit::GallonPerHour),
            ),
            ("gal", Measurement::Volume(VolumeUnit::Gallon)),
            (
                "Sensor V",
                Measurement::ElectricPotential(ElectricPotentialUnit::Volt),
            ),
            (
                "V",
                Measurement::ElectricPotential(ElectricPotentialUnit::Volt),
            ),
        ])
    });

    static NON_UNIT_SET: LazyLock<HashSet<&str>> =
        LazyLock::new(|| HashSet::from(["steps", "octal", "bool"]));

    if let Some(&unit) = UNIT_PARSER_MAP.get(unit_str) {
        Ok(Some(unit))
    } else if NON_UNIT_SET.contains(unit_str) {
        Ok(None)
    } else {
        Err(DynonParseError::UnknownUnit {
            unit: unit_str.to_string(),
        })
    }
}

fn get_datatype_for_field(field_name: &str) -> Result<Option<DataType>, DynonParseError> {
    static COLUMN_DATATYPES: LazyLock<HashMap<&str, DataType>> = LazyLock::new(|| {
        HashMap::from([
            ("Session Time", DOUBLE_DECIMAL_TYPE),
            (
                "GPS Date & Time",
                DataType::Timestamp(arrow::datatypes::TimeUnit::Second, Some("UTC".into())),
            ),
            ("Latitude", LAT_LONG_TYPE),
            ("Longitude", LAT_LONG_TYPE),
            ("GPS Altitude", DataType::Int32),
            ("Pressure Altitude", DataType::Int32),
            ("Ground Speed", SPEED_TYPE),
            ("Indicated Airspeed", SPEED_TYPE),
            ("True Airspeed", SPEED_TYPE),
            ("Ground Track", COMPASS_HEADING_TYPE),
            ("Magnetic Heading", COMPASS_HEADING_TYPE),
            ("Mag Var", COMPASS_HEADING_TYPE),
            ("Pitch", COMPASS_HEADING_TYPE),
            ("Roll", COMPASS_HEADING_TYPE),
            ("Turn Rate", SPEED_TYPE),
            ("Lateral Accel", DOUBLE_DECIMAL_TYPE),
            ("Vertical Accel", SINGLE_DECIMAL_TYPE),
            ("Vertical Speed", SPEED_TYPE),
            ("AP Engaged", DataType::UInt8),
            ("AP Roll Mode", DataType::UInt8),
            ("Oil Pressure", DataType::Int16),
            ("Oil Temp", DataType::Int16),
            ("Manifold Pressure", SINGLE_DECIMAL_TYPE),
            ("Fuel Pressure", SINGLE_DECIMAL_TYPE),
            ("Fuel Remaining", SINGLE_DECIMAL_TYPE),
            ("Amps", SINGLE_DECIMAL_TYPE),
            ("Hobbs Time", SINGLE_DECIMAL_TYPE),
            ("Tach Time", SINGLE_DECIMAL_TYPE),
            ("Percent Power", DataType::UInt8),
        ])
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
                Regex::new(r"(Total )?Fuel Flow( \d+)?$").unwrap(),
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

    static SKIP_PARSE_COLUMNS: LazyLock<HashSet<&str>> = LazyLock::new(|| {
        HashSet::from([
            "GPS Fix Quality",
            "Number of Satellites",
            "Cross Track Error",
            "Destination Waypoint ID",
            "Range to Destination",
            "Bearing to Destination",
            "System Time",
            "Angle of Attack",
            "OAT",
            "Barometer Setting",
            "Density Altitude",
            "Wind Direction",
            "Wind Speed",
            "Heading Bug",
            "Altitude Bug",
            "Airspeed Bug",
            "Vertical Speed Bug",
            "Course",
            "Glideslope",
            "ELEV POSITION",
            "FLAPS POSITION",
            "PHEAT CONTACT",
            "FUEL PRESSURE",
            "Contacts",
            "EGT Leaning State",
        ])
    });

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

    if SKIP_PARSE_COLUMNS.contains(field_name) || SKIP_REGEXES.is_match(field_name) {
        return Ok(None);
    }
    if let Some(data_type) = COLUMN_DATATYPES.get(field_name).or_else(|| {
        COLUMN_DATATYPE_REGEXES
            .iter()
            .find(|(re, _)| re.is_match(field_name))
            .map(|(_, data_type)| data_type)
    }) {
        return Ok(Some(data_type.clone()));
    }

    Err(DynonParseError::UnknownColumn(field_name.to_string()))
}

fn infer_implicit_unit_for_field(field_name: &str) -> Option<Measurement> {
    static COLUMN_IMPLICIT_UNIT: LazyLock<HashMap<&str, Measurement>> = LazyLock::new(|| {
        HashMap::from([
            (
                "Hobbs Time",
                Measurement::Time(crate::units::TimeUnit::Hour),
            ),
            ("Tach Time", Measurement::Time(crate::units::TimeUnit::Hour)),
            (
                "Amps",
                Measurement::ElectricCurrent(ElectricCurrentUnit::Ampere),
            ),
        ])
    });

    static COLUMN_IMPLICIT_UNIT_REGEXES: LazyLock<Vec<(Regex, Measurement)>> =
        LazyLock::new(|| {
            vec![
                (
                    Regex::new(r"RPM [LR]").unwrap(),
                    Measurement::AngularVelocity(AngularVelocityUnit::RevolutionPerMinute),
                ),
                (
                    Regex::new(r"Volts \d+").unwrap(),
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
    file_buf: &mut BufReader<File>,
    schema: Arc<Schema>,
    num_fields: usize,
    fields_to_parse: Vec<usize>,
) -> Result<Vec<RecordBatch>, DynonParseError> {
    let mut csv_decoder = get_csv_decoder(&schema, num_fields, fields_to_parse);
    let num_commas = num_fields - 1;
    let mut record_batches: Vec<RecordBatch> = Vec::new();

    let mut pending_records: Vec<RecordBatch> = Vec::new();

    let mut prev_system_time: f32 = 0.0;
    for (index, line_) in file_buf.lines().enumerate().map(|(i, l)| (i + 2, l)) {
        let line = line_?;
        if line.matches(',').count() != num_commas {
            trace!("Skipping incomplete line at index {index}");
            continue;
        }

        let system_time = line
            .split(',')
            .next()
            .unwrap()
            .parse::<f32>()
            .map_err(|source| DynonParseError::BadSessionTime {
                line: index,
                source,
            })?;
        if system_time < prev_system_time {
            trace!(
                "System time rollback found at line {index}, {prev_system_time} ⇒ {system_time}, flushing records"
            );
            flush_csv_decoder(&mut csv_decoder, &mut pending_records, &mut record_batches)?;
            trace!("Flush complete, RecordBatch created");
        }
        prev_system_time = system_time;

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
    schema: &Arc<Schema>,
    num_fields: usize,
    fields_to_parse: Vec<usize>,
) -> arrow::csv::reader::Decoder {
    // The size of fields should match the size of the vector of fields to be parsed.
    assert_eq!(schema.fields().len(), fields_to_parse.len());

    // Allocate 16k rows of capacity.
    const BUFFER_SIZE: usize = 16 * 1024;

    // Construct a new schema that's padded to the maximum number of fields
    let mut padded_fields: Vec<Field> = (0..num_fields)
        .map(|i| Field::new(format!("_pad_{i}"), DataType::Null, true))
        .collect();
    for (i, f) in fields_to_parse.iter().zip(schema.fields().iter()) {
        padded_fields[*i] = f.deref().clone();
    }

    let padded_schema = Arc::new(Schema::new(padded_fields));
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
) -> Result<(), DynonParseError> {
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
