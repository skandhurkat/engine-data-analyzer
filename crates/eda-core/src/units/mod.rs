use std::fmt;
use std::str::FromStr;
use thiserror::Error;
use uom::si::f64::*;

unit! {
system: uom::si;
quantity: uom::si::volume_rate;
@gallon_per_hour: 3.785_412_E-3 / 3.60_E3, 0.; "gal/h", "gallon per hour", "gallons per hour";
@liter_per_hour: 1_E-3 / 3.60_E3, 0.; "L/h", "liter per hour", "liters per hour";
}

#[derive(Debug, Error)]
#[error("unknown unit {0:?}")]
pub struct ParseUnitError(String);

#[derive(Debug, Error)]
#[error("Cannot convert between {0:?} and {1:?}")]
pub struct ConversionError(Measurement, Measurement);

macro_rules! define_units {
    (
        $(#[$enum_meta:meta])*
        $enum:ident : $quantity:ty {
            $(
                $variant:ident => $unit:path, $symbol:literal
            ),* $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[derive(Debug, PartialEq, Clone, Copy, Eq, Hash)]
        pub enum $enum {
            $(
                $variant,
            )*
        }

        impl $enum {
            fn to_quantity(self, val: f64) -> $quantity {
                match self {
                    $(
                        Self::$variant => <$quantity>::new::<$unit>(val),
                    )*
                }
            }

            fn convert_from(self, val: $quantity) -> f64 {
                match self {
                    $(
                        Self::$variant => val.get::<$unit>(),
                    )*
                }
            }

            pub fn convert(self, to_unit: Self, val: f64) -> f64 {
                if self == to_unit {
                    return val;
                }
                to_unit.convert_from(self.to_quantity(val))
            }

            pub fn as_str(&self) -> &'static str {
                match self {
                    $(
                        Self::$variant => $symbol,
                    )*
                }
            }
        }

        impl fmt::Display for $enum {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.as_str())
            }
        }

        impl FromStr for $enum {
            type Err = ParseUnitError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $(
                        $symbol => Ok(Self::$variant),
                    )*
                    _ => Err(ParseUnitError(s.to_string()))
                }
            }
        }
    };
}

define_units!(
AccelerationUnit: Acceleration {
    StandardGravity => uom::si::acceleration::standard_gravity, "g",
    MeterPerSecondSquare => uom::si::acceleration::meter_per_second_squared, "m/s²"
}
);

define_units!(
AngleUnit: Angle {
    Degree => uom::si::angle::degree, "°",
}
);

define_units!(
AngularVelocityUnit: AngularVelocity {
    DegreePerSecond => uom::si::angular_velocity::degree_per_second, "°/s",
    RevolutionPerMinute => uom::si::angular_velocity::revolution_per_minute, "rpm",
}
);

define_units!(
ElectricCurrentUnit: ElectricCurrent {
    Ampere => uom::si::electric_current::ampere, "A",
}
);

define_units!(
ElectricPotentialUnit: ElectricPotential {
    Volt => uom::si::electric_potential::volt, "V",
}
);

define_units!(
LengthUnit: Length {
    Foot => uom::si::length::foot, "ft",
    Kilometer => uom::si::length::kilometer, "km",
    StatuteMile => uom::si::length::mile, "SM",
    NauticalMile => uom::si::length::nautical_mile, "NM",
}
);

define_units!(
MassUnit: Mass {
    Kilogram => uom::si::mass::kilogram, "kg",
    Pound => uom::si::mass::pound, "lb",
}
);

define_units!(
PressureUnit: Pressure {
    HectoPascal => uom::si::pressure::hectopascal, "hPa",
    InchOfMercury => uom::si::pressure::inch_of_mercury, "in Hg",
    PoundForcePerSquareInch => uom::si::pressure::pound_force_per_square_inch, "psi",
}
);

define_units!(
RatioUnit: Ratio {
    Ratio => uom::si::ratio::ratio, "",
    Percent => uom::si::ratio::percent, "%",
}
);

define_units!(
TemperatureUnit: ThermodynamicTemperature {
    DegreeCelsius => uom::si::thermodynamic_temperature::degree_celsius, "°C",
    DegreeFahrenheit => uom::si::thermodynamic_temperature::degree_fahrenheit, "°F",
}
);

define_units!(
TimeUnit: Time {
    MilliSecond => uom::si::time::millisecond, "ms",
    Second => uom::si::time::second, "s",
    Minute => uom::si::time::minute, "min",
    Hour => uom::si::time::hour, "hr",
}
);

define_units!(
VelocityUnit: Velocity {
    FootPerMinute => uom::si::velocity::foot_per_minute, "ft/min",
    KilometerPerHour => uom::si::velocity::kilometer_per_hour, "km/h",
    Knot => uom::si::velocity::knot, "kt",
    StatuteMilePerHour => uom::si::velocity::mile_per_hour, "mph",
}
);

