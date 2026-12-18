use super::dynon::*;
use super::garmin::*;
use super::parser::{Parser, ParserError, ParserOutcome};
use arrow::record_batch::RecordBatch;
use log::trace;
use std::fs::File;
use std::io::{BufReader, Seek};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParserRegistryError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Arrow(#[from] arrow::error::ArrowError),
    #[error("No file extension detected")]
    NoFileExtension,
    #[error("Could not parse file {0:?}")]
    CannotParse(String),
    #[error("{parser} parser failed")]
    Parser {
        parser: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

impl From<ParserError> for ParserRegistryError {
    fn from(err: ParserError) -> Self {
        match err {
            ParserError::Io(e) => ParserRegistryError::Io(e),
            ParserError::Arrow(e) => ParserRegistryError::Arrow(e),
            ParserError::Parser { parser, source } => {
                ParserRegistryError::Parser { parser, source }
            }
        }
    }
}

pub struct ParserRegistry {
    parsers: Vec<Box<dyn Parser>>,
}

impl Default for ParserRegistry {
    fn default() -> Self {
        ParserRegistry {
            parsers: vec![Box::new(DynonFormat {}), Box::new(GarminFormat {})],
        }
    }
}

impl ParserRegistry {
    pub fn add_parser(&mut self, parser: Box<dyn Parser>) {
        self.parsers.push(parser);
    }

    pub fn parse(&self, path: impl AsRef<Path>) -> Result<Vec<RecordBatch>, ParserRegistryError> {
        let path = path.as_ref();
        let mut reader = BufReader::new(File::open(path)?);
        for parser in &self.parsers {
            let parser_name = parser.name();
            trace!("Trying parser {parser_name}");
            if parser.check_file_extension(path) {
                trace!("Extension matches for parser {parser_name}");
                match parser.parse(&mut reader)? {
                    ParserOutcome::Parsed(res) => {
                        trace!(
                            "Parsed file successfully as {parser_name}, found {} records",
                            res.len()
                        );
                        return Ok(res);
                    }
                    ParserOutcome::NotThisFormat => {
                        trace!("Parser {parser_name} rejected the file");
                        reader.rewind()?;
                        continue;
                    }
                }
            } else {
                trace!("Extension does not match for parser {parser_name}")
            }
        }
        Err(ParserRegistryError::CannotParse(
            path.to_string_lossy().into_owned(),
        ))
    }
}
