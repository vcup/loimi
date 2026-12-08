mod cli;
mod inspect;
mod runner;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run(std::env::args_os().skip(1)) {
        Ok(report) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).expect("JSON report")
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{}", error);
            ExitCode::FAILURE
        }
    }
}
