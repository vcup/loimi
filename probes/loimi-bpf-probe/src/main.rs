mod cli;
mod inspect;
mod runner;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::run(std::env::args_os().skip(1)) {
        Ok(Some(report)) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).expect("JSON report serialization")
            );
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(error) => {
            // Every operational/validation failure is a single JSON value on stdout.
            match serde_json::from_str::<serde_json::Value>(&error) {
                Ok(report) => println!(
                    "{}",
                    serde_json::to_string_pretty(&report).expect("JSON report serialization")
                ),
                Err(_) => println!(
                    "{}",
                    serde_json::json!({
                        "schema_version": 2, "status": "failed", "stage": "arguments", "error": error
                    })
                ),
            }
            ExitCode::FAILURE
        }
    }
}
