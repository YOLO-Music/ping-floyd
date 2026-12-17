//! The comparison harness (ADR-004): runs today's app and Next with the same script and prints one Markdown table.
//!
//! Usage: `bench --old <exe> --next <exe> [--runs 20] [--cold-cmd <cmd>] [--old-size <path>] [--next-size <path>]`
//!
//! Both apps run with `--mute-audio --bench-log <file>` and must write a `first interactive frame unix_ms=<n>` line.
//! The hardware rows are placeholders that name the existing scripts to run.
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail};
use sysinfo::{Pid, System};

const FRAME_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_SETTLE: Duration = Duration::from_millis(1500);

/// Rows this harness can't measure without hardware or a call: (metric, how to measure today's app).
const PLACEHOLDERS: &[(&str, &str)] = &[
    (
        "Round trip 64 / 128 / 256 frames",
        "`npm run monitor-latency` (old); the same loopback script (Next)",
    ),
    (
        "Mouth-to-ear in a call",
        "`npm run latency` (old); the same harness ported (Next)",
    ),
    ("CPU and memory in a call (4 people)", "a live call"),
    (
        "Input-to-paint, chat frame times",
        "Chrome tracing (old); GPUI frame log (Next)",
    ),
    (
        "Dropouts under UI stress, CPU per strip",
        "an audio interface and the engine",
    ),
];

#[derive(Debug, Default, PartialEq)]
struct Opts {
    old: Option<PathBuf>,
    next: Option<PathBuf>,
    runs: usize,
    cold_cmd: Option<String>,
    old_size: Option<PathBuf>,
    next_size: Option<PathBuf>,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Opts> {
    let mut o = Opts {
        runs: 20,
        ..Opts::default()
    };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or_else(|| anyhow!("{a} needs a value"));
        match a.as_str() {
            "--old" => o.old = Some(val()?.into()),
            "--next" => o.next = Some(val()?.into()),
            "--old-size" => o.old_size = Some(val()?.into()),
            "--next-size" => o.next_size = Some(val()?.into()),
            "--cold-cmd" => o.cold_cmd = Some(val()?),
            "--runs" => o.runs = val()?.parse().context("--runs wants a number")?,
            _ => bail!("unknown argument {a}"),
        }
    }
    if o.runs == 0 {
        bail!("--runs must be at least 1");
    }
    if o.old.is_none() && o.next.is_none() {
        bail!("give --old and/or --next");
    }
    Ok(o)
}

/// Median and 95th percentile (nearest rank) of `xs`.
fn median_p95(xs: &[f64]) -> Option<(f64, f64)> {
    if xs.is_empty() {
        return None;
    }
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    let med = if n % 2 == 1 {
        v[n / 2]
    } else {
        f64::midpoint(v[n / 2 - 1], v[n / 2])
    };
    let rank = (0.95 * n as f64).ceil() as usize;
    Some((med, v[rank.clamp(1, n) - 1]))
}

/// The `unix_ms=` value on the first-interactive-frame line.
fn parse_frame_ms(log: &str) -> Option<u128> {
    let line = log.lines().find(|l| l.contains("first interactive frame"))?;
    line.split_whitespace()
        .find_map(|w| w.strip_prefix("unix_ms=")?.parse().ok())
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// `root` and all its descendants.
fn tree(sys: &System, root: Pid) -> Vec<Pid> {
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i];
        out.extend(
            sys.processes()
                .iter()
                .filter(|(_, p)| p.parent() == Some(parent))
                .map(|(pid, _)| *pid),
        );
        i += 1;
    }
    out
}

/// Private memory of the tree in MB. Windows: commit charge (Private Bytes); elsewhere: resident set
/// (shortcut: Mac wants `footprint`, swap it in when the Mac numbers matter).
fn private_mb(sys: &System, pids: &[Pid]) -> f64 {
    let bytes: u64 = pids
        .iter()
        .filter_map(|p| sys.process(*p))
        .map(|p| if cfg!(windows) { p.virtual_memory() } else { p.memory() })
        .sum();
    bytes as f64 / 1_048_576.0
}

struct Sample {
    start_ms: f64,
    mem_mb: f64,
}

