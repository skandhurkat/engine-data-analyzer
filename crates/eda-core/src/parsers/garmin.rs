use super::csv_parser::*;
use crate::schema::*;
use crate::units::*;
use arrow::datatypes::{DataType, SchemaBuilder};
use log::trace;
use regex::{Regex, RegexSet};
use std::io::BufRead;
use std::sync::LazyLock;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GarminParserError {
    #[error("Could not read header from file")]
    NoHeader,
}

pub const GARMIN_VENDOR: &str = "Garmin";

pub struct GarminFormat {}

#[derive(Default)]
pub(crate) struct GarminParserState {}

impl CsvFormat for GarminFormat {
    type DataParserState = GarminParserState;

    fn name(&self) -> &'static str {
        GARMIN_VENDOR
    }

    fn parse_header(
        &self,
        reader: &mut dyn BufRead,
    ) -> Result<ParseHeaderOutcome, Box<dyn std::error::Error + Send + Sync>> {
        enum LineResult<'a> {
            Stripped(&'a str),
            NoHash,
        }
        fn strip_leading_hash<'a>(line: &'a str) -> LineResult<'a> {
            match line.chars().next() {
                Some(c) => {
                    if c != '#' {
                        LineResult::NoHash
                    } else {
                        LineResult::Stripped(&line[1..])
                    }
                }
                None => LineResult::NoHash,
            }
        }

        let mut schema_builder = SchemaBuilder::new();
        schema_builder
            .metadata_mut()
            .insert(VENDOR_KEY, GARMIN_VENDOR);

        // Parse metadata first
        let line = reader.lines().next().ok_or(GarminParserError::NoHeader)??;
        let LineResult::Stripped(line) = strip_leading_hash(&line) else {
            return Ok(ParseHeaderOutcome::NotThisFormat);
        };
        for (key, value) in line.split(',').filter_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            Some((key.trim(), value.trim().trim_matches('"')))
        }) {
            schema_builder.metadata_mut().insert(key, value);
        }
        trace!("Parsed metadata {:?}", schema_builder.metadata());

        // Grab units next
        let line = reader.lines().next().ok_or(GarminParserError::NoHeader)??;
        let LineResult::Stripped(line) = strip_leading_hash(&line) else {
            return Ok(ParseHeaderOutcome::NotThisFormat);
        };
        let units: Vec<&str> = line.split(',').map(|u| u.trim()).collect();
        trace!("Grabbed units {units:?}");

        // Grab field names last
        let line = reader.lines().next().ok_or(GarminParserError::NoHeader)??;
        let fields: Vec<&str> = line.split(',').map(|u| u.trim()).collect();
        trace!("Grabbed fields {fields:?}");

        let num_fields = line.matches(',').count() + 1;
        trace!("There are a total of {num_fields} fields");

        let mut fields_to_parse: Vec<usize> = Vec::new();

        for (i, (field_name, unit)) in fields.iter().zip(units).enumerate() {
            let Some(field) = Self::get_field(field_name, Some(unit)) else {
                continue;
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
            3,
        )))
    }

    fn get_row_decision(
        &self,
        _parser_state: &mut Self::DataParserState,
        _line_no: usize,
        _line: &str,
    ) -> Result<RowDecision, Box<dyn std::error::Error + Send + Sync>> {
        Ok(RowDecision::Parse)
    }

    fn classify_unit(unit: &str) -> UnitKind {
        match unit {
            "yyy-mm-dd" | "hh:mm:ss" | "hh:mm" | "+/-hh:mm" | "ident" | "enum" => UnitKind::NoUnit,
            "G" => UnitKind::Unit(Measurement::Acceleration(AccelerationUnit::StandardGravity)),
            "degrees" | "deg" | "degT" | "degM" => {
                UnitKind::Unit(Measurement::Angle(AngleUnit::Degree))
            }
            "deg/s" => UnitKind::Unit(Measurement::AngularVelocity(
                AngularVelocityUnit::DegreePerSecond,
            )),
            "rpm" => UnitKind::Unit(Measurement::AngularVelocity(
                AngularVelocityUnit::RevolutionPerMinute,
            )),
            "amps" => UnitKind::Unit(Measurement::ElectricCurrent(ElectricCurrentUnit::Ampere)),
            "volts" => UnitKind::Unit(Measurement::ElectricPotential(ElectricPotentialUnit::Volt)),
            "ft Baro" | "ft msl" | "ft wgs" | "feet" | "ft" => {
                UnitKind::Unit(Measurement::Length(LengthUnit::Foot))
            }
            "nm" => UnitKind::Unit(Measurement::Length(LengthUnit::NauticalMile)),
            "lbs" => UnitKind::Unit(Measurement::Mass(MassUnit::Pound)),
            // Garmin uses "inch" to mean "in Hg".
            "inch" => UnitKind::Unit(Measurement::Pressure(PressureUnit::InchOfMercury)),
            "psi" => UnitKind::Unit(Measurement::Pressure(PressureUnit::PoundForcePerSquareInch)),
            "%" | "percent" => UnitKind::Unit(Measurement::Ratio(RatioUnit::Percent)),
            "deg C" => UnitKind::Unit(Measurement::Temperature(TemperatureUnit::DegreeCelsius)),
            "deg F" => UnitKind::Unit(Measurement::Temperature(TemperatureUnit::DegreeFahrenheit)),
            "fpm" => UnitKind::Unit(Measurement::Velocity(VelocityUnit::FootPerMinute)),
            "kt" => UnitKind::Unit(Measurement::Velocity(VelocityUnit::Knot)),
            "gals" => UnitKind::Unit(Measurement::Volume(VolumeUnit::Gallon)),
            "gph" => UnitKind::Unit(Measurement::VolumeRate(VolumeRateUnit::GallonPerHour)),
            _ => UnitKind::UnknownUnit,
        }
    }

    fn classify_column(field_name: &str) -> ColumnKind {
        match field_name {
            "AtvWpt" | "BaroA" | "AltBaro" | "OAT" | "CRS" | "CRSMAG" | "HSIS" | "AfcsOn"
            | "GPSfix" | "HAL" | "VAL" | "HPLwas" | "VPLwas" | "HPLfd" | "NavSource"
            | "SlipSkid" | "AcftPower" | "EpStatus" | "CanStatus" | "COLvl" | "COAl" => {
                ColumnKind::Skipped
            }
            "Lcl Date" => ColumnKind::Parsed(ColumnSpec::new_not_null(DataType::Date32)),
            "Lcl Time" => ColumnKind::Parsed(ColumnSpec::new_not_null(DataType::Time32(
                arrow::datatypes::TimeUnit::Second,
            ))),
            "UTCOfst" => ColumnKind::Parsed(ColumnSpec::new_not_null(DataType::Utf8)),
            "Latitude" | "Longitude" => ColumnKind::Parsed(ColumnSpec::new(LAT_LONG_TYPE)),
            "AltB" | "AltMSL" | "AltGPS" | "AltPress" | "LatAc" | "NormAc" | "LatAC" | "NormAC"
            | "LonAc" => ColumnKind::Parsed(ColumnSpec::new(SINGLE_DECIMAL_TYPE)),
            "IAS" | "TAS" | "GndSpd" | "VSpd" | "VSpdG" | "TurnRate" => {
                ColumnKind::Parsed(ColumnSpec::new(RATE_TYPE))
            }
            "Pitch" | "Roll" | "HDG" | "HDGMAG" | "TRK" | "TRKMAG" | "MagVar" => {
                ColumnKind::Parsed(ColumnSpec::new(ANGLE_TYPE))
            }
            "LCDTemp" => ColumnKind::Parsed(ColumnSpec::new(DataType::Int16)),
            _ => classify_column_by_pattern(field_name),
        }
    }
}

