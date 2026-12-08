use arrow::datatypes::DataType;

pub const ANGLE_TYPE: DataType = DataType::Decimal32(4, 1);
pub const SINGLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 1);
pub const DOUBLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 2);
pub const LAT_LONG_TYPE: DataType = DataType::Decimal32(8, 5);
pub const RATE_TYPE: DataType = SINGLE_DECIMAL_TYPE;

pub const UNIT_KEY: &str = "unit";
pub const RAW_UNIT_KEY: &str = "unit_raw";
pub const VENDOR_KEY: &str = "vendor";
