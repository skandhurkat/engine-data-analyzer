use super::csv_parser::*;
use crate::schema::*;
use crate::units::*;
use arrow::datatypes::{DataType, Field, SchemaBuilder};
use log::{debug, trace, warn};
use regex::{Regex, RegexSet};
use std::io::BufRead;
use std::sync::LazyLock;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DynonParserError {
    #[error("Could not read header from file")]
    NoHeader,

    #[error("bad session time on line {line}")]
    BadSessionTime {
        line: usize,
        #[source]
        source: std::num::ParseFloatError,
    },
}

pub const SESSION_TIME: &str = "Session Time";
pub const DYNON_VENDOR: &str = "Dynon";

pub struct DynonFormat {}

pub(crate) struct DynonParserState {
    last_session_time: f32,
}

impl Default for DynonParserState {
    fn default() -> Self {
        DynonParserState {
            last_session_time: -1.0,
        }
    }
}

impl CsvFormat for DynonFormat {
    type DataParserState = DynonParserState;

    fn name(&self) -> &'static str {
        DYNON_VENDOR
    }

    fn parse_header(
        &self,
        reader: &mut dyn BufRead,
    ) -> Result<ParseHeaderOutcome, Box<dyn std::error::Error + Send + Sync>> {
        let mut lines = reader.lines();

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
                debug!(
                    "Not a Dynon file, expected the first column to be {SESSION_TIME}, got {:?}",
                    f
                );
                return Ok(ParseHeaderOutcome::NotThisFormat);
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
        Ok(ParseHeaderOutcome::Parsed((
            Header {
                schema: schema_builder.finish().into(),
                num_fields,
                fields_to_parse,
            },
            1,
        )))
    }

    fn get_row_decision(
        &self,
        parser_state: &mut DynonParserState,
        line_no: usize,
        line: &str,
    ) -> Result<RowDecision, Box<dyn std::error::Error + Send + Sync>> {
        let session_time = line
            .split(',')
            .next()
            .unwrap_or_default()
            .parse::<f32>()
            .map_err(|source| DynonParserError::BadSessionTime {
                line: line_no,
                source,
            })?;
        let previous_session_time = parser_state.last_session_time;
        parser_state.last_session_time = session_time;
        match previous_session_time.total_cmp(&session_time) {
            std::cmp::Ordering::Greater => {
                trace!(
                    "Session time rollback detected at line {line_no}: {previous_session_time} => {session_time}"
                );
                Ok(RowDecision::StartNewSession)
            }
            std::cmp::Ordering::Equal => {
                warn!(
                    "Session time at line {line_no} matches session time at previous line, skipping"
                );
                Ok(RowDecision::Skip)
            }
            std::cmp::Ordering::Less => Ok(RowDecision::Parse),
        }
    }
}

enum FieldKind {
    Parsed(Field),
    Skipped,
    Unknown,
    UnknownUnit(Field),
}

#[derive(Clone)]
struct ColumnSpec {
    data_type: DataType,
    unit: Option<Measurement>,
}

impl ColumnSpec {
    fn new(data_type: DataType) -> Self {
        Self {
            data_type,
            unit: None,
        }
    }

    fn new_with_unit(data_type: DataType, unit: Measurement) -> Self {
        Self {
            data_type,
            unit: Some(unit),
        }
    }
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
                ColumnSpec::new(DataType::Int16),
            ),
            (
                Regex::new(r"^AP (Roll|Pitch|Yaw) Slip$").unwrap(),
                ColumnSpec::new(DataType::UInt8),
            ),
            (
                Regex::new(r"^RPM [LR]$").unwrap(),
                ColumnSpec::new_with_unit(
                    DataType::UInt16,
                    Measurement::AngularVelocity(AngularVelocityUnit::RevolutionPerMinute),
                ),
            ),
            (
                Regex::new(r"^(Total )?Fuel Flow( \d+)?$").unwrap(),
                ColumnSpec::new(SINGLE_DECIMAL_TYPE),
            ),
            (
                Regex::new(r"^Fuel Level [LR]$").unwrap(),
                ColumnSpec::new(SINGLE_DECIMAL_TYPE),
            ),
            (
                Regex::new(r"^Volts \d+$").unwrap(),
                ColumnSpec::new_with_unit(
                    SINGLE_DECIMAL_TYPE,
                    Measurement::ElectricPotential(ElectricPotentialUnit::Volt),
                ),
            ),
            (
                Regex::new(r"^(CHT|EGT) \d+$").unwrap(),
                ColumnSpec::new(DataType::Int16),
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

fn classify_column(field_name: &str) -> ColumnKind {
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
        SESSION_TIME => ColumnKind::Parsed(ColumnSpec::new_with_unit(
            DOUBLE_DECIMAL_TYPE,
            Measurement::Time(TimeUnit::Second),
        )),
        "Lateral Accel" => ColumnKind::Parsed(ColumnSpec::new(DOUBLE_DECIMAL_TYPE)),
        "Latitude" | "Longitude" => ColumnKind::Parsed(ColumnSpec::new(LAT_LONG_TYPE)),
        "GPS Altitude" | "Pressure Altitude" => {
            ColumnKind::Parsed(ColumnSpec::new(DataType::Int32))
        }
        "Ground Speed" | "Indicated Airspeed" | "True Airspeed" | "Turn Rate"
        | "Vertical Speed" => ColumnKind::Parsed(ColumnSpec::new(RATE_TYPE)),
        "Ground Track" | "Magnetic Heading" | "Mag Var" | "Pitch" | "Roll" => {
            ColumnKind::Parsed(ColumnSpec::new(ANGLE_TYPE))
        }
        "Vertical Accel" | "Manifold Pressure" | "Fuel Pressure" | "Fuel Remaining" => {
            ColumnKind::Parsed(ColumnSpec::new(SINGLE_DECIMAL_TYPE))
        }
        "Amps" => ColumnKind::Parsed(ColumnSpec::new_with_unit(
            SINGLE_DECIMAL_TYPE,
            Measurement::ElectricCurrent(ElectricCurrentUnit::Ampere),
        )),
        "Hobbs Time" | "Tach Time" => ColumnKind::Parsed(ColumnSpec::new_with_unit(
            SINGLE_DECIMAL_TYPE,
            Measurement::Time(TimeUnit::Hour),
        )),
        "AP Engaged" | "AP Roll Mode" => ColumnKind::Parsed(ColumnSpec::new(DataType::UInt8)),
        "Oil Pressure" | "Oil Temp" => ColumnKind::Parsed(ColumnSpec::new(DataType::Int16)),
        "Percent Power" => ColumnKind::Parsed(ColumnSpec::new_with_unit(
            DataType::UInt8,
            Measurement::Ratio(RatioUnit::Percent),
        )),
        "GPS Date & Time" => ColumnKind::Parsed(ColumnSpec::new(DataType::Timestamp(
            arrow::datatypes::TimeUnit::Second,
            Some("UTC".into()),
        ))),
        _ => classify_column_by_pattern(field_name),
    }
}

