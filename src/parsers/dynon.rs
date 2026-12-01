use crate::schema::*;
use crate::units::*;
use arrow::array::{Array, AsArray, Date64Array, Date64Builder, Decimal32Array};
use arrow::compute::concat_batches;
use arrow::csv::ReaderBuilder;
use arrow::datatypes::{DataType, Field, Metadata, Schema, SchemaBuilder};
use arrow::error::ArrowError;
use arrow::record_batch::RecordBatch;
use regex::Regex;
use spdlog::prelude::{debug, error, info, trace, warn};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::Deref;
use std::path::Path;
use std::sync::{Arc, LazyLock};

pub fn try_parse_dynon<P>(file_path: P) -> Result<Vec<RecordBatch>, Box<dyn std::error::Error>>
where
    P: AsRef<Path> + std::fmt::Debug,
{
    let mut file_buf = open_file(&file_path)?;
    debug!("Reading header from {:?}", file_path);
    let (schema_, num_fields, columns_to_parse) = parse_header(&mut file_buf)?;
    let schema = Arc::new(schema_);
    debug!("Read header, constructing CSV reader");
    trace!("Schema: {schema}");
    trace!("Columns to parse: {:?}", &columns_to_parse);
    let raw_record_batches = parse_csv(
        &mut file_buf,
        schema.clone(),
        num_fields,
        columns_to_parse.clone(),
    )?;
    trace!(
        "CSV parsed, {:?} sessions detected. Normalizing sessions",
        raw_record_batches.len()
    );
    let normalized_batches = normalize_record_batches(&raw_record_batches)?;
    trace!("Normalization complete");
    Ok(normalized_batches)
}

fn open_file<P>(file_path: P) -> std::io::Result<BufReader<File>>
where
    P: AsRef<Path>,
{
    let file = File::open(file_path)?;
    Ok(BufReader::new(file))
}

fn parse_header(file_buf: &mut BufReader<File>) -> std::io::Result<(Schema, usize, Vec<usize>)> {
    let mut lines = file_buf.lines();

    let Some(Ok(header)) = lines.next() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Could not read header from file",
        ));
    };
    let num_fields = header.matches(',').count() + 1;

    let fields = header.split(',').map(|s| s.trim());
    let mut fields_to_parse: Vec<usize> = Vec::new();

    let mut schema_builder = SchemaBuilder::new();
    for (i, f) in fields.enumerate() {
        if i == 0 && f != "Session Time" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Not a Dynon file, does not start with Session Time as the first field",
            ));
        }
        if f.is_empty() {
            continue;
        }
        let field_ = field_from_header(f);
        match field_ {
            Ok(field) => {
                if let Some(field_unwrapped) = field {
                    schema_builder.push(field_unwrapped);
                    fields_to_parse.push(i);
                } else {
                    trace!("Skipping field {f}");
                }
            }
            Err(e) => {
                error!("{e}");
                continue;
            }
        }
    }
    Ok((schema_builder.finish(), num_fields, fields_to_parse))
}

fn field_from_header(field_header: &str) -> Result<Option<Field>, String> {
    trace!("Parsing {field_header}");
    let Some((field_name, unit_str)) = split_name_and_unit_for_field(field_header) else {
        return Err(format!("Could not parse {field_header}"));
    };
    let unit: Option<Measurement> = match unit_str {
        Some(unit_str_) => parse_unit_str(unit_str_)?,
        None => infer_implicit_unit_for_field(field_name),
    };
    let mut meta = Metadata::new();
    if let Some(unit_unwrapped) = unit {
        meta.insert("unit", unit_unwrapped.as_str());
    }
    let Some(data_type) = get_datatype_for_field(field_name)? else {
        return Ok(None);
    };
    let mut field = Field::new(field_name, data_type, true);
    field.set_metadata(meta);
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

fn parse_unit_str(unit_str: &str) -> Result<Option<Measurement>, String> {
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
        Err(format!("Failed to parse unit {unit_str}"))
    }
}

