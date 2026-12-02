pub mod dynon;

use dynon::{DynonParserError, try_parse_dynon};

use arrow::record_batch::RecordBatch;
use log::trace;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParserError {
    #[error(transparent)]
    DynonParserError(#[from] dynon::DynonParserError),
    #[error("Unrecognized file extension {0:?}")]
    UnrecognizedExtension(String),
    #[error("No file name extension detected")]
    NoFileExtension,
    #[error("Unable to parse file")]
    CannotParse,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("Failed to open file {path}: {source}")]
    OpenError {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub fn try_parse(file_path: impl AsRef<Path>) -> Result<Vec<RecordBatch>, ParserError> {
    let path = file_path.as_ref();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .ok_or(ParserError::NoFileExtension)?
        .to_ascii_lowercase();

    match ext.as_str() {
        "csv" => {
            trace!("Trying to parse CSV file {:?}", path);
            try_parse_csv(BufReader::new(File::open(path).map_err(|err| {
                ParserError::OpenError {
                    path: path.to_path_buf(),
                    source: err,
                }
            })?))
        }
        "jpi" => todo!("JPI parser"),
        other => Err(ParserError::UnrecognizedExtension(other.to_owned())),
    }
}

fn try_parse_csv<R: BufRead + Seek>(mut reader: R) -> Result<Vec<RecordBatch>, ParserError> {
    match try_parse_dynon(&mut reader) {
        Ok(batches) => return Ok(batches),
        Err(err @ DynonParserError::NotDynon { found: _ }) => {
            trace!("{err}; trying next parser");
        }
        Err(err) => return Err(err.into()),
    };
    reader.rewind()?;
    // TODO: Try parsing Garmin here.
    Err(ParserError::CannotParse)
}
