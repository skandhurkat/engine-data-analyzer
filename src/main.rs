#[macro_use]
extern crate uom;

use clap::Parser;
use std::path::PathBuf;

pub mod parsers;
pub mod schema;
pub mod units;

use parsers::dynon::*;

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Arguments {
    input_file_path: PathBuf,
    #[command(flatten)]
    verbosity: clap_verbosity_flag::Verbosity,
}

fn main() {
    let args: Arguments = Arguments::parse();
    let file_path = &args.input_file_path;

    env_logger::Builder::new()
        .filter_level(args.verbosity.log_level_filter())
        .init();

    println!("Reading {}", file_path.display());

    let res = try_parse_dynon(file_path);
    match res {
        Ok(record_batches) => {
            println!(
                "Detected {:?} frames, total rows: {:?}",
                record_batches.len(),
                record_batches.iter().map(|rb| rb.num_rows()).sum::<usize>()
            );
        }
        Err(error) => panic!("{error}"),
    }
}
