//! The comparison harness (ADR-004): runs today's app and Next with the same script and prints one Markdown table.
//!
//! Usage: `bench --old <exe> --next <exe> [--runs 20] [--cold-cmd <cmd>] [--old-size <path>] [--next-size <path>]`
//!
//! Or `bench --round-trip --engine <pf-engine exe> --device <backend>:<id> [--io <out>,<in>] [--runs 5]`: the
//! engine's measured round trip at 64, 128 and 256 frames (#934). It sends a −6 dBFS click: cable that output
//! to that input, never speakers.
//!
//! Both apps run with `--mute-audio --bench-log <file>` and must write a `first interactive frame unix_ms=<n>` line.
//! The hardware rows are placeholders that name the existing scripts to run.
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail};
use pf_engine::{BackendKind, Client, Config, DeviceSpec, EngineEvent, Notice, Request};
use sysinfo::{Pid, System};

const FRAME_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_SETTLE: Duration = Duration::from_millis(1500);

/// Rows this harness can't measure without hardware or a call: (metric, how to measure today's app).
const PLACEHOLDERS: &[(&str, &str)] = &[
    (
        "Round trip 64 / 128 / 256 frames",
        "pf-host has no loopback measure: by hand on a cable (old); `bench --round-trip` (Next)",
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

/// The buffer sizes the round trip is measured at (M4's "done when").
const BUFFERS: [u32; 3] = [64, 128, 256];

/// `--round-trip`: the engine's measured round trip (#934) on one device, through a loopback cable.
#[derive(Debug, PartialEq)]
struct RoundTrip {
    engine: PathBuf,
    backend: BackendKind,
    device: String,
    output: usize,
    input: usize,
    runs: usize,
}

fn backend_of(name: &str) -> Result<BackendKind> {
    Ok(match name {
        "null" => BackendKind::Null,
        "wasapi" => BackendKind::Wasapi,
        "wasapi-exclusive" => BackendKind::WasapiExclusive,
        "asio" => BackendKind::Asio,
        "coreaudio" => BackendKind::CoreAudio,
        _ => bail!("unknown backend {name}: null, wasapi, wasapi-exclusive, asio or coreaudio"),
    })
}

/// `--round-trip --engine <exe> --device <backend>:<id> [--io <out>,<in>] [--runs n]`.
fn parse_round_trip(args: &[String]) -> Result<RoundTrip> {
    let (mut engine, mut device, mut io, mut runs) = (None, None, (0, 0), 5);
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or_else(|| anyhow!("{a} needs a value"));
        match a.as_str() {
            "--engine" => engine = Some(PathBuf::from(val()?)),
            "--device" => device = Some(val()?.clone()),
            "--io" => {
                let v = val()?;
                let (o, i) = v.split_once(',').ok_or_else(|| anyhow!("--io wants <out>,<in>"))?;
                io = (o.parse().context("--io output")?, i.parse().context("--io input")?);
            }
            "--runs" => runs = val()?.parse().context("--runs wants a number")?,
            _ => bail!("unknown argument {a}"),
        }
    }
    let device = device.ok_or_else(|| anyhow!("give --device <backend>:<id>"))?;
    let (backend, id) = device
        .split_once(':')
        .ok_or_else(|| anyhow!("--device wants <backend>:<id>"))?;
    if runs == 0 {
        bail!("--runs must be at least 1");
    }
    Ok(RoundTrip {
        engine: engine.ok_or_else(|| anyhow!("give --engine <pf-engine exe>"))?,
        backend: backend_of(backend)?,
        device: id.to_owned(),
        output: io.0,
        input: io.1,
        runs,
    })
}

/// The engine's next event that `want` takes, within 10 s; a `Failed` ends it.
fn next_event<T>(notices: &Receiver<Notice>, want: impl Fn(&EngineEvent) -> Option<T>) -> Result<T> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let n = notices
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .map_err(|_| anyhow!("the engine didn't answer"))?;
        let Notice::Engine(e) = n else { continue };
        if let Some(t) = want(&e) {
            return Ok(t);
        }
        if let EngineEvent::Failed { what, reason, .. } = e {
            bail!("{what}: {reason}");
        }
    }
}

