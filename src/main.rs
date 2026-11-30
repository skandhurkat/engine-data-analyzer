#[macro_use]
extern crate uom;

use clap::{ArgAction, Parser};

pub mod parsers;
pub mod schema;
pub mod units;

use parsers::dynon::*;

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Arguments {
    #[arg()]
    input_file_path: String,
    #[arg(short, long, default_value_t = 0, action = ArgAction::Count)]
    verbosity: u8,
}

fn main() {
    let args: Arguments = Arguments::parse();
    let file_path = &args.input_file_path;
    let log_level = if args.verbosity >= 5 {
        spdlog::Level::Trace
    } else if args.verbosity == 4 {
        spdlog::Level::Debug
    } else if args.verbosity == 3 {
        spdlog::Level::Info
    } else if args.verbosity == 2 {
        spdlog::Level::Warn
    } else if args.verbosity == 1 {
        spdlog::Level::Error
    } else {
        spdlog::Level::Critical
    };

    spdlog::default_logger().set_level_filter(spdlog::LevelFilter::MoreSevereEqual(log_level));

    println!("Reading {file_path}");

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
