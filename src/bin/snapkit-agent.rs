#![cfg_attr(windows, windows_subsystem = "windows")]
use std::process::ExitCode;

fn main() -> ExitCode {
    match snapkit::serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", error.name());
            ExitCode::from(error as u8)
        }
    }
}
