//! Spawning the engine, watching it for crashes and hangs, blaming the plug-in, and reading its events.

use super::{
    HANG, Inner, LOG_MAX, MAX_CRASHES, Notice, POLL, Pulse, QUIT_GRACE, RESTART_DELAY, SLOW_HANG, Supervisor, WINDOW,
    lock, wait_for_engine,
};
use crate::os::{self};
use crate::shm::Shared;
use crate::wire::{self, EngineEvent, LIVE_PLUGINS, LivePlugins, Request};
use pf_plugins::PluginState;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering::{Acquire, Release};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// `engine.log`: what the engine's plug-ins print, up to [`LOG_MAX`] a run of the app; the rest is read and
/// dropped, so a chatty plug-in never blocks the engine on a full pipe.
pub(super) struct Log {
    pub(super) file: File,
    pub(super) written: u64,
}

fn drain_to_log(mut from: impl Read + Send + 'static, log: Arc<Mutex<Log>>) {
    let _ = std::thread::Builder::new().name("pf-engine-log".into()).spawn(move || {
        let mut buf = [0; 8_192];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                return;
            }
            let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
            let room = usize::try_from(LOG_MAX.saturating_sub(log.written)).unwrap_or(usize::MAX);
            let take = n.min(room);
            if take > 0 && log.file.write_all(&buf[..take]).is_ok() {
                log.written += take as u64;
            }
        }
    });
}

/// How an engine process ended.
enum End {
    /// The client quit.
    Quit,
    /// By itself: a crash.
    Exited,
    /// Killed for hanging, or for a broken events pipe.
    Hung,
}

impl Pulse {
    pub(super) fn new(shared: &Shared) -> Self {
        Self {
            beat: shared.beat.load(Acquire),
            at: Instant::now(),
            beating: false,
        }
    }

    pub(super) fn hung(&mut self, shared: &Shared, now: Instant) -> bool {
        // the marks before the beat: [`Shared::unmark`] beats first, so a mark seen gone comes with its beat
        let marked = shared.loading.load(Acquire) != 0 || shared.slow.load(Acquire) != 0;
        let beat = shared.beat.load(Acquire);
        if beat != self.beat {
            (self.beat, self.at, self.beating) = (beat, now, true);
        }
        now - self.at > if marked || !self.beating { SLOW_HANG } else { HANG }
    }
}

impl Supervisor {
    pub(super) fn spawn(&self) -> std::io::Result<Child> {
        let (events, writer, arg) = os::events_pipe()?;
        let mut command = Command::new(&self.config.exe);
        command
            .arg("--shm")
            .arg(&self.shm)
            .arg("--events")
            .arg(arg)
            .arg("--state")
            .arg(&self.config.state_dir)
            .args(&self.config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes up from a GUI app
        }
        let mut child = command.spawn()?;
        drop(writer); // the child's copy only: the reader ends when the engine does
        let _ = self.job.assign(&child);
        if let Ok(mut log) = self.log.lock() {
            let _ = writeln!(log.file, "--- pf-engine {} started", child.id());
        }
        if let Some(out) = child.stdout.take() {
            drain_to_log(out, Arc::clone(&self.log));
        }
        if let Some(err) = child.stderr.take() {
            drain_to_log(err, Arc::clone(&self.log));
        }
        let (inner, notices) = (Arc::clone(&self.inner), self.notices.clone());
        let _ = std::thread::Builder::new()
            .name("pf-engine-events".into())
            .spawn(move || read_events(events, &inner, &notices));
        Ok(child)
    }

