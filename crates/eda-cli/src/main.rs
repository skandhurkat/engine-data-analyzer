use clap::Parser;
use eda_core::parsers::try_parse;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Arguments {
    input_file_path: PathBuf,
    #[command(flatten)]
    verbosity: clap_verbosity_flag::Verbosity<clap_verbosity_flag::WarnLevel>,
}

fn main() -> ExitCode {
    let args: Arguments = Arguments::parse();
    let file_path = &args.input_file_path;

    env_logger::Builder::new()
        .filter_level(args.verbosity.log_level_filter())
        .init();

    println!("Reading {}", file_path.display());

    match try_parse(file_path) {
        Ok(record_batches) => {
            println!(
                "Detected {} frames, total rows: {}",
                record_batches.len(),
                record_batches.iter().map(|rb| rb.num_rows()).sum::<usize>()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            for cause in std::iter::successors(e.source(), |&s| s.source()) {
                eprintln!("  caused by: {cause}");
            }
            ExitCode::FAILURE
        }
    }
}
