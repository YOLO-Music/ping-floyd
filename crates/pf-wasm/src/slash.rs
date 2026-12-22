//! The `/` commands and invites by who (#547) for the page: pf-core's `slash` and `inviting`, over JSON.
use pf_core::chat::slash::{self, Here, Outcome};
use pf_core::inviting::{self, Inviter, Near, Step};
use pf_proto::MemberId;
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

/// `Here`, as the page tells it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Told {
    am_admin: bool,
    room_has_admin: bool,
    channel: Option<String>,
    members: Vec<(MemberId, String)>,
    babytalk: bool,
    near: Vec<Near>,
    room: Option<String>,
}

impl Told {
    fn read(here: &str) -> Result<Self, JsError> {
        serde_json::from_str(here).map_err(|e| JsError::new(&e.to_string()))
    }

    fn here(&self) -> Here<'_> {
        Here {
            am_admin: self.am_admin,
            room_has_admin: self.room_has_admin,
            channel: self.channel.as_deref(),
            members: &self.members,
            babytalk: self.babytalk,
            near: &self.near,
            room: self.room.as_deref(),
        }
    }
}

fn step(s: Step) -> Value {
    match s {
        Step::Send(room, c) => json!({"t": "send", "room": room, "c": c}),
        Step::Done(text) => json!({"t": "done", "text": text}),
        Step::Failed(text) => json!({"t": "say", "text": text}),
    }
}

/// Runs what's typed after a `/`, and carries an invite through its two steps. Every answer is a step for the page: `chat`
/// (send `text` as a message), `run` (send command `c`), `send` (command `c` to `room`), `link` (offer to copy an invite
/// link to `room`), `say` (why not) or `done`.
#[wasm_bindgen]
#[derive(Default)]
pub struct Slash {
    inviter: Inviter,
}

#[wasm_bindgen]
impl Slash {
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn run(&mut self, text: &str, here: &str) -> Result<String, JsError> {
        let told = Told::read(here)?;
        let out = match slash::run(text, &told.here()) {
            Outcome::Chat => json!({"t": "chat", "text": slash::literal(text)}),
            Outcome::Run(c) => json!({"t": "run", "c": c}),
            Outcome::Say(s) => json!({"t": "say", "text": s}),
            Outcome::InviteLink { text, room } => json!({"t": "link", "text": text, "room": room}),
            Outcome::Invite(p) => step(self.inviter.start(p)),
        };
        Ok(out.to_string())
    }

    /// Invite to… on someone's card: `who` to `room`.
    pub fn invite(&mut self, who: &str, room: &str, here: &str) -> Result<String, JsError> {
        let told = Told::read(here)?;
        let next = match inviting::plan(who, room, &told.near, told.room.as_deref()) {
            Ok(p) => self.inviter.start(p),
            Err(why) => Step::Failed(why),
        };
        Ok(step(next).to_string())
    }

    /// A room's answer about `who`: the next step, if it was to ours.
    #[allow(clippy::needless_pass_by_value)] // wasm-bindgen hands over an owned string
    pub fn answer(&mut self, room: &str, who: &str, error: Option<String>) -> Option<String> {
        (self.inviter.answer(room, who, error.as_deref())).map(|s| step(s).to_string())
    }
}

/// What to suggest for the command in the box: `[{text, label, help}]`, as `suggestions`.
#[wasm_bindgen(js_name = slashSuggestions)]
#[allow(clippy::needless_pass_by_value)] // wasm-bindgen hands over owned strings
pub fn slash_suggestions(text: &str, here: &str, channels: Vec<String>, voice: Vec<String>) -> Result<String, JsError> {
    let told = Told::read(here)?;
    let list: Vec<Value> = (slash::suggestions(text, &told.here(), &channels, &voice).into_iter())
        .map(|(text, label, help)| json!({"text": text, "label": label, "help": help}))
        .collect();
    Ok(json!(list).to_string())
}

/// The rooms to offer on `who`'s card: `[[room, title]]`.
#[wasm_bindgen(js_name = inviteRooms)]
#[allow(clippy::needless_pass_by_value)] // wasm-bindgen hands over an owned string
pub fn invite_rooms(who: Option<String>, here: &str) -> Result<String, JsError> {
    let told = Told::read(here)?;
    Ok(json!(inviting::rooms_for(who.as_deref(), &told.near)).to_string())
}
