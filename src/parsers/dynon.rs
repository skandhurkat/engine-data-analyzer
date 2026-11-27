use crate::units::*;
use arrow::array::builder::ArrayBuilder;
use arrow::datatypes::{DataType, Field, Metadata, Schema, SchemaBuilder, TimeUnit};
use regex::Regex;
use spdlog::prelude::{debug, error, info, trace, warn};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::{Arc, LazyLock};

pub struct ParsedData {}

pub fn try_parse_dynon<P>(file_path: P) -> std::io::Result<ParsedData>
where
    P: AsRef<Path>,
{
    let mut file_buf = open_file(file_path)?;
    let _ = parse_header(&mut file_buf)?;
    Ok(ParsedData {})
}

fn open_file<P>(file_path: P) -> std::io::Result<BufReader<File>>
where
    P: AsRef<Path>,
{
    let file = File::open(file_path)?;
    Ok(BufReader::new(file))
}

struct Parser {
    schema: Arc<Schema>,
    builders: Vec<Box<dyn ArrayBuilder>>,
    parsers: Vec<Box<dyn Fn(&str)>>,
    column_factory: Vec<Box<dyn Fn()>>,
}

fn parse_header(file_buf: &mut BufReader<File>) -> std::io::Result<()> {
    let mut lines = file_buf.lines();

    let Some(Ok(header)) = lines.next() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Could not read header from file",
        ));
    };

    let fields = header.split(',').map(|s| s.trim());

    let mut schema_builder = SchemaBuilder::new();
    for (i, f) in fields.enumerate() {
        if i == 0 && f != "Session Time" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Not a Dynon file, does not start with Session Time as the first field",
            ));
        }
        if f == "" {
            continue;
        }
        if let Ok(field) = field_from_header(f) {
            schema_builder.push(field)
        } else {
            error!("Could not parse {f}");
            continue;
        }
    }
    Ok(())
}

fn field_from_header(field_header: &str) -> Result<Field, String> {
    trace!("Parsing {field_header}");
    let Some((field_name, unit_str)) = split_name_and_unit_for_field(field_header) else {
        return Err(format!("Could not parse {field_header}"));
    };
    let unit: Option<Measurement> = match unit_str {
        Some(unit_str_) => parse_unit_str(unit_str_)?,
        None => None,
    };
    let mut meta = Metadata::new();
    if let Some(unit_) = unit {
        meta.insert("unit", unit_.as_str());
    }
    let data_type = get_datatype_and_populate_metadata_for_field(field_name, &mut meta)?;
    let mut field = Field::new(field_name, data_type, true);
    field.set_metadata(meta);
    Ok(field)
}

fn split_name_and_unit_for_field(field: &str) -> Option<(&str, Option<&str>)> {
    static SPLIT_REGEX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*?)\s*(?:\((.*?)\))?$").unwrap());
    let captures = SPLIT_REGEX.captures(field).unwrap();
    assert!(captures.len() <= 3, "Assertion {} <= 3", captures.len());
    let field_name: &str = captures.get(1)?.as_str();
    let unit: Option<&str> = captures.get(2).map_or(None, |m| Some(m.as_str()));
    Some((field_name, unit))
}

fn parse_unit_str(unit_str: &str) -> Result<Option<Measurement>, String> {
    if unit_str == "deg" {
        Ok(Some(Measurement::Angle(AngleUnit::Degree)))
    } else if unit_str == "feet" || unit_str == "ft" {
        Ok(Some(Measurement::Length(LengthUnit::Foot)))
    } else if unit_str == "NM" {
        Ok(Some(Measurement::Length(LengthUnit::NauticalMile)))
    } else if unit_str == "knots" {
        Ok(Some(Measurement::Velocity(VelocityUnit::Knot)))
    } else if unit_str == "ft/min" {
        Ok(Some(Measurement::Velocity(VelocityUnit::FootPerMinute)))
    } else if unit_str == "deg/s" {
        Ok(Some(Measurement::AngularVelocity(
            AngularVelocityUnit::DegreePerSecond,
        )))
    } else if unit_str == "g" {
        Ok(Some(Measurement::Acceleration(
            AccelerationUnit::StandardGravity,
        )))
    } else if unit_str == "%" {
        Ok(Some(Measurement::Ratio(RatioUnit::Percent)))
    } else if unit_str == "steps" {
        Ok(Some(Measurement::Ratio(RatioUnit::Ratio)))
    } else if unit_str == "deg C" {
        Ok(Some(Measurement::Temperature(
            TemperatureUnit::DegreeCelsius,
        )))
    } else if unit_str == "deg F" {
        Ok(Some(Measurement::Temperature(
            TemperatureUnit::DegreeFahrenheit,
        )))
    } else if unit_str == "inHg" {
        Ok(Some(Measurement::Pressure(PressureUnit::InchOfMercury)))
    } else if unit_str == "PSI" {
        Ok(Some(Measurement::Pressure(
            PressureUnit::PoundForcePerSquareInch,
        )))
    } else if unit_str == "gal/hr" {
        Ok(Some(Measurement::VolumeRate(VolumeRateUnit::GallonPerHour)))
    } else if unit_str == "gal" {
        Ok(Some(Measurement::Volume(VolumeUnit::Gallon)))
    } else if unit_str == "Sensor V" || unit_str == "V" {
        Ok(Some(Measurement::ElectricPotential(
            ElectricPotentialUnit::Volt,
        )))
    } else if unit_str == "octal" || unit_str == "bool" {
        Ok(None)
    } else {
        Err(format!("Failed to parse unit {unit_str}"))
    }
}

fn get_datatype_and_populate_metadata_for_field(
    field_name: &str,
    meta: &mut Metadata,
) -> Result<DataType, String> {
    if field_name == "Session Time"
        || field_name == "Cross Track Error"
        || field_name == "Range to Destination"
    {
        Ok(DataType::Decimal32(31, 1))
    } else if field_name == "GPS Fix Quality" || field_name == "Number of Satellites" {
        Ok(DataType::UInt8)
    } else if field_name == "GPS Date & Time" {
        Ok(DataType::Date64)
    } else if field_name == "Latitude" || field_name == "Longitude" {
        Ok(DataType::Decimal32(8, 5))
    } else if field_name == "GPS Altitude" {
        Ok(DataType::Int32)
    } else if field_name == "Ground Speed" {
        Ok(DataType::Decimal32(10, 1))
    } else if field_name == "Ground Track"
        || field_name == "Mag Var"
        || field_name == "Bearing to Destination"
    {
        Ok(DataType::Decimal32(4, 1))
    } else if field_name == "Destination Waypoint ID" {
        Ok(DataType::Binary)
    } else if field_name == "System Time" {
        Ok(DataType::Time32(TimeUnit::Second))
    } else {
        Err(format!("Could not parse field {field_name}"))
    }
}
