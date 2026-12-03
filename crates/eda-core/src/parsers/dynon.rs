use crate::schema::*;
use crate::units::*;
use arrow::compute::concat_batches;
use arrow::csv::ReaderBuilder;
use arrow::datatypes::{DataType, Field, FieldRef, Schema, SchemaBuilder, SchemaRef};
use arrow::record_batch::RecordBatch;
use log::{info, trace, warn};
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

    #[error("bad session time on line {line}")]
    BadSessionTime {
        line: usize,
        #[source]
        source: std::num::ParseFloatError,
    },

    #[error(transparent)]
    Arrow(#[from] arrow::error::ArrowError),
}

pub fn try_parse_dynon(reader: &mut impl BufRead) -> Result<Vec<RecordBatch>, DynonParserError> {
    // Batch 16k rows for reading at a time.
    const BATCH_SIZE: usize = 16 * 1024;
    try_parse(reader, BATCH_SIZE)
}

fn try_parse(
    reader: &mut impl BufRead,
    batch_size: usize,
) -> Result<Vec<RecordBatch>, DynonParserError> {
    trace!("Reading header");
    let (schema, num_fields, columns_to_parse) = parse_header(reader)?;
    let schema: SchemaRef = schema.into();
    trace!("Read header, constructing CSV reader");
    trace!("Schema: {schema}, metadata: {:?}", schema.metadata());
    trace!("Columns to parse: {:?}", columns_to_parse);
    let record_batches = parse_csv(reader, &schema, num_fields, columns_to_parse, batch_size)?;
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

fn field_from_header(field_header: &str) -> FieldKind {
    trace!("Parsing {field_header}");
    let (field_name, unit_str) = split_name_and_unit(field_header);
    let data_type = match classify_column(field_name) {
        ColumnKind::Unknown => return FieldKind::Unknown,
        ColumnKind::Skipped => return FieldKind::Skipped,
        ColumnKind::Parsed(data_type) => data_type,
    };
    let mut field = Field::new(field_name, data_type, field_name != "Session Time");
    let unit: Option<Measurement> = match unit_str {
        Some(unit_str) => match parse_unit_str(unit_str) {
            UnitKind::Unit(unit) => Some(unit),
            UnitKind::NoUnit => None,
            UnitKind::UnknownUnit => {
                field.metadata_mut().insert("unit_raw", unit_str);
                return FieldKind::UnknownUnit(field);
            }
        },
        None => infer_implicit_unit_for_field(field_name),
    };
    if let Some(unit) = unit {
        field.metadata_mut().insert("unit", unit.as_str());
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

fn classify_column(field_name: &str) -> ColumnKind {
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
        | "Vertical Speed" => Some(RATE_TYPE),
        "Ground Track" | "Magnetic Heading" | "Mag Var" | "Pitch" | "Roll" => Some(ANGLE_TYPE),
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
    batch_size: usize,
) -> Result<Vec<RecordBatch>, DynonParserError> {
    let mut csv_decoder = get_csv_decoder(schema, num_fields, fields_to_parse, batch_size);
    let num_commas = num_fields - 1;
    let mut record_batches: Vec<RecordBatch> = Vec::new();

    let mut pending_records: Vec<RecordBatch> = Vec::new();

    let mut prev_session_time: f32 = 0.0;
    let mut skipped_lines: usize = 0;
    for (index, line) in file_buf.lines().enumerate().map(|(i, l)| (i + 2, l)) {
        let line = line?;
        if line.matches(',').count() != num_commas {
            trace!("Skipping incomplete line {index}");
            skipped_lines += 1;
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
                "Session time rollback found at line {index}, {prev_session_time} ⇒ {session_time}, flushing records"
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
    if skipped_lines > record_batches.len() {
        warn!(
            "Skipped {skipped_lines} incomplete lines, found only {} sessions",
            record_batches.len()
        );
    }
    Ok(record_batches)
}

fn get_csv_decoder(
    schema: &SchemaRef,
    num_fields: usize,
    fields_to_parse: Vec<usize>,
    batch_size: usize,
) -> arrow::csv::reader::Decoder {
    // The size of fields should match the size of the vector of fields to be parsed.
    assert_eq!(schema.fields().len(), fields_to_parse.len());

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
        .with_batch_size(batch_size)
        .with_projection(fields_to_parse)
        .build_decoder()
}

fn flush_csv_decoder(
    csv_decoder: &mut arrow::csv::reader::Decoder,
    pending_records: &mut Vec<RecordBatch>,
    record_batches: &mut Vec<RecordBatch>,
) -> Result<(), DynonParserError> {
    trace!("Flushing CSV decoder");
    if let Some(record) = csv_decoder.flush()? {
        pending_records.push(record);
    }
    if !pending_records.is_empty() {
        record_batches.push(concat_batches(
            &pending_records[0].schema(),
            pending_records.iter(),
        )?);
        pending_records.clear();
    } else {
        warn!("No data found, record was not added");
    }
    Ok(())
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
        let res = try_parse(&mut cursor, 5);
        assert!(res.is_err());
        match res.err().unwrap() {
            DynonParserError::NotDynon { found: f } => {
                assert_eq!(f, "Foo")
            }
            err @ _ => panic!("Incorrect error type, expected NotDynon, got {}", err),
        }
    }

    #[test]
    fn unknown_column_is_ignored() -> Result<(), DynonParserError> {
        let mut cursor = Cursor::new(
            "Session Time,Foo,Latitude (deg)\n0.06,aardvark,\n1.06,chameleon,47.32756\n",
        );
        let res = try_parse(&mut cursor, 5)?;
        assert_eq!(res.len(), 1);
        let res = &res[0];
        assert_eq!(
            res.schema()
                .fields()
                .iter()
                .map(|f| f.name())
                .collect::<Vec<&String>>(),
            vec!["Session Time", "Latitude"]
        );
        assert_eq!(
            res.column_by_name("Session Time")
                .unwrap()
                .as_primitive::<Decimal32Type>()
                .iter()
                .map(|v| {
                    assert_ne!(v, None);
                    v.unwrap()
                })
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
        let res = try_parse(&mut cursor, 8)?;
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
        let res = try_parse(&mut cursor, 8)?;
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
        let mut cursor = Cursor::new(
            r#"Session Time,GPS Fix Quality,Number of Satellites,GPS Date & Time,Latitude (deg),Longitude (deg),GPS Altitude (feet),Ground Speed (knots),Ground Track (deg),Mag Var (deg),Cross Track Error (NM),Destination Waypoint ID,Range to Destination (NM),Bearing to Destination (deg),System Time,Pitch (deg),Roll (deg),Magnetic Heading (deg),Indicated Airspeed (knots),Pressure Altitude (ft),Turn Rate (deg/s),Lateral Accel (g),Vertical Accel(g),Angle of Attack (%),Vertical Speed (ft/min),OAT (deg C),True Airspeed (knots),Barometer Setting (inHg),Density Altitude (ft),Wind Direction (deg),Wind Speed (knots),Heading Bug (deg),Altitude Bug (ft),Airspeed Bug (knots),Vertical Speed Bug (ft/min),Course (deg),CDI Source Type,CDI Source Port,CDI Scale (NM),CDI Deflection (%),Glideslope (%),AP Engaged,AP Roll Mode,AP Roll Force,AP Roll Position (steps),AP Roll Slip (bool),AP Pitch Force,AP Pitch Position (steps),AP Pitch Slip (bool),AP Yaw Force,AP Yaw Position,AP Yaw Slip (bool),Transponder Status,Transponder Reply (bool),Transponder Identing (bool),Transponder Code (octal),Oil Pressure (PSI),Oil Temp (deg C),RPM L,RPM R,Manifold Pressure (inHg),Fuel Flow 1 (gal/hr),Fuel Flow 2 (gal/hr),Total Fuel Flow (gal/hr),Fuel Pressure (PSI),Fuel Level L (gal),Fuel Level R (gal),Fuel Remaining (gal),Volts 1,Volts 2,Amps,Hobbs Time,Tach Time,CHT 6 (deg C),EGT 6 (deg C),CHT 5 (deg C),EGT 5 (deg C),CHT 4 (deg C),EGT 4 (deg C),CHT 3 (deg C),EGT 3 (deg C),CHT 2 (deg C),EGT 2 (deg C),CHT 1 (deg C),EGT 1 (deg C),Thermocouple 13 (deg C),Thermocouple 14 (deg C),ELEV POSITION (Sensor V),FLAPS POSITION (Sensor V),GP Input 3,FUEL PRESSURE (PSI),PHEAT CONTACT (V),GP Input 6,GP Input 7,GP Input 8,LEFT LEVEL (gal),RIGHT LEVEL (gal),OIL PRESSURE (PSI),OIL TEMPERATURE (deg C),GP Input 13,Contacts,Percent Power,EGT Leaning State,
2856.12,2,9,2026-06-21 01:17:19,+47.32740,-122.22526,58,0.1,90.6,-14.9,,,,,01:17:18,+3.1,-0.5,81.6,0.0,+4,-0.0,-0.01,+1.0,,+30,+21,0.0,30.01,+740,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.1,34.9,45.6,0.7,,-0.2,3720.7,6349.9,+112,+311,+124,+327,+132,+343,+125,+354,+130,+341,+130,+346,,,+4.995,+4.994,,,+4.995,,,,+29.1,+34.9,+0.0,+79.7,,,,,
2856.38,2,9,2026-06-21 01:17:19,+47.32740,-122.22526,58,0.1,90.6,-14.9,,,,,01:17:19,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.01,+1.0,,+24,+21,0.0,30.01,+740,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.1,35.1,45.6,0.7,,-0.2,3720.7,6349.9,+112,+311,+124,+326,+132,+342,+125,+354,+130,+341,+130,+345,,,+4.995,+4.994,,,+4.995,,,,+29.1,+35.1,+0.0,+79.7,,,,,
2856.62,2,9,2026-06-21 01:17:19,+47.32740,-122.22525,58,0.0,90.6,-14.9,,,,,01:17:19,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.01,+1.0,,+23,+21,0.0,30.01,+740,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.1,35.1,45.6,0.7,,-0.2,3720.7,6349.9,+112,+310,+124,+326,+132,+342,+125,+354,+130,+340,+130,+345,,,+4.995,+4.994,,,+4.995,,,,+29.1,+35.1,+0.0,+79.7,,,,,
2856.88,2,9,2026-06-21 01:17:19,+47.32740,-122.22525,58,0.0,90.6,-14.9,,,,,01:17:19,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.01,+1.0,,+18,+21,0.0,30.01,+740,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.2,35.1,45.6,0.7,,-0.2,3720.7,6349.9,+112,+310,+124,+326,+132,+341,+125,+353,+130,+340,+130,+344,,,+4.995,+4.994,,,+4.995,,,,+29.2,+35.1,+0.0,+79.8,,,,,
2857.12,2,9,2026-06-21 01:17:20,+47.32740,-122.22525,58,0.0,90.6,-14.9,,,,,01:17:19,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.01,+1.0,,+31,+21,0.0,30.01,+741,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.2,35.1,45.6,0.7,,-0.2,3720.7,6349.9,+112,+309,+124,+325,+132,+341,+125,+353,+130,+339,+129,+344,,,+4.995,+4.994,,,+4.995,,,,+29.2,+35.1,+0.0,+79.8,,,,,
2857.38,2,9,2026-06-21 01:17:20,+47.32740,-122.22525,57,0.1,90.6,-14.9,,,,,01:17:20,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.01,+1.0,,+39,+21,0.0,30.01,+741,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.2,35.1,45.6,0.7,,-0.2,3720.7,6349.9,+112,+309,+124,+325,+132,+341,+125,+353,+130,+339,+129,+343,,,+4.995,+4.994,,,+4.995,,,,+29.2,+35.1,+0.0,+79.8,,,,,
2857.62,2,9,2026-06-21 01:17:20,+47.32740,-122.22525,57,0.0,90.6,-14.9,,,,,01:17:20,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.01,+1.0,,+26,+21,0.0,30.01,+741,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.2,35.1,45.6,0.7,,-0.2,3720.7,6349.9,+112,+308,+124,+324,+132,+340,+125,+352,+130,+339,+129,+343,,,+4.995,+4.994,,,+4.995,,,,+29.2,+35.1,+0.0,+79.8,,,,,
2857.88,2,9,2026-06-21 01:17:20,+47.32740,-122.22525,57,0.1,90.6,-14.9,,,,,01:17:20,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.01,+1.0,,+30,+21,0.0,30.01,+741,,,234,+1100,,,,0,1,,,,,,,,,,,,,,,,,,,0,+80,0,0,29.9,0.0,,0.0,,29.2,35.1,45.6,0.7,,-0.2,3720.7,6349.9,+112,+308,+124,+324,+132,+340,+125,+352,+130,+338,+129,+342,,,+4.995,+4.994,,,+4.995,,,,+29.2,+35.1,+0.0,+79.8,,,,,
2858.12,2,9,2026-06-21 01:17:21,+47.32740,-122.22525,57,0.1,90.6,-14.9,,,,,01:17:20,+3.1,-0.5,81.7,0.0,+4,-0.0,-0.
0.06,,,,,,,,,+0.0,,,,,01:29:27,,,,,,,,,,,+23,,,,,,234,,102.0,-500,,0,1,,,,,,,,,,,,,,,,,,,,,,,,,,,,,,45.6,,,,3720.7,6349.9,,,,,,,,,,,,,,,,,,,,,,,,,,,,,,,
0.31,0,0,,,,,,,+0.0,,,,,01:29:27,,,,,,,,,,,+23,,,,,,234,,102.0,-500,,0,1,,,,,,,,,,,,,,,,,,,,,,,,,,,,,,45.6,,,,3720.7,6349.9,,,,,,,,,,,,,,,,,,,,,,,,,,,,,,,
"#,
        );
        let res = try_parse(&mut cursor, 4)?;
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].num_rows(), 8);
        assert_eq!(res[1].num_rows(), 2);
        Ok(())
    }
}