    /// One engine process after another until the client quits or it gives up.
    pub(super) fn supervise(&self) {
        let mut crashes: Vec<Instant> = Vec::new();
        let mut strikes: Vec<Strike> = Vec::new();
        let mut restarted = false;
        loop {
            {
                let mut g = lock(&self.inner);
                if g.quitting {
                    return;
                }
                g.revive = false; // before the spawn: an Open sent while it fails still revives it
            }
            let mut child = match self.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = self
                        .notices
                        .send(Notice::SpawnFailed(format!("{}: {e}", self.config.exe.display())));
                    // as after giving up: an Open (the mixer's Retry) tries again, and says Restarted once it runs
                    restarted = true;
                    if !self.wait_for_revive() {
                        return;
                    }
                    continue;
                }
            };
            {
                let mut g = lock(&self.inner);
                let mut stdin = child.stdin.take().map(BufWriter::new);
                // the last engine's device died with it; this one is told to open its own just below
                self.shared.device.store(g.state.device_at_start(), Release);
                if let Some(pipe) = &mut stdin {
                    for request in g.state.requests() {
                        let _ = wire::write(pipe, &request);
                    }
                    for request in std::mem::take(&mut g.renders) {
                        if let Request::JamRender(r) = &request {
                            crate::render::mark_handed(&r.out);
                            g.rendering.push(r.clone());
                        }
                        let _ = wire::write(pipe, &request);
                    }
                }
                g.stdin = stdin;
                g.pid = Some(child.id());
                g.broken = false;
            }
            if restarted {
                let _ = self.notices.send(Notice::Restarted);
            }

            let end = self.watch(&mut child);
            let pid = {
                let mut g = lock(&self.inner);
                g.stdin = None;
                g.pid.take()
            };
            if matches!(end, End::Quit) {
                return;
            }
            // before the takes' `.done`: whoever reads one can tell it was this that ended the take (#1281)
            lock(&self.inner).ended += 1;
            // its takes end here, with what reached the disk (#1245)
            let takes = std::mem::take(&mut lock(&self.inner).state.jam_takes);
            for p in &takes {
                crate::jam::recover(p);
            }
            // and its rebounces: one it started and didn't end says so (a plug-in that crashed it would crash the
            // next engine too); one it never took up goes to the next engine
            {
                let mut g = lock(&self.inner);
                for r in std::mem::take(&mut g.rendering) {
                    if crate::render::told(&r.out) {
                        crate::render::unmark(&r.out);
                    } else if crate::render::started_path(&r.out).exists() {
                        crate::render::refuse(&r.out, "The engine stopped during the rebounce.");
                    } else if crate::render::run_path(&r.out).exists() {
                        wait_for_engine(&mut g, Request::JamRender(r));
                    }
                }
            }

