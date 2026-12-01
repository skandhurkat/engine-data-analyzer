use arrow::datatypes::DataType;

pub const COMPASS_HEADING_TYPE: DataType = DataType::Decimal32(4, 1);
pub const SINGLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 1);
pub const DOUBLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 2);
pub const LAT_LONG_TYPE: DataType = DataType::Decimal32(8, 5);
pub const SPEED_TYPE: DataType = DataType::Decimal32(9, 1);

pub const DATE_TIME: &str = "Date & Time";
pub const LATITUDE: &str = "Latitude";
pub const LONGITUDE: &str = "Longitude";
pub const GPS_ALTITUDE: &str = "GPS Altitude";
pub const PRESS_ALTITUDE: &str = "Pressure Altitude";
pub const GROUND_SPEED: &str = "Ground Speed";
pub const INDICATED_AIR_SPEED: &str = "Indicated Air Speed";
pub const GROUND_TRACK: &str = "Ground Track";
pub const MAG_HDG: &str = "Magnetic Heading";
pub const MAG_VAR: &str = "Magnetic Variation";
pub const PITCH: &str = "Pitch";
pub const ROLL: &str = "Roll";