define_units!(
VolumeUnit: Volume {
    Gallon => uom::si::volume::gallon, "gal",
    Liter => uom::si::volume::liter, "l",
}
);

define_units!(
VolumeRateUnit: VolumeRate {
    GallonPerHour => gallon_per_hour, "gph",
    LiterPerHour => liter_per_hour, "l/h"
}
);

macro_rules! measurement {
    (
        $(
            $variant:ident($unit_type:ty)
        ),* $(,)?
    ) => {
        #[derive(Debug, PartialEq, Clone, Copy, Eq, Hash)]
        pub enum Measurement {
            $(
                $variant($unit_type),
            )*
        }

        impl Measurement {
            pub fn convert(
                self,
                to: Self,
                value: f64,
            ) -> Result<f64, ConversionError> {
                match (self, to) {
                    $(
                        (
                            Self::$variant(from),
                            Self::$variant(to),
                        ) => Ok(from.convert(to, value)),
                    )*

                    _ => Err(ConversionError(self, to)),
                }
            }

            pub fn as_str(&self) -> &'static str {
                match self {
                    $(
                        Self::$variant(v) => v.as_str(),
                    )*
                }
            }
        }

        impl fmt::Display for Measurement {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.as_str())
            }
        }

        impl FromStr for Measurement {
            type Err = ParseUnitError;
            fn from_str(s: &str) -> Result<Measurement, Self::Err> {
                $(
                    if let Ok(unit) = s.parse::<$unit_type>() {
                        return Ok(Self::$variant(unit))
                    }
                )*
                Err(ParseUnitError(s.to_string()))
            }
        }
    };
}

measurement! {
    Acceleration(AccelerationUnit),
    Angle(AngleUnit),
    AngularVelocity(AngularVelocityUnit),
    ElectricCurrent(ElectricCurrentUnit),
    ElectricPotential(ElectricPotentialUnit),
    Length(LengthUnit),
    Mass(MassUnit),
    Pressure(PressureUnit),
    Ratio(RatioUnit),
    Temperature(TemperatureUnit),
    Time(TimeUnit),
    Velocity(VelocityUnit),
    Volume(VolumeUnit),
    VolumeRate(VolumeRateUnit),
}

#[cfg(test)]
mod tests {
    use super::*;
    use float_cmp::{F64Margin, assert_approx_eq};
    use rstest::rstest;