            // A crash or a hang: count it, blame the plug-in it was in, restart (or give up).
            let now = Instant::now();
            crashes.retain(|t| now - *t < WINDOW);
            crashes.push(now);
            if let Some(culprit) = self.culprit(pid) {
                self.blame(culprit, now, &mut strikes);
            }
            if crashes.len() > MAX_CRASHES {
                let _ = self.notices.send(Notice::GaveUp);
                crashes.clear();
                lock(&self.inner).revive = false; // only an Open from now on starts it again
                if !self.wait_for_revive() {
                    return;
                }
            } else {
                let _ = self.notices.send(Notice::Restarting);
                let until = Instant::now() + RESTART_DELAY;
                while Instant::now() < until {
                    if lock(&self.inner).quitting {
                        return;
                    }
                    std::thread::sleep(POLL);
                }
            }
            restarted = true;
        }
    }

    /// Waits for the process to end, killing it if it hangs.
    fn watch(&self, child: &mut Child) -> End {
        let shared = &self.shared;
        let mut quit_at = None;
        let mut pulse = Pulse::new(shared);
        let (mut blocks, mut blocks_at) = (shared.blocks.load(Acquire), Instant::now());
        loop {
            if let Ok(Some(_)) | Err(_) = child.try_wait() {
                return if quit_at.is_some() { End::Quit } else { End::Exited };
            }
            let broken = {
                let g = lock(&self.inner);
                if quit_at.is_none() && g.quitting {
                    quit_at = Some(Instant::now());
                }
                g.broken
            };
            if quit_at.is_some_and(|t| t.elapsed() > QUIT_GRACE) {
                kill(child); // a plug-in hung its device's close
                return End::Quit;
            }
            let now = Instant::now();
            let main_hung = pulse.hung(shared, now);
            let n = shared.blocks.load(Acquire);
            if n != blocks {
                (blocks, blocks_at) = (n, now);
            }
            let audio_hung = shared.running.load(Acquire) != 0 && now - blocks_at > HANG;
            if quit_at.is_none() && (broken || main_hung || audio_hung) {
                kill(child);
                return End::Hung;
            }
            std::thread::sleep(POLL);
        }
    }

    /// The plug-in instance the crash marker names, if the file the dead engine wrote knows it. A load names a
    /// crash before a block does: the main thread loads while the audio thread runs the others. Both markers are
    /// cleared, so one crash is one strike even if the next engine dies before it clears them.
    pub(super) fn culprit(&self, pid: Option<u32>) -> Option<wire::LivePlugin> {
        let loading = self.shared.loading.swap(0, Acquire);
        let running = self.shared.running.swap(0, Acquire);
        let id = if loading != 0 { loading } else { running };
        let live: LivePlugins = std::fs::read(self.config.state_dir.join(LIVE_PLUGINS))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())?;
        (Some(live.pid) == pid).then(|| live.find(id).cloned()).flatten()
    }

    /// The plug-in gets a strike; its second in a minute at the same slot bypasses it there, if it's still the
    /// one in that slot.
    fn blame(&self, plugin: wire::LivePlugin, now: Instant, strikes: &mut Vec<Strike>) {
        strikes.retain(|s| now - s.at < WINDOW);
        let again = strikes.iter().any(|s| s.slot == plugin.at && s.uid == plugin.uid);
        if !again {
            strikes.push(Strike {
                at: now,
                slot: plugin.at,
                uid: plugin.uid,
            });
            return;
        }
        let Some((strip, slot)) = plugin.at else { return };
        strikes.retain(|s| s.slot != plugin.at);
        {
            let mut g = lock(&self.inner);
            let Some(spec) = g.state.slot(strip, slot).filter(|s| s.uid == plugin.uid) else {
                return;
            };
            spec.bypass = true;
        }
        let _ = self.notices.send(Notice::Bypassed {
            strip,
            slot,
            name: plugin.name,
            uid: plugin.uid,
        });
    }

    /// After giving up: waits until the app opens a device again (true) or quits (false).
    fn wait_for_revive(&self) -> bool {
        // no engine until the app opens one again: the rebounces waiting for one fail now, not whenever that is
        for request in std::mem::take(&mut lock(&self.inner).renders) {
            if let Request::JamRender(r) = request {
                crate::render::refuse(&r.out, "The engine stopped and won't restart until you open a device.");
            }
        }
        loop {
            {
                let g = lock(&self.inner);
                if g.quitting {
                    return false;
                }
                if g.revive {
                    return true;
                }
            }
            std::thread::sleep(POLL);
        }
    }
}

/// A crash blamed on a plug-in.
struct Strike {
    at: Instant,
    slot: Option<(usize, usize)>,
    uid: String,
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The engine's events, until its pipe ends: kept where they change the state, then passed on to the app.
fn read_events(events: std::io::PipeReader, inner: &Mutex<Inner>, notices: &Sender<Notice>) {
    let mut events = BufReader::new(events);
    loop {
        let event = match wire::read::<EngineEvent>(&mut events) {
            Ok(Some(event)) => event,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue, // in step still: skip it
            Ok(None) => return,
            Err(_) => {
                // out of step: restart the engine, and keep reading so it never blocks meanwhile
                lock(inner).broken = true;
                let _ = std::io::copy(&mut events, &mut std::io::sink());
                return;
            }
        };
        let mut refused = None;
        {
            let mut g = lock(inner);
            match &event {
                EngineEvent::State {
                    strip,
                    slot,
                    uid,
                    component,
                    controller,
                } => {
                    let state = PluginState {
                        component: component.clone(),
                        controller: controller.clone(),
                    };
                    if let Err(reason) = g.state.keep_state(*strip, *slot, uid, &state) {
                        refused = Some(EngineEvent::Failed {
                            what: "state".into(),
                            uid: None,
                            at: Some((*strip, *slot)),
                            reason,
                        });
                    }
                }
                EngineEvent::Ended { .. } => g.state.device = None, // until the app picks it again
                _ => {}
            }
        }
        if notices.send(Notice::Engine(event)).is_err() {
            return;
        }
        if let Some(refused) = refused {
            let _ = notices.send(Notice::Engine(refused));
        }
    }
}
