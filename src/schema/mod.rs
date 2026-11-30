use arrow::datatypes::DataType;

pub const COMPASS_HEADING_TYPE: DataType = DataType::Decimal32(4, 1);
pub const SINGLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 1);
pub const DOUBLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 2);
pub const LAT_LONG_TYPE: DataType = DataType::Decimal32(8, 5);
pub const SPEED_TYPE: DataType = DataType::Decimal32(9, 1);

pub const DATE_TIME: &'static str = "Date & Time";
pub const LATITUDE: &'static str = "Latitude";
pub const LONGITUDE: &'static str = "Longitude";
pub const GPS_ALTITUDE: &'static str = "GPS Altitude";
pub const PRESS_ALTITUDE: &'static str = "Pressure Altitude";
pub const GROUND_SPEED: &'static str = "Ground Speed";
pub const INDICATED_AIR_SPEED: &'static str = "Indicated Air Speed";
pub const GROUND_TRACK: &'static str = "Ground Track";
pub const MAG_HDG: &'static str = "Magnetic Heading";
pub const MAG_VAR: &'static str = "Magnetic Variation";
pub const PITCH: &'static str = "Pitch";
pub const ROLL: &'static str = "Roll";
