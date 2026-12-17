//! The engine process. The app's `pf_engine::Client` starts it; its stdin and stdout are the control pipe.

use std::process::ExitCode;

fn main() -> ExitCode {
    match pf_engine::serve(std::env::args().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("pf-engine: {e}");
            ExitCode::FAILURE
        }
    }
}