    #[rstest]
    #[case(
        Measurement::Acceleration(AccelerationUnit::StandardGravity),
        1.5,
        Measurement::Acceleration(AccelerationUnit::StandardGravity),
        1.5
    )]
    #[case(
        Measurement::Acceleration(AccelerationUnit::StandardGravity),
        1.5,
        Measurement::Acceleration(AccelerationUnit::MeterPerSecondSquare),
        14.7099_8
    )]
    #[case(
        Measurement::Angle(AngleUnit::Degree),
        3.5,
        Measurement::Angle(AngleUnit::Degree),
        3.5
    )]
    #[case(
        Measurement::AngularVelocity(AngularVelocityUnit::DegreePerSecond),
        3.0,
        Measurement::AngularVelocity(AngularVelocityUnit::RevolutionPerMinute),
        0.5
    )]
    #[case(
        Measurement::Length(LengthUnit::Kilometer),
        1.5,
        Measurement::Length(LengthUnit::StatuteMile),
        0.9320568
    )]
    #[case(
        Measurement::Length(LengthUnit::Kilometer),
        1.5,
        Measurement::Length(LengthUnit::NauticalMile),
        0.8099_4
    )]
    #[case(
        Measurement::Length(LengthUnit::StatuteMile),
        3.5,
        Measurement::Length(LengthUnit::NauticalMile),
        3.0414_2
    )]
    #[case(
        Measurement::Mass(MassUnit::Kilogram),
        1.0,
        Measurement::Mass(MassUnit::Pound),
        2.2046_2
    )]
    #[case(
        Measurement::Pressure(PressureUnit::HectoPascal),
        1013.2499_2,
        Measurement::Pressure(PressureUnit::InchOfMercury),
        29.9212_5
    )]
    #[case(
        Measurement::Ratio(RatioUnit::Ratio),
        0.2847_4,
        Measurement::Ratio(RatioUnit::Percent),
        28.474
    )]
    #[case(
        Measurement::Temperature(TemperatureUnit::DegreeCelsius),
        37.0,
        Measurement::Temperature(TemperatureUnit::DegreeFahrenheit),
        98.5999_9
    )]
    #[case(
        Measurement::Time(TimeUnit::MilliSecond),
        1950.0,
        Measurement::Time(TimeUnit::Second),
        1.95
    )]
    #[case(
        Measurement::Time(TimeUnit::Second),
        3600.0,
        Measurement::Time(TimeUnit::Minute),
        60.0
    )]
    #[case(
        Measurement::Time(TimeUnit::Second),
        1800.0,
        Measurement::Time(TimeUnit::Hour),
        0.5
    )]
    #[case(
        Measurement::Velocity(VelocityUnit::FootPerMinute),
        1799.9995_9,
        Measurement::Velocity(VelocityUnit::Knot),
        17.7745_1
    )]
    #[case(
        Measurement::Velocity(VelocityUnit::FootPerMinute),
        1400.0,
        Measurement::Velocity(VelocityUnit::StatuteMilePerHour),
        15.909091
    )]
    #[case(
        Measurement::Velocity(VelocityUnit::Knot),
        15.0021,
        Measurement::Velocity(VelocityUnit::KilometerPerHour),
        27.78389
    )]
    #[case(
        Measurement::Volume(VolumeUnit::Gallon),
        15.0021,
        Measurement::Volume(VolumeUnit::Liter),
        56.78913
    )]
    #[case(
        Measurement::VolumeRate(VolumeRateUnit::GallonPerHour),
        15.0021,
        Measurement::VolumeRate(VolumeRateUnit::LiterPerHour),
        56.78913
    )]
    fn unit_conversion(
        #[case] unit_a: Measurement,
        #[case] value_a: f64,
        #[case] unit_b: Measurement,
        #[case] value_b: f64,
    ) {
        {
            let converted = unit_a.convert(unit_b, value_a);
            assert_approx_eq!(
                f64,
                converted.expect("Conversion error"),
                value_b,
                F64Margin {
                    epsilon: 0.0000_1,
                    ulps: 2
                }
            );
        }
        {
            let converted = unit_b.convert(unit_a, value_b);
            assert_approx_eq!(
                f64,
                converted.expect("Conversion error"),
                value_a,
                F64Margin {
                    epsilon: 0.0000_1,
                    ulps: 2
                }
            );
        }
    }

    #[rstest]
    #[case(Measurement::Acceleration(AccelerationUnit::MeterPerSecondSquare))]
    #[case(Measurement::Acceleration(AccelerationUnit::StandardGravity))]
    #[case(Measurement::Angle(AngleUnit::Degree))]
    #[case(Measurement::AngularVelocity(AngularVelocityUnit::DegreePerSecond))]
    #[case(Measurement::AngularVelocity(AngularVelocityUnit::RevolutionPerMinute))]
    #[case(Measurement::ElectricCurrent(ElectricCurrentUnit::Ampere))]
    #[case(Measurement::ElectricPotential(ElectricPotentialUnit::Volt))]
    #[case(Measurement::Length(LengthUnit::Foot))]
    #[case(Measurement::Length(LengthUnit::Kilometer))]
    #[case(Measurement::Length(LengthUnit::NauticalMile))]
    #[case(Measurement::Length(LengthUnit::StatuteMile))]
    #[case(Measurement::Mass(MassUnit::Kilogram))]
    #[case(Measurement::Mass(MassUnit::Pound))]
    #[case(Measurement::Pressure(PressureUnit::HectoPascal))]
    #[case(Measurement::Pressure(PressureUnit::InchOfMercury))]
    #[case(Measurement::Pressure(PressureUnit::PoundForcePerSquareInch))]
    #[case(Measurement::Ratio(RatioUnit::Percent))]
    #[case(Measurement::Ratio(RatioUnit::Ratio))]
    #[case(Measurement::Temperature(TemperatureUnit::DegreeCelsius))]
    #[case(Measurement::Temperature(TemperatureUnit::DegreeFahrenheit))]
    #[case(Measurement::Time(TimeUnit::Hour))]
    #[case(Measurement::Time(TimeUnit::MilliSecond))]
    #[case(Measurement::Time(TimeUnit::Minute))]
    #[case(Measurement::Time(TimeUnit::Second))]
    #[case(Measurement::Velocity(VelocityUnit::FootPerMinute))]
    #[case(Measurement::Velocity(VelocityUnit::KilometerPerHour))]
    #[case(Measurement::Velocity(VelocityUnit::Knot))]
    #[case(Measurement::Velocity(VelocityUnit::StatuteMilePerHour))]
    #[case(Measurement::Volume(VolumeUnit::Gallon))]
    #[case(Measurement::Volume(VolumeUnit::Liter))]
    #[case(Measurement::VolumeRate(VolumeRateUnit::GallonPerHour))]
    #[case(Measurement::VolumeRate(VolumeRateUnit::LiterPerHour))]
    fn unit_parsing_round_trip(#[case] m: Measurement) {
        let unit_str = m.as_str();
        let m_parsed = unit_str.parse::<Measurement>();
        assert!(m_parsed.is_ok());
        assert_eq!(m, m_parsed.unwrap());
    }
}