fn get_datatype_for_field(field_name: &str) -> Result<Option<DataType>, String> {
    static COLUMN_DATATYPES: LazyLock<HashMap<&str, DataType>> = LazyLock::new(|| {
        HashMap::from([
            ("Session Time", DOUBLE_DECIMAL_TYPE),
            ("GPS Date & Time", DataType::Date64),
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
                Regex::new(r"AP (Roll|Pitch|Yaw) (Force|Position)").unwrap(),
                DataType::Int16,
            ),
            (
                Regex::new(r"AP (Roll|Pitch|Yaw) Slip").unwrap(),
                DataType::UInt8,
            ),
            (Regex::new(r"RPM [LR]").unwrap(), DataType::UInt16),
            (
                Regex::new(r"(Total )?Fuel Flow( \d+)?").unwrap(),
                SINGLE_DECIMAL_TYPE,
            ),
            (Regex::new(r"Fuel Level [LR]").unwrap(), SINGLE_DECIMAL_TYPE),
            (Regex::new(r"Volts \d+").unwrap(), SINGLE_DECIMAL_TYPE),
            (Regex::new(r"(CHT|EGT) \d+").unwrap(), DataType::Int16),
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

    static SKIP_REGEXES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
        vec![
            Regex::new(r"CDI.+").unwrap(),
            Regex::new(r"Transponder.+").unwrap(),
            Regex::new(r"Thermocouple.+").unwrap(),
            Regex::new(r"GP Input.+").unwrap(),
            Regex::new(r"(LEFT|RIGHT) LEVEL").unwrap(),
            Regex::new(r"OIL (PRESSURE|TEMPERATURE)").unwrap(),
        ]
    });

    if SKIP_PARSE_COLUMNS.contains(field_name)
        || SKIP_REGEXES.iter().any(|re| re.is_match(field_name))
    {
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

    Err(format!("Unknown field name {field_name}"))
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
) -> Result<Vec<RecordBatch>, Box<dyn std::error::Error>> {
    let mut csv_decoder = get_csv_decoder(&schema, num_fields, fields_to_parse);
    let num_commas = num_fields - 1;
    let mut record_batches: Vec<RecordBatch> = Vec::new();

    let mut pending_records: Vec<RecordBatch> = Vec::new();

    let mut prev_system_time: f32 = 0.0;
    for (index, line_) in file_buf.lines().enumerate() {
        let line = line_?;
        if line.matches(',').count() != num_commas {
            trace!("Skipping incomplete line at index {index}");
            continue;
        }

        let system_time = line.split(',').next().unwrap().parse::<f32>()?;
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

        csv_decoder.decode(line.as_bytes())?;
        csv_decoder.decode(b"\n")?;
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
) -> Result<(), ArrowError> {
    trace!("Flushing CSV decoder");
    pending_records.push(csv_decoder.flush()?.unwrap());
    record_batches.push(concat_batches(
        &pending_records[0].schema(),
        &*pending_records,
    )?);
    pending_records.clear();
    Ok(())
}

fn normalize_record_batches(
    pre_normalized_record_batches: &Vec<RecordBatch>,
) -> arrow::error::Result<Vec<RecordBatch>> {
    let mut normalized_record_batches: Vec<RecordBatch> = Vec::new();
    for (i, rb) in pre_normalized_record_batches.iter().enumerate() {
        trace!("Processing session {i}");
        let Some(session_time_col) = rb.column_by_name("Session Time") else {
            panic!("Something went wrong, Session Time not found in data record");
        };
        let Some(date_col) = rb.column_by_name("GPS Date & Time") else {
            panic!("Something went wrong, GPS Date & Time not found in data record");
        };
        trace!("Interpolating date and time for session {i}");
        let interpolated_date_col = Arc::new(interpolate_null_dates(
            session_time_col.as_primitive(),
            date_col.as_primitive(),
        ));
        trace!("Date interpolation completed, normalizing schema");

        let mut fields: Vec<Arc<Field>> = Vec::new();
        let mut columns: Vec<Arc<dyn Array>> = Vec::new();
        for (f, c) in rb.schema().fields().iter().zip(rb.columns().iter()) {
            if f.name() == "Session Time" {
                continue;
            } else if f.name() == "GPS Date & Time" {
                fields.push(Arc::new(f.as_ref().clone().with_name("Date & Time")));
                columns.push(interpolated_date_col.clone());
            } else {
                fields.push(f.clone());
                columns.push(c.clone());
            }
        }
        normalized_record_batches.push(RecordBatch::try_new(
            Arc::new(Schema::new(fields)),
            columns,
        )?);
        trace!("Finished processing session {i}");
    }
    Ok(normalized_record_batches)
}

fn interpolate_null_dates(session_time: &Decimal32Array, date: &Date64Array) -> Date64Array {
    let (m, c) = get_linear_fit_for_session_time_and_date(session_time, date);
    trace!("Using the following parameters for interpolating dates: ({m}, {c})");

    let mut date_builder = Date64Builder::new();

    for (s, d) in session_time.iter().zip(date.iter()) {
        if let Some(d_) = d {
            date_builder.append_value(d_);
        } else {
            let d_ = (m * (s.unwrap() as f64) + c) as i64;
            date_builder.append_value(d_);
        }
    }
    date_builder.finish()
}

fn get_linear_fit_for_session_time_and_date(
    session_time: &Decimal32Array,
    date: &Date64Array,
) -> (f64, f64) {
    let mut sum_s_d: f64 = 0.0;
    let mut sum_s: f64 = 0.0;
    let mut sum_s_sq: f64 = 0.0;
    let mut sum_d: f64 = 0.0;
    let mut not_null_count: usize = 0;
    let mut smallest_date: f64 = 0.0;
    for (s, d) in session_time.iter().zip(date.iter()) {
        if !d.is_none() {
            not_null_count = not_null_count + 1;
            let s_: f64 = s.unwrap() as f64;
            let mut d_: f64 = d.unwrap() as f64;
            if smallest_date == 0.0 {
                smallest_date = d_;
            }
            d_ = d_ - smallest_date;
            sum_s_d = sum_s_d + s_ * d_;
            sum_s = sum_s + s_;
            sum_s_sq = sum_s_sq + s_ * s_;
            sum_d = sum_d + d_;
        }
    }
    let n = not_null_count as f64;
    let m = (n * sum_s_d - sum_s * sum_d) / (n * sum_s_sq - sum_s * sum_s);
    let c = (sum_d - m * sum_s) / n + smallest_date;
    (m, c)
}
