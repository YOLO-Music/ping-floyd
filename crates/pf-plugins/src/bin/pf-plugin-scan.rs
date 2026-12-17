//! The out-of-process plug-in scanner: `pf-plugin-scan <bundle>` prints what the bundle offers, one tagged line
//! per plug-in, and exits non-zero if it can't load it. `pf_plugins::scan_bundle` runs it.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(bundle) = std::env::args_os().nth(1) else {
        eprintln!("usage: pf-plugin-scan <bundle.vst3>");
        return ExitCode::from(2);
    };
    match pf_plugins::scan_child(Path::new(&bundle), &mut std::io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