fn classify_column_by_pattern(field_name: &str) -> ColumnKind {
    static SKIP_REGEXES: LazyLock<RegexSet> = LazyLock::new(|| {
        RegexSet::new([
            r"^Sel.+$",
            r"(?i)^Fd.+$",
            r"^Wpt.+$",
            r"^Wnd.+$",
            r"^NAV\d+$",
            r"^[HV]CDI$",
            r"^(?i)Spare\d+$",
            r"^(?i)(?:AP|YD).+$",
            r"^(?i)(?:Roll|Pitch)M$",
            r"^(?i)VNAV.+$",
            r"^(?i)Batt.+$",
        ])
        .unwrap()
    });

    static COLUMN_REGEXES: LazyLock<Vec<(Regex, ColumnSpec)>> = LazyLock::new(|| {
        vec![
            (
                Regex::new(r"^E(\d+)\s*(CHT|EGT)(\d+)$").unwrap(),
                ColumnSpec::new(DOUBLE_DECIMAL_TYPE),
            ),
            (
                Regex::new(r"^E(\d+)\s*(FFlow|FPres|OilT|OilP|CarbT)$").unwrap(),
                ColumnSpec::new(DOUBLE_DECIMAL_TYPE),
            ),
            (
                Regex::new(r"^bus(\d+)volts").unwrap(),
                ColumnSpec::new(SINGLE_DECIMAL_TYPE),
            ),
            (
                Regex::new(r"^alt(\d+)amps").unwrap(),
                ColumnSpec::new(SINGLE_DECIMAL_TYPE),
            ),
            (
                Regex::new(r"^FQty(L|R)(?<lbs>)").unwrap(),
                ColumnSpec::new(DOUBLE_DECIMAL_TYPE),
            ),
            (
                Regex::new(r"^E(\d+) RPM$").unwrap(),
                ColumnSpec::new(SINGLE_DECIMAL_TYPE),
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
