//! Whether an app's sound would carry ours. Process loopback takes the target's whole process tree, so it would
//! if the target is us, a process we started (pf-engine, whose plug-in editors are top-level windows), or a
//! process that started us (Explorer, a terminal, Steam): our tree is then inside its tree.

use std::collections::HashMap;
use std::iter::successors;

use ::windows::Win32::Foundation::FILETIME;
use ::windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use ::windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use super::Owned;
use super::graphics::own_pid;

/// Said when a window is Ping Floyd's own (its engine, a plug-in's editor).
pub(super) const OURS: &str = "That window is part of Ping Floyd (a plug-in or its engine), so its sound is the call itself: it's shared without sound.";
/// Said when a window's app started Ping Floyd.
pub(super) const STARTED_US: &str =
    "That app started Ping Floyd, so its sound would carry the call back to everyone: it's shared without sound.";

/// Why `pid`'s sound can't be shared, or `None` when it can.
pub(super) fn carries_ours(pid: u32) -> Option<&'static str> {
    let parents = snapshot();
    kin(pid, own_pid(), |child| parent_of(child, &parents))
}

/// `OURS` when `own` is `pid` or one of its ancestors, `STARTED_US` when `pid` is one of `own`'s; `parent_of`
/// answers each process's live parent.
fn kin(pid: u32, own: u32, parent_of: impl Fn(u32) -> Option<u32>) -> Option<&'static str> {
    // bounded: a pid reused in a loop can't spin us
    let up = |from: u32| successors(Some(from), |&p| parent_of(p)).take(64);
    if up(pid).any(|p| p == own) {
        Some(OURS)
    } else if up(own).any(|p| p == pid) {
        Some(STARTED_US)
    } else {
        None
    }
}

/// Every running process's parent pid.
fn snapshot() -> HashMap<u32, u32> {
    let mut parents = HashMap::new();
    // SAFETY: a process snapshot, closed when `snap` drops; entry has its size set as the API requires.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return parents;
        };
        let snap = Owned(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap.0, &raw mut entry).is_ok();
        while more {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            more = Process32NextW(snap.0, &raw mut entry).is_ok();
        }
    }
    parents
}

/// `child`'s parent, unless that pid is now a younger process (the parent exited and its pid was reused).
fn parent_of(child: u32, parents: &HashMap<u32, u32>) -> Option<u32> {
    let parent = *parents.get(&child)?;
    if parent == 0 || parent == child {
        return None;
    }
    match (created(parent), created(child)) {
        (Some(p), Some(c)) if p > c => None,
        _ => Some(parent), // unknown times: count it as related; refusing sound is the safe side
    }
}

/// When `pid` started, in 100 ns units.
fn created(pid: u32) -> Option<u64> {
    // SAFETY: a query-only handle, closed when it drops; valid out-pointers.
    unsafe {
        let process = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let (mut start, mut exit, mut kernel, mut user) = Default::default();
        GetProcessTimes(process.0, &raw mut start, &raw mut exit, &raw mut kernel, &raw mut user).ok()?;
        let FILETIME {
            dwLowDateTime: low,
            dwHighDateTime: high,
        } = start;
        Some((u64::from(high) << 32) | u64::from(low))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_tree_and_whoever_started_us_carry_our_sound() {
        // 1 explorer → 2 us → 3 engine → 4 editor helper; 5 an unrelated app under explorer
        let parents = HashMap::from([(2, 1), (3, 2), (4, 3), (5, 1)]);
        let k = |pid| kin(pid, 2, |c| parents.get(&c).copied());
        assert_eq!(k(2), Some(OURS));
        assert_eq!(k(4), Some(OURS));
        assert_eq!(k(1), Some(STARTED_US));
        assert_eq!(k(5), None);
        // a parent pid reused by a younger process is cut by parent_of, so it isn't our ancestor
        assert_eq!(kin(9, 2, |c| (c == 2).then_some(1)), None);
        // a reuse loop ends
        assert_eq!(
            kin(7, 2, |c| match c {
                7 => Some(8),
                8 => Some(7),
                _ => None,
            }),
            None
        );
    }

    #[test]
    fn a_child_we_start_and_our_parent_are_ours_and_a_stranger_isnt() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "ping", "-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert_eq!(carries_ours(child.id()), Some(OURS));
        let parents = snapshot();
        let parent = parent_of(own_pid(), &parents).unwrap();
        assert_eq!(carries_ours(parent), Some(STARTED_US));
        // pid 4 is System: neither ours nor an ancestor
        assert_eq!(carries_ours(4), None);
        let _ = child.kill();
        let _ = child.wait();
    }
}
