//! The MIDI pedal: opening the input, what it sends, and its rows in the dialog.
use super::*;

impl Shell {
    /// Opens (or closes) the pedal the user chose, once the app can hear it.
    pub(super) fn sync_midi(&mut self) {
        let want = self.keys.midi_device.clone();
        if self.hot.pedal.is_none()
            && let (Some(name), Some(tx)) = (want, self.hot.midi_tx.clone())
        {
            match pf_midi::Pedal::open(&name, move |m| {
                let _ = tx.send(m);
            }) {
                Ok(p) => self.hot.pedal = Some(p),
                Err(e) => self.say_midi(&e),
            }
        } else if self.keys.midi_device.is_none() {
            self.hot.pedal = None;
        }
    }

    /// A MIDI status line for the dialog and the screen reader.
    pub(super) fn say_midi(&mut self, what: &str) {
        self.announcer.say(what);
        if let Some(sc) = &mut self.shortcuts {
            sc.status = what.into();
        }
    }

    /// A message from the pedal: learn it, or do what it is bound to (Mute toggles, push-to-talk holds).
    pub(super) fn midi_msg(&mut self, m: &pf_midi::Msg, cx: &mut Context<Self>) {
        let pf_midi::Msg::Data(data) = m else {
            // unplugged: a held talk ends with it
            self.hot.pedal = None;
            self.let_go(Talker::Pedal, cx);
            let name = self.keys.midi_device.clone().unwrap_or_default();
            self.say_midi(&format!("MIDI pedal {name} was unplugged."));
            cx.notify();
            return;
        };
        if let Some(Recording::Midi(action)) = self.shortcuts.as_ref().and_then(|s| s.recording.clone()) {
            if let Some((id, true)) = midi_event(data) {
                self.keys.bind_midi(action, id);
                if let Some(sc) = &mut self.shortcuts {
                    (sc.recording, sc.capture) = (None, None);
                    sc.status.clear();
                }
                self.save_keys(cx);
            }
            return;
        }
        match midi_action(data, &self.keys.midi) {
            Some(("mute", true)) => self.toggle_mic(false, cx),
            Some(("ptt", true)) => self.talk(Talker::Pedal),
            Some(("ptt", false)) => self.let_go(Talker::Pedal, cx),
            _ => {}
        }
    }

    /// The MIDI pedal's section: the input, and Learn for Mute and push-to-talk.
    pub(super) fn midi_rows(
        &mut self,
        body: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let picker = self.hot.midi_picker.get_or_insert_with(|| {
            let t = cx.weak_entity();
            cx.new(|cx| {
                Picker::new(
                    move |picked, _, cx| {
                        let Picked::Row(name) = picked else { return };
                        t.update(cx, |s, cx| s.use_midi(Some(name).filter(|n| !n.is_empty()), cx))
                            .ok();
                    },
                    cx,
                )
            })
        });
        let picker = picker.clone();
        let content = midi_choices(self.keys.midi_device.as_deref(), &self.hot.devices);
        picker.update(cx, |p, _| p.set(content));
        // a pedal plugged in since the dialog opened is in the list by the time it opens
        let t = cx.weak_entity();
        let pick = div()
            .id("midi-device")
            .flex_1()
            .min_w(gpui::px(0.))
            .capture_any_mouse_down(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.hot.devices = pf_midi::inputs();
                    cx.notify();
                })
                .ok();
            })
            .child(picker);
        let mut body = body
            .child(heading("MIDI pedal (works with the app in the background)"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(gpui::rems(160. / 16.)).child("Input"))
                    .child(pick),
            );
        for (action, label) in PEDAL {
            let id = self.keys.midi.get(action).map(String::as_str);
            let text = if id.is_some() { midi_text(id) } else { "Learn".into() };
            let clear = id.map(|_| Recording::Midi(action));
            body = body.child(self.key_row(
                match action {
                    "mute" => "midi-mute",
                    _ => "midi-ptt",
                },
                label,
                text,
                Recording::Midi(action),
                clear,
                cx,
            ));
        }
        body
    }

    /// The pedal listens to this input from now on; `None`: to none.
    pub(super) fn use_midi(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.keys.midi_device = name;
        self.hot.pedal = None;
        self.sync_midi();
        self.save_keys(cx);
    }
}

/// The MIDI inputs as the picker's rows: None first, then what's plugged in (and the chosen one if it isn't).
pub(in crate::views) fn midi_choices(current: Option<&str>, devices: &[String]) -> Content {
    let row = |key: &str, name: &str, picked: bool| Choice {
        key: key.into(),
        name: name.into(),
        label: name.into(),
        picked,
        ..Choice::default()
    };
    let mut rows = vec![row("", "None", current.is_none())];
    rows.extend(devices.iter().map(|d| row(d, d, current == Some(d))));
    let gone = current.filter(|c| !devices.iter().any(|d| d == c));
    Content {
        face: Face {
            lines: (current.unwrap_or("Choose an input").into(), String::new()),
            label: format!("MIDI input: {}. Change", current.unwrap_or("none")),
            selector: "midi-input".into(),
            warn: gone.map(|_| ("Unplugged".into(), false)),
            ..Face::default()
        },
        title: "MIDI input".into(),
        sections: vec![Section {
            rows,
            ..Section::default()
        }],
        ..Content::default()
    }
}