/// Each buffer size's measured round trips, in frames.
fn measure_round_trips(rt: &RoundTrip, tmp: &Path) -> Result<Vec<(u32, Vec<f64>)>> {
    let (client, notices) = Client::start(Config {
        exe: rt.engine.clone(),
        state_dir: tmp.join("engine"),
        args: Vec::new(),
    })?;
    next_event(&notices, |e| matches!(e, EngineEvent::Ready).then_some(()))?;
    let mut rows = Vec::new();
    for buffer in BUFFERS {
        client.send(&Request::Open {
            device: DeviceSpec {
                backend: rt.backend,
                id: rt.device.clone(),
                sample_rate: 48_000,
                buffer,
                inputs: 2,
                outputs: 2,
            },
        });
        next_event(&notices, |e| matches!(e, EngineEvent::Opened { .. }).then_some(()))?;
        let mut frames = Vec::new();
        for _ in 0..rt.runs {
            client.send(&Request::Measure {
                output: rt.output,
                input: rt.input,
            });
            let got = next_event(&notices, |e| match e {
                EngineEvent::RoundTrip { frames } => Some(*frames),
                _ => None,
            })?;
            frames.push(f64::from(got.ok_or_else(|| {
                anyhow!(
                    "no click came back at {buffer} frames: is output {} cabled to input {}?",
                    rt.output,
                    rt.input
                )
            })?));
        }
        rows.push((buffer, frames));
    }
    Ok(rows)
}

fn render_round_trips(machine: &str, rt: &RoundTrip, rows: &[(u32, Vec<f64>)]) -> String {
    let mut s = format!(
        "### {machine}: round trip on {} ({:?})\n\nMedian / p95 over {} runs, output {} cabled to input {}, 48 kHz. \
         Today's app: pf-host has no loopback measure, so by hand on the same cable.\n\n\
         | Buffer | Next (frames) | Next (ms) |\n|---|---|---|\n",
        rt.device, rt.backend, rt.runs, rt.output, rt.input
    );
    for (buffer, frames) in rows {
        let ms: Vec<f64> = frames.iter().map(|f| f / 48.0).collect();
        let (fr, ms) = (
            cell(frames, "frames"),
            median_p95(&ms).map_or_else(|| "n/a".into(), |(m, p)| format!("{m:.2} / {p:.2} ms")),
        );
        let _ = writeln!(s, "| {buffer} | {fr} | {ms} |");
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tmp = std::env::temp_dir().join(format!("pf-bench-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    if args.first().is_some_and(|a| a == "--round-trip") {
        let rt = parse_round_trip(&args)?;
        let rows = measure_round_trips(&rt, &tmp);
        let _ = std::fs::remove_dir_all(&tmp);
        std::io::stdout().write_all(render_round_trips(&machine_name(), &rt, &rows?).as_bytes())?;
        return Ok(());
    }
    let o = parse_args(args)?;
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
    fn round_trip_args() {
        let args = [
            "--round-trip",
            "--engine",
            "e",
            "--device",
            "asio:Focusrite USB ASIO",
            "--io",
            "2,1",
        ];
        let rt = parse_round_trip(&args.map(String::from)).unwrap();
        assert_eq!(
            (rt.backend, rt.device.as_str(), rt.output, rt.input, rt.runs),
            (BackendKind::Asio, "Focusrite USB ASIO", 2, 1, 5)
        );
        assert!(parse_round_trip(&["--round-trip", "--engine", "e"].map(String::from)).is_err());
        assert!(parse_round_trip(&["--round-trip", "--engine", "e", "--device", "midi:x"].map(String::from)).is_err());
        let t = render_round_trips("m", &rt, &[(64, vec![96.0, 96.0])]);
        assert!(t.contains("| 64 | 96 / 96 frames | 2.00 / 2.00 ms |"), "{t}");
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
