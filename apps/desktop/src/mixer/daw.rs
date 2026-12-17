//! DAW hookup (#1135): which DAW is running, and where its output setting is.

/// A DAW: what its process name holds (lowercase), its name, and where its audio output is set.
const DAWS: &[(&[&str], &str, &str)] = &[
    (&["logic pro"], "Logic Pro", "Settings › Audio › Devices"),
    (&["ableton live", "live"], "Ableton Live", "Settings › Audio"),
    (&["reaper"], "REAPER", "Options › Settings › Audio › Device"),
    (&["pro tools", "protools"], "Pro Tools", "Setup › Playback Engine"),
    (&["fl studio", "fl64"], "FL Studio", "Options › Audio settings"),
    (&["cubase", "nuendo"], "Cubase", "Studio › Studio Setup › Audio System"),
    (&["studio one"], "Studio One", "Settings › Audio Setup"),
    (&["garageband"], "GarageBand", "Settings › Audio/MIDI"),
    (&["bitwig"], "Bitwig Studio", "Settings › Audio"),
];

/// The first DAW in a process list (one name per line): its name and where its output is set.
fn find(processes: &str) -> Option<(&'static str, &'static str)> {
    let names: Vec<String> = processes
        .lines()
        .map(|l| {
            // ps gives "Live", tasklist a quoted CSV row: "Ableton Live 12 Suite.exe","1234",…
            let name = l.trim().trim_start_matches('"');
            name.split('"')
                .next()
                .unwrap_or(name)
                .trim_end_matches(".exe")
                .to_lowercase()
        })
        .collect();
    DAWS.iter()
        .find(|(keys, ..)| {
            names
                .iter()
                .any(|n| keys.iter().any(|k| if *k == "live" { n == k } else { n.contains(k) }))
        })
        .map(|(_, name, at)| (*name, *at))
}

/// The DAW running now, if any (a process list; blocking, so off the UI thread).
pub fn running() -> Option<(&'static str, &'static str)> {
    let out = if cfg!(windows) {
        std::process::Command::new("tasklist")
            .args(["/fo", "csv", "/nh"])
            .output()
    } else {
        std::process::Command::new("ps").args(["-axco", "comm="]).output()
    };
    find(&String::from_utf8_lossy(&out.ok()?.stdout))
}

/// The steps for the DAW strip on `device`.
#[must_use]
pub fn steps(daw: Option<(&str, &str)>, device: &str) -> String {
    match daw {
        Some((name, at)) => {
            format!("In {name}: {at}, output {device}, on its Loopback (or the pair picked above)")
        }
        None => format!("In your DAW's audio settings: output {device}, on its Loopback (or the pair picked above)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_daw_in_ps_and_tasklist() {
        assert_eq!(find("launchd\nLive\nFinder\n").map(|d| d.0), Some("Ableton Live"));
        assert_eq!(
            find("\"Ableton Live 12 Suite.exe\",\"1234\",\"Console\"\n").map(|d| d.0),
            Some("Ableton Live")
        );
        assert_eq!(find("\"reaper.exe\",\"9\"\n").map(|d| d.0), Some("REAPER"));
        assert_eq!(find("Logic Pro X\n").map(|d| d.1), Some("Settings › Audio › Devices"));
        assert_eq!(find("LiveUpdate\nlivesync\n"), None, "only Live itself");
        assert!(steps(None, "Scarlett 2i2").contains("output Scarlett 2i2"));
    }
}