/// One launch: time to the first interactive frame, then idle memory, then kill the tree.
fn run_once(exe: &Path, dir: &Path, n: usize) -> Result<Sample> {
    let log = dir.join(format!("bench-{n}.log"));
    let _ = std::fs::remove_file(&log);
    let t0 = unix_ms();
    let mut child = Command::new(exe)
        .arg("--mute-audio")
        .arg("--bench-log")
        .arg(&log)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    let root = Pid::from_u32(child.id());
    let deadline = Instant::now() + FRAME_TIMEOUT;
    let frame = loop {
        if let Some(ms) = std::fs::read_to_string(&log).ok().as_deref().and_then(parse_frame_ms) {
            break Ok(ms);
        }
        if Instant::now() > deadline || child.try_wait()?.is_some() {
            break Err(anyhow!("{} never logged a first interactive frame", exe.display()));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut sys = System::new();
    let mem = frame.as_ref().ok().map(|_| {
        std::thread::sleep(IDLE_SETTLE);
        sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
        private_mb(&sys, &tree(&sys, root))
    });
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    for pid in tree(&sys, root).iter().rev() {
        if let Some(p) = sys.process(*pid) {
            p.kill();
        }
    }
    let _ = child.wait();
    Ok(Sample {
        start_ms: frame?.saturating_sub(t0) as f64,
        mem_mb: mem.unwrap_or(0.0),
    })
}

fn size_mb(path: &Path) -> Result<f64> {
    fn bytes(p: &Path) -> std::io::Result<u64> {
        let m = std::fs::metadata(p)?;
        if !m.is_dir() {
            return Ok(m.len());
        }
        std::fs::read_dir(p)?.try_fold(0, |acc, e| Ok(acc + bytes(&e?.path())?))
    }
    Ok(bytes(path).with_context(|| format!("sizing {}", path.display()))? as f64 / 1_048_576.0)
}

fn run_cold_cmd(cmd: &str) -> Result<()> {
    let (sh, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
    if !Command::new(sh).args([flag, cmd]).status()?.success() {
        bail!("--cold-cmd failed");
    }
    Ok(())
}

/// One app's measurements, `None` where it wasn't given.
#[derive(Default)]
struct Column {
    cold: Vec<f64>,
    warm: Vec<f64>,
    mem: Vec<f64>,
    size: Option<f64>,
}

fn measure(exe: &Path, size_path: Option<&Path>, o: &Opts, tmp: &Path) -> Result<Column> {
    let mut c = Column {
        size: Some(size_mb(size_path.unwrap_or(exe))?),
        ..Column::default()
    };
    if let Some(cmd) = &o.cold_cmd {
        for n in 0..o.runs {
            run_cold_cmd(cmd)?;
            c.cold.push(run_once(exe, tmp, n)?.start_ms);
        }
    }
    run_once(exe, tmp, 0)?; // throwaway: puts the files in the cache
    for n in 0..o.runs {
        let s = run_once(exe, tmp, n)?;
        c.warm.push(s.start_ms);
        c.mem.push(s.mem_mb);
    }
    Ok(c)
}

fn cell(xs: &[f64], unit: &str) -> String {
    median_p95(xs).map_or_else(|| "n/a".into(), |(m, p)| format!("{m:.0} / {p:.0} {unit}"))
}

fn size_cell(x: Option<f64>) -> String {
    x.map_or_else(|| "n/a".into(), |v| format!("{v:.1} MB"))
}

fn render(machine: &str, runs: usize, cold: bool, old: &Column, next: &Column) -> String {
    let mut s =
        format!("### {machine}\n\nMedian / p95 over {runs} runs.\n\n| Metric | Today's app | Next |\n|---|---|---|\n");
    let mut row = |m: &str, a: String, b: String| {
        let _ = writeln!(s, "| {m} | {a} | {b} |");
    };
    if cold {
        row(
            "Cold start (first interactive frame)",
            cell(&old.cold, "ms"),
            cell(&next.cold, "ms"),
        );
    } else {
        row(
            "Cold start (first interactive frame)",
            "needs a cache flush: pass `--cold-cmd`".into(),
            "same".into(),
        );
    }
    row(
        "Warm start (first interactive frame)",
        cell(&old.warm, "ms"),
        cell(&next.warm, "ms"),
    );
    row(
        "Memory, idle (process tree, private)",
        cell(&old.mem, "MB"),
        cell(&next.mem, "MB"),
    );
    row("Install size", size_cell(old.size), size_cell(next.size));
    for (m, how) in PLACEHOLDERS {
        row(m, format!("needs hardware: {how}"), "needs hardware".into());
    }
    s
}

fn machine_name() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "this machine".into());
    format!("{host} ({} {})", std::env::consts::OS, std::env::consts::ARCH)
}

fn main() -> Result<()> {
    let o = parse_args(std::env::args().skip(1))?;
    let tmp = std::env::temp_dir().join(format!("pf-bench-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let col = |exe: &Option<PathBuf>, size: &Option<PathBuf>| -> Result<Column> {
        exe.as_deref()
            .map_or_else(|| Ok(Column::default()), |e| measure(e, size.as_deref(), &o, &tmp))
    };
    let old = col(&o.old, &o.old_size);
    let next = col(&o.next, &o.next_size);
    let _ = std::fs::remove_dir_all(&tmp);
    let table = render(&machine_name(), o.runs, o.cold_cmd.is_some(), &old?, &next?);
    std::io::stdout().write_all(table.as_bytes())?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn median_and_p95() {
        let xs: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(median_p95(&xs), Some((10.5, 19.0)));
        assert_eq!(median_p95(&[5.0]), Some((5.0, 5.0)));
        assert_eq!(median_p95(&[]), None);
    }

    #[test]
    fn reads_the_frame_line() {
        let log = "boot\nfirst interactive frame unix_ms=1700 since_start_ms=40\n";
        assert_eq!(parse_frame_ms(log), Some(1700));
        assert_eq!(parse_frame_ms("nothing"), None);
    }

    #[test]
    fn args() {
        let a = parse_args(["--next", "x", "--runs", "3"].map(String::from)).unwrap();
        assert_eq!((a.runs, a.next), (3, Some("x".into())));
        assert!(parse_args(["--runs", "3"].map(String::from)).is_err());
        assert!(parse_args(["--next", "x", "--runs", "0"].map(String::from)).is_err());
    }

    #[test]
    fn table_has_a_row_per_metric() {
        let c = Column {
            warm: vec![100.0],
            mem: vec![50.0],
            size: Some(1.0),
            ..Column::default()
        };
        let t = render("m", 1, false, &c, &Column::default());
        assert!(t.contains("| Warm start (first interactive frame) | 100 / 100 ms | n/a |"));
        assert_eq!(
            t.lines().filter(|l| l.starts_with("| ")).count(),
            1 + 4 + PLACEHOLDERS.len()
        );
    }
}