#[cfg(test)]
mod tests {
    use crate::parsers::parser::ParserOutcome;

    use super::*;
    use arrow::array::AsArray;
    use arrow::datatypes::{Decimal32Type, TimestampSecondType};
    use std::assert_matches;
    use std::io::Cursor;
    use test_log::test;

    #[test]
    fn non_dynon_file_is_rejected() {
        let mut cursor = Cursor::new("Foo,Bar\n15,243.9");
        let res = DynonFormat {}.parse_with_batch_size(&mut cursor, 5);
        assert_eq!(res.unwrap(), ParserOutcome::NotThisFormat);
    }

    #[test]
    fn unknown_column_is_ignored() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut cursor = Cursor::new(
            "Session Time,Foo,Latitude (deg)\n0.06,aardvark,\n1.06,chameleon,47.32756\n",
        );
        let outcome = DynonFormat {}.parse_with_batch_size(&mut cursor, 5)?;
        let ParserOutcome::Parsed(res) = outcome else {
            panic!("Could not parse as Dynon");
        };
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
    fn row_decision() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let parser = DynonFormat {};
        let mut state = DynonParserState::default();
        // Session time increases, should be a parse decision
        let decision = parser.get_row_decision(&mut state, 2, "0.01,Foo,Bar")?;
        assert_matches!(decision, RowDecision::Parse);

        // Session time increases, continue parsing
        let decision = parser.get_row_decision(&mut state, 2, "1.06,Foo,Bar")?;
        assert_matches!(decision, RowDecision::Parse);

        // Session time equal, skip
        let decision = parser.get_row_decision(&mut state, 2, "1.06,Foo,Bar")?;
        assert_matches!(decision, RowDecision::Skip);

        // Session time rollback, start new session
        let decision = parser.get_row_decision(&mut state, 2, "0.01,Foo,Bar")?;
        assert_matches!(decision, RowDecision::StartNewSession);

        Ok(())
    }

    #[test]
    fn session_time_rollback_starts_new_session()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let lines = concat!(
            "Session Time,GPS Date & Time,\n",
            "0.06,2026-12-03 12:06:01,\n",
            "1.24,2026-12-03 12:06:02,\n",
            "0.05,2026-12-15 17:36:53,\n",
            "1.06,2026-12-15 17:36:54,\n",
            "2.56,2026-12-15 17:36:56,\n",
        );
        let mut cursor = Cursor::new(lines);
        let outcome = DynonFormat {}.parse_with_batch_size(&mut cursor, 8)?;
        let ParserOutcome::Parsed(res) = outcome else {
            panic!("Could not parse as Dynon");
        };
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
    fn incomplete_lines_are_skipped() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let lines = concat!(
            "Session Time,Mag Var (deg),\n",
            "0.06,14.9,\n",
            "1.24,14.\n",
            "0.05,16.0,\n",
            "1.06,15.8,\n",
            "2.56,1\n",
        );
        let mut cursor = Cursor::new(lines);
        let outcome = DynonFormat {}.parse_with_batch_size(&mut cursor, 8)?;
        let ParserOutcome::Parsed(res) = outcome else {
            panic!("Could not parse as Dynon");
        };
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
    fn sample_dynon_file_parses_with_batching()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut cursor = Cursor::new(include_str!("../../tests/data/dynon-sample-1.csv"));
        let outcome = DynonFormat {}.parse_with_batch_size(&mut cursor, 4)?;
        let ParserOutcome::Parsed(res) = outcome else {
            panic!("Could not parse as Dynon");
        };
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].num_rows(), 8);
        assert_eq!(res[1].num_rows(), 2);
        Ok(())
    }
}
