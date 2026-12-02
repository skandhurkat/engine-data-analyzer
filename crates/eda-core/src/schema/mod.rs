use arrow::datatypes::DataType;

pub const COMPASS_HEADING_TYPE: DataType = DataType::Decimal32(4, 1);
pub const SINGLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 1);
pub const DOUBLE_DECIMAL_TYPE: DataType = DataType::Decimal32(9, 2);
pub const LAT_LONG_TYPE: DataType = DataType::Decimal32(8, 5);
pub const SPEED_TYPE: DataType = DataType::Decimal32(9, 1);
