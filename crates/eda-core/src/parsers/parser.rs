use arrow::record_batch::RecordBatch;
use std::io::BufRead;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParserError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Arrow(#[from] arrow::error::ArrowError),
    #[error("{parser} parser failed")]
    Parser {
        parser: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

impl ParserError {
    pub fn from_vendor(
        parser: &'static str,
        err: Box<dyn std::error::Error + Send + Sync>,
    ) -> Self {
        let err = match err.downcast::<std::io::Error>() {
            Ok(e) => return Self::Io(*e),
            Err(e) => e,
        };
        let err = match err.downcast::<arrow::error::ArrowError>() {
            Ok(e) => return Self::Arrow(*e),
            Err(e) => e,
        };
        Self::Parser {
            parser,
            source: err,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum ParserOutcome {
    Parsed(Vec<RecordBatch>),
    NotThisFormat,
}

pub trait Parser: Send + Sync {
    // Get the name of the vendor.
    fn name(&self) -> &'static str;

    // Parse the file, returning Ok(None) if the file cannot be recognized.
    // Does not check the file extension.
    fn parse(&self, reader: &mut dyn BufRead) -> Result<ParserOutcome, ParserError>;

    // Check if the file has a known extension.
    fn check_file_extension(&self, file_path: &Path) -> bool {
        let Some(ext) = file_path.extension().and_then(|e| e.to_str()) else {
            return false;
        };
        self.supported_extensions()
            .iter()
            .any(|e| e.eq_ignore_ascii_case(ext))
    }

    // Extensions supported by this parser.
    fn supported_extensions(&self) -> &'static [&'static str];
}
