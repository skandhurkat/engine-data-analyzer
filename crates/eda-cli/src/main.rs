use clap::Parser;
use eda_core::parsers::try_parse;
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

    let res = try_parse(file_path);
    match res {
        Ok(record_batches) => {
            println!(
                "Detected {:?} frames, total rows: {:?}",
                record_batches.len(),
                record_batches.iter().map(|rb| rb.num_rows()).sum::<usize>()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            let mut source = std::error::Error::source(&e);
            while let Some(s) = source {
                eprintln!("  caused by: {s}");
                source = s.source();
            }
            ExitCode::FAILURE
        }
    }
}
