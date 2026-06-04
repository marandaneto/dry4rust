use dry4rust::{
    find_duplicates, format_json, format_jsonl, format_text, parse_args, usage, Error, OutputFormat,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let options = match parse_args(args) {
        Ok(options) => options,
        Err(Error::InvalidArgs(message)) => {
            eprintln!("error: {message}\n");
            eprint!("{}", usage());
            return ExitCode::from(2);
        }
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    if options.help {
        print!("{}", usage());
        return ExitCode::SUCCESS;
    }

    let candidates = match find_duplicates(&options) {
        Ok(candidates) => candidates,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    match options.format {
        OutputFormat::Text => print!("{}", format_text(&candidates)),
        OutputFormat::Json => match format_json(&candidates) {
            Ok(output) => print!("{output}"),
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::from(1);
            }
        },
        OutputFormat::Jsonl => match format_jsonl(&candidates) {
            Ok(output) => print!("{output}"),
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::from(1);
            }
        },
    }

    ExitCode::SUCCESS
}
