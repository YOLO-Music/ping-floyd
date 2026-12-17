//! Show the DAW you're in (opt-in): the open DAW's name from the process list. Only a name from pf-core's fixed
//! `DAW_NAMES` ever leaves this function, never a process's own name (today's `runningDaws`).
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

/// The first known DAW that is running. Slow (a process list): call it off the UI thread, at most once a minute.
#[must_use]
pub fn running_daw() -> Option<&'static str> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let names: Vec<String> = sys
        .processes()
        .values()
        .map(|p| p.name().to_string_lossy().into_owned())
        .collect();
    pf_core::people::daw_of(names.iter().map(String::as_str))
}
