//! A MIDI keyboard on the inspector's instrument track (#1387): pick an input and its keys play the plug-in live.
use gpui::{AppContext as _, Context, Entity, InteractiveElement as _, ParentElement as _, Styled as _, div};
use pf_midi::Msg;

use super::JamView;
use super::instrument::Here;
use crate::views::shortcuts::midi_choices;
use crate::widgets::picker::{Picked, Picker};

// shortcut: the pick lasts while the app runs, and a key passes through the window's thread (a few ms); keep it in the
// jam `Layout` and send from the MIDI thread if people play on it for real
pub(super) struct Keyboard {
    /// Open while an input is picked: it lets the input go when it drops. Its keys pass through this process, so
    /// App Nap is off as long (#1613).
    input: Option<(pf_midi::Pedal, pf_mac::Activity)>,
    name: Option<String>,
    devices: Vec<String>,
    picker: Entity<Picker>,
    /// The stem its held keys sound on.
    stem: Option<usize>,
}

/// A note message's key and velocity (0: let go); `None` for anything else.
fn note(data: &[u8]) -> Option<(u8, u8)> {
    match *data {
        [status, key, velocity, ..] if key < 128 && velocity < 128 => match status >> 4 {
            9 => Some((key, velocity)),
            8 => Some((key, 0)),
            _ => None,
        },
        _ => None,
    }
}

impl Keyboard {
    pub(super) fn new(cx: &mut Context<JamView>) -> Self {
        let me = cx.weak_entity();
        let picker = cx.new(|cx| {
            Picker::new(
                move |picked, _, cx| {
                    let Picked::Row(name) = picked else { return };
                    me.update(cx, |s, cx| s.use_keyboard(Some(name).filter(|n| !n.is_empty()), cx))
                        .ok();
                },
                cx,
            )
        });
        Self {
            input: None,
            name: None,
            devices: Vec::new(),
            picker,
            stem: None,
        }
    }
}

impl JamView {
    /// The inspector's input picker.
    pub(super) fn keyboard_pick(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let content = midi_choices(self.keyboard.name.as_deref(), &self.keyboard.devices);
        self.keyboard.picker.update(cx, |p, _| p.set(content));
        // one plugged in since is in the list by the time it opens
        div()
            .id("jam-keyboard")
            .flex_1()
            .min_w(gpui::px(0.))
            .capture_any_mouse_down(cx.listener(|s, _, _, cx| {
                s.keyboard.devices = pf_midi::inputs();
                cx.notify();
            }))
            .child(self.keyboard.picker.clone())
    }

    fn use_keyboard(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.keyboard.input = None;
        self.keyboard_up();
        self.keyboard.name.clone_from(&name);
        if let Some(name) = name {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            match pf_midi::Pedal::open(&name, move |m| {
                let _ = tx.send(m);
            }) {
                Ok(p) => self.keyboard.input = Some((p, pf_mac::Activity::begin("Playing a MIDI keyboard"))),
                Err(e) => {
                    self.keyboard.name = None;
                    self.status = Some(e);
                }
            }
            cx.spawn(async move |this, cx| {
                while let Some(m) = rx.recv().await {
                    if this.update(cx, |s, cx| s.keyboard_msg(&m, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn keyboard_msg(&mut self, m: &Msg, cx: &mut Context<Self>) {
        let Msg::Data(data) = m else {
            self.keyboard.input = None;
            self.keyboard_up();
            let name = self.keyboard.name.take().unwrap_or_default();
            self.status = Some(format!("MIDI keyboard {name} was unplugged."));
            return cx.notify();
        };
        self.keyboard_follow();
        if let (Some((key, velocity)), Some(stem)) = (note(data), self.keyboard_stem()) {
            self.keyboard.stem = Some(stem);
            self.player.key(stem, key, velocity);
        }
    }

    /// The stem of the inspector's track, if its instrument plays.
    fn keyboard_stem(&self) -> Option<usize> {
        let s = self.song.as_ref()?;
        match self.instrument(&s.tracks.get(self.picked_track(s))?.id)?.1 {
            Here::Plays(k) => Some(k),
            _ => None,
        }
    }

    /// Another track is picked: what is held on the last one is let go of.
    pub(super) fn keyboard_follow(&mut self) {
        if self.keyboard.stem.is_some() && self.keyboard.stem != self.keyboard_stem() {
            self.keyboard_up();
        }
    }

    fn keyboard_up(&mut self) {
        if self.keyboard.stem.take().is_some() {
            self.player.keys_up();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_note_messages_play() {
        assert_eq!(super::note(&[0x93, 60, 100]), Some((60, 100)));
        assert_eq!(super::note(&[0x90, 60, 0]), Some((60, 0)), "how many keyboards let go");
        assert_eq!(super::note(&[0x80, 60, 64]), Some((60, 0)));
        assert_eq!(super::note(&[0xb0, 64, 127]), None, "a pedal");
        assert_eq!(super::note(&[0x90, 60]), None);
    }
}
