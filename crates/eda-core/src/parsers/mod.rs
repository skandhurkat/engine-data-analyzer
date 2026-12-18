mod csv_parser;
mod dynon;
mod garmin;
mod parser;
mod parser_registry;

use arrow::record_batch::RecordBatch;
pub use parser_registry::ParserRegistry;
use parser_registry::ParserRegistryError;
use std::path::Path;

pub type ParserError = ParserRegistryError;

pub fn try_parse(file_path: impl AsRef<Path>) -> Result<Vec<RecordBatch>, ParserError> {
    let parser_registry = ParserRegistry::default();
    parser_registry.parse(file_path)
}
