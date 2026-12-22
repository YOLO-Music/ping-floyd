//! What this process has used so far: whether its plug-ins still load.
use std::time::Duration;

/// Counted since the process started, but for `memory`: what is in RAM now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Load {
    pub(crate) cpu: Duration,
    pub(crate) memory: u64,
    /// Bytes read from files.
    pub(crate) read: u64,
}

/// `None`: the OS wouldn't say.
#[cfg(windows)]
pub(crate) fn load() -> Option<Load> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, IO_COUNTERS};

    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime); // of 100 ns
    let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    let mut io = IO_COUNTERS::default();
    // SAFETY: this process's own pseudo-handle, and out-parameters that live through each call, the size given being
    // the struct's.
    unsafe {
        let me = GetCurrentProcess();
        GetProcessTimes(me, &raw mut made, &raw mut ended, &raw mut kernel, &raw mut user).ok()?;
        K32GetProcessMemoryInfo(me, &raw mut memory, size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
            .ok()
            .ok()?;
        GetProcessIoCounters(me, &raw mut io).ok()?;
    }
    Some(Load {
        cpu: Duration::from_nanos((ticks(kernel) + ticks(user)).saturating_mul(100)),
        memory: memory.WorkingSetSize as u64,
        read: io.ReadTransferCount,
    })
}

/// `None`: the OS wouldn't say.
#[cfg(target_os = "macos")]
pub(crate) fn load() -> Option<Load> {
    // SAFETY: plain C structs, for which all-zero is valid.
    let (mut times, mut used): (libc::rusage, libc::rusage_info_v2) = unsafe { std::mem::zeroed() };
    // SAFETY: this process, and out-parameters of the kinds asked for that live through each call.
    let failed = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, &raw mut times)
            | libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, (&raw mut used).cast())
    };
    if failed != 0 {
        return None;
    }
    // from getrusage: the other's times are in the clock's own ticks
    let time = |t: libc::timeval| Duration::from_micros(t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64);
    Some(Load {
        cpu: time(times.ru_utime) + time(times.ru_stime),
        memory: used.ri_resident_size,
        read: used.ri_diskio_bytesread,
    })
}

/// Linux, which only our tests run on: `/proc`. `None`: the OS wouldn't say.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn load() -> Option<Load> {
    let file = |name: &str| std::fs::read_to_string(format!("/proc/self/{name}")).ok();
    let (stat, statm, io) = (file("stat")?, file("statm")?, file("io")?);
    // counted from after the program's name, which may hold spaces: the 12th and 13th, in hundredths of a second
    let mut times = stat.rsplit_once(')')?.1.split_whitespace().skip(11);
    let mut time = || times.next()?.parse::<u64>().ok();
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(Load {
        cpu: Duration::from_millis((time()? + time()?) * 10),
        memory: pages * 4096,
        read: io
            .lines()
            .find_map(|l| l.strip_prefix("rchar: "))?
            .trim()
            .parse()
            .ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_and_memory_show() {
        let was = load().unwrap();
        let held = vec![1u8; 32 << 20];
        let until = std::time::Instant::now() + Duration::from_millis(200);
        while std::time::Instant::now() < until {
            std::hint::black_box(&held);
        }
        let now = load().unwrap();
        assert!(now.cpu >= was.cpu + Duration::from_millis(50), "{was:?} {now:?}");
        // not that it grew: the allocator may hand out pages that were in RAM already
        assert!(now.memory >= held.len() as u64, "{was:?} {now:?}");
        assert!(now.read >= was.read);
    }
}
