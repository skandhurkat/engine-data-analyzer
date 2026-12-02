use std::fmt;
use std::str::FromStr;
use uom::si::f32::*;

unit! {
system: uom::si;
quantity: uom::si::volume_rate;
@gallon_per_hour: 3.785_412_E-3 / 3.60_E3, 0.; "gal/h", "gallon per hour", "gallons per hour";
@liter_per_hour: 1_E-3 / 3.60_E3, 0.; "L/h", "liter per hour", "liters per hour";
}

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
        #[derive(Debug, PartialEq, Clone, Copy)]
        pub enum $enum {
            $(
                $variant,
            )*
        }

        impl $enum {
            fn to_quantity(self, val: f32) -> $quantity {
                match self {
                    $(
                        Self::$variant => <$quantity>::new::<$unit>(val),
                    )*
                }
            }

            fn convert_from(&self, val: $quantity) -> f32 {
                match self {
                    $(
                        Self::$variant => val.get::<$unit>(),
                    )*
                }
            }

            pub fn convert(&self, to_unit: &Self, val: f32) -> f32 {
                if *self == *to_unit {
                    return val;
                }
                to_unit.convert_from(self.to_quantity(val))
            }

            pub fn as_str(&self) -> &'static str {
                match(self) {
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
            type Err = String;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $(
                        $symbol => Ok(Self::$variant),
                    )*
                    _ => Err(format!("Unknown unit {s}"))
                }
            }
        }
    };
}

define_units!(
RatioUnit: Ratio {
    Ratio => uom::si::ratio::ratio, "",
    Percent => uom::si::ratio::percent, "%",
}
);

define_units!(
AccelerationUnit: Acceleration {
    StandardGravity => uom::si::acceleration::standard_gravity, "g",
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
    StatuteMile => uom::si::length::mile, "sm",
    NauticalMile => uom::si::length::nautical_mile, "nm",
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
TemperatureUnit: ThermodynamicTemperature {
    DegreeCelsius => uom::si::thermodynamic_temperature::degree_celsius, "℃",
    DegreeFahrenheit => uom::si::thermodynamic_temperature::degree_fahrenheit, "℉",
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

define_units!(
TimeUnit: Time {
    MilliSecond => uom::si::time::millisecond, "ms",
    Second => uom::si::time::second, "s",
    Minute => uom::si::time::minute, "min",
    Hour => uom::si::time::hour, "hr",
}
);

macro_rules! measurement {
    (
        $(
            $variant:ident($unit_type:ty)
        ),* $(,)?
    ) => {
        #[derive(Debug, PartialEq, Clone, Copy)]
        pub enum Measurement {
            $(
                $variant($unit_type),
            )*
        }

        impl Measurement {
            pub fn convert(
                &self,
                to: &Self,
                value: f32,
            ) -> Option<f32> {
                match (self, to) {
                    $(
                        (
                            Self::$variant(from),
                            Self::$variant(to),
                        ) => Some(from.convert(to, value)),
                    )*

                    _ => None,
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
            type Err = String;
            fn from_str(s: &str) -> Result<Measurement, Self::Err> {
                $(
                    if let Ok(unit) = s.parse::<$unit_type>() {
                        return Ok(Self::$variant(unit))
                    }
                )*
                Err(format!("Could not parse unit {s}"))
            }
        }
    };
}

measurement! {
    Ratio(RatioUnit),
    Acceleration(AccelerationUnit),
    Angle(AngleUnit),
    AngularVelocity(AngularVelocityUnit),
    ElectricCurrent(ElectricCurrentUnit),
    ElectricPotential(ElectricPotentialUnit),
    Length(LengthUnit),
    Pressure(PressureUnit),
    Temperature(TemperatureUnit),
    Velocity(VelocityUnit),
    Volume(VolumeUnit),
    VolumeRate(VolumeRateUnit),
    Time(TimeUnit),
}

#[cfg(test)]
mod tests {
    use super::*;
    use float_cmp::{F32Margin, approx_eq};

    #[test]
    fn test_accelation_conversion() {
        let m = Measurement::Acceleration(AccelerationUnit::StandardGravity);
        let value: f32 = 0.6;
        let converted = m.convert(
            &Measurement::Acceleration(AccelerationUnit::StandardGravity),
            value,
        );
        assert_ne!(converted, None);
        assert_eq!(converted.unwrap(), value);

        let converted_fail = m.convert(&Measurement::Angle(AngleUnit::Degree), value);
        assert_eq!(converted_fail, None);
    }

    #[test]
    fn test_angle_conversion() {
        let m = Measurement::Angle(AngleUnit::Degree);
        let value: f32 = 30.0;
        let converted = m.convert(&Measurement::Angle(AngleUnit::Degree), value);
        assert_ne!(converted, None);
        assert_eq!(converted.unwrap(), value);

        let converted_fail = m.convert(
            &Measurement::AngularVelocity(AngularVelocityUnit::RevolutionPerMinute),
            value,
        );
        assert_eq!(converted_fail, None);
    }

    #[test]
    fn test_length_conversion() {
        {
            let m = Measurement::Length(LengthUnit::Kilometer);
            let value_km: f32 = 1.5;
            let value_sm: f32 = 0.9320568;
            let value_nm: f32 = 0.8099352;

            let converted_km = m.convert(&Measurement::Length(LengthUnit::Kilometer), value_km);
            assert_ne!(converted_km, None);
            assert!(approx_eq!(
                f32,
                converted_km.unwrap(),
                value_km,
                F32Margin {
                    epsilon: 0.00001,
                    ulps: 2
                }
            ));

            let converted_sm = m.convert(&Measurement::Length(LengthUnit::StatuteMile), value_km);
            assert_ne!(converted_sm, None);
            assert!(approx_eq!(
                f32,
                converted_sm.unwrap(),
                value_sm,
                F32Margin {
                    epsilon: 0.00001,
                    ulps: 2
                }
            ));

            let converted_nm = m.convert(&Measurement::Length(LengthUnit::NauticalMile), value_km);
            assert_ne!(converted_nm, None);
            assert!(approx_eq!(
                f32,
                converted_nm.unwrap(),
                value_nm,
                F32Margin {
                    epsilon: 0.00001,
                    ulps: 2
                }
            ));
        }
        {
            let m = Measurement::Length(LengthUnit::StatuteMile);
            let value_sm: f32 = 3.5;
            let value_km: f32 = 5.632704;
            let value_nm: f32 = 3.041417;

            let converted_km = m.convert(&Measurement::Length(LengthUnit::Kilometer), value_sm);
            assert_ne!(converted_km, None);
            assert!(approx_eq!(
                f32,
                converted_km.unwrap(),
                value_km,
                F32Margin {
                    epsilon: 0.00001,
                    ulps: 2
                }
            ));

            let converted_sm = m.convert(&Measurement::Length(LengthUnit::StatuteMile), value_sm);
            assert_ne!(converted_sm, None);
            assert!(approx_eq!(
                f32,
                converted_sm.unwrap(),
                value_sm,
                F32Margin {
                    epsilon: 0.00001,
                    ulps: 2
                }
            ));

            let converted_nm = m.convert(&Measurement::Length(LengthUnit::NauticalMile), value_sm);
            assert_ne!(converted_nm, None);
            assert!(approx_eq!(
                f32,
                converted_nm.unwrap(),
                value_nm,
                F32Margin {
                    epsilon: 0.00001,
                    ulps: 2
                }
            ));
        }
    }
}
