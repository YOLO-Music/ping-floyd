//! The mixer's own task and the UI's end of it.

use crate::platform::{MaybeSend, Storage};
use tokio::sync::{mpsc, watch};

use super::{EngineChange, Mixer, MixerCommand, MixerVm};
use crate::vm::Revised;

/// The mixer window's end of the mixer task.
pub struct MixerCore {
    pub commands: mpsc::UnboundedSender<MixerCommand>,
    pub vm: watch::Receiver<MixerVm>,
    /// What the engine must hear, in order; `pf-desktop` forwards it to `pf-engine`.
    pub engine: mpsc::UnboundedReceiver<EngineChange>,
}

/// Makes the mixer task over the saved mix. It sends the whole state to the engine first, then one change per
/// command. Spawn the future; it ends when `commands` is dropped.
pub fn spawn_mixer<St: Storage>(storage: St) -> (MixerCore, impl Future<Output = ()> + MaybeSend) {
    let (commands, mut rx) = mpsc::unbounded_channel();
    let (engine_tx, engine) = mpsc::unbounded_channel();
    let mut mixer = Mixer::load(&storage);
    let (vm_tx, vm) = watch::channel(mixer.vm());
    let task = async move {
        let mut first = mixer.start();
        first.extend(mixer.sync());
        for c in first {
            let _ = engine_tx.send(c);
        }
        // when the device last began to idle: its grace counts from then, whatever else comes meanwhile
        let mut idle_since: Option<tokio::time::Instant> = None;
        loop {
            idle_since = mixer
                .idle()
                .map(|_| idle_since.unwrap_or_else(tokio::time::Instant::now));
            let grace = async {
                match (idle_since, mixer.idle()) {
                    (Some(at), Some(d)) => tokio::time::sleep_until(at + d).await,
                    _ => std::future::pending().await,
                }
            };
            let cmd = tokio::select! {
                c = rx.recv() => match c {
                    Some(c) => c,
                    None => break,
                },
                () = grace => MixerCommand::Sleep,
            };
            for c in mixer.apply(cmd, &storage) {
                let _ = engine_tx.send(c); // nobody listening: no engine (the web, a test)
            }
            let next = mixer.vm();
            vm_tx.send_if_modified(|old| {
                let rev = old.revision;
                let mut next = next;
                next.revision = rev;
                if next == *old {
                    return false;
                }
                *next.revision_mut() += 1;
                *old = next;
                true
            });
        }
    };
    (MixerCore { commands, vm, engine }, task)
}
