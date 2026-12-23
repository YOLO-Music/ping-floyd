//! What the room's phase shows: the screen, the join request and the words for a failed one.
use super::{ErrorCode, JoinRequest, PeopleVm, Phase, Problem, Saved, is_room, room_url};

/// Where the user is: the join screen, or inside a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    Join,
    Room,
}

/// The room view shows only once the room accepted us: a launch join that is still retrying stays on the join screen
/// ("Could not connect. Trying again…"), where Cancel is.
pub(super) fn screen(phase: &Phase, entered: bool) -> Screen {
    match phase {
        Phase::Joined | Phase::Reconnecting { .. } | Phase::Connecting if entered => Screen::Room,
        _ => Screen::Join,
    }
}

/// A room the server deleted must be forgotten here too, or the next launch would make it again (#772).
pub(super) fn forgets_room(phase: &Phase) -> bool {
    matches!(
        phase,
        Phase::Removed(Problem {
            code: Some(ErrorCode::Deleted),
            ..
        })
    )
}

/// What the join screen says about a failure, in today's words (connect.ts).
pub(super) fn problem_text(address: &str, p: &Problem) -> String {
    let unreachable = p.message.starts_with("Could not reach the room server");
    if unreachable && !is_room(address) {
        format!("Could not reach {address}. Is the host's app open and Tailscale on?")
    } else {
        p.message.clone()
    }
}

/// The retry line while a launch join waits (1, 2, 4 … 60 s, as today).
pub(super) fn retry_text(attempt: u32) -> String {
    let wait = 2u64.pow(attempt.saturating_sub(1).min(6)).min(60);
    format!("Could not connect. Trying again in {wait} s…")
}

/// Whether the roster has this device in a voice channel.
pub(super) fn in_voice(p: &PeopleVm) -> bool {
    p.my_voice().is_some()
}

impl super::Shell {
    /// In voice, the microphone or interface that can't open is said at once, wherever the mixer is (today's "Could
    /// not use your microphone"); you stay in the call and listen. Once a problem: its retries clear it for a moment,
    /// so it's forgotten only when the device runs again, or you leave.
    pub(super) fn tell_mic_problem(&mut self, cx: &mut gpui::Context<Self>) {
        if !in_voice(&self.people) {
            self.voice_ui.mic_said = None;
            return;
        }
        let vm = self.mixer.vm.borrow();
        let device = vm.strips.iter().find_map(|s| s.device.as_ref());
        let problem = (vm.engine_problem.as_ref()).or_else(|| device?.problem.as_ref());
        match problem {
            Some(p) if self.voice_ui.mic_said.as_ref() != Some(p) => {
                self.notice = Some(format!("Could not use your microphone: {p}"));
                self.voice_ui.mic_said = Some(p.clone());
                cx.notify();
            }
            None if device.is_some_and(|d| d.text.starts_with("Running")) => self.voice_ui.mic_said = None,
            _ => {}
        }
    }
}

/// The join request for what was typed (or saved): a launch join retries, and a room we are admin of gets its key.
pub(super) fn join_request(
    server: &str,
    saved: &Saved,
    name: &str,
    address: &str,
    password: &str,
    retry: bool,
) -> JoinRequest {
    let url = room_url(server, address);
    JoinRequest {
        key: saved.key_for(&url.0),
        url,
        name: name.to_string(),
        password: password.to_string(),
        retry,
        ..JoinRequest::default()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn problem(m: &str, code: Option<ErrorCode>) -> Problem {
        Problem {
            message: m.into(),
            code,
        }
    }

    #[test]
    fn a_retrying_launch_join_stays_on_the_join_screen() {
        let r = Phase::Reconnecting { attempt: 1 };
        assert_eq!(screen(&r, false), Screen::Join, "never accepted: no room view yet");
        assert_eq!(screen(&r, true), Screen::Room, "a real reconnect keeps the room");
        assert_eq!(screen(&Phase::Joined, true), Screen::Room);
        assert_eq!(screen(&Phase::Connecting, false), Screen::Join);
        assert_eq!(screen(&Phase::Idle, true), Screen::Join);
        assert_eq!(retry_text(1), "Could not connect. Trying again in 1 s…");
        assert_eq!(retry_text(4), "Could not connect. Trying again in 8 s…");
        assert_eq!(retry_text(40), "Could not connect. Trying again in 60 s…");
    }

    #[test]
    fn only_a_deleted_room_is_forgotten() {
        assert!(forgets_room(&Phase::Removed(problem("gone", Some(ErrorCode::Deleted)))));
        assert!(!forgets_room(&Phase::Removed(problem("kicked", None))));
        assert!(!forgets_room(&Phase::Failed(problem("x", Some(ErrorCode::Deleted)))));
        assert!(!forgets_room(&Phase::Joined));
    }

    #[test]
    fn an_unreachable_host_gets_its_own_words() {
        let p = problem("Could not reach the room server. Check your internet connection.", None);
        assert_eq!(problem_text("jam", &p), p.message);
        assert_eq!(
            problem_text("100.1.2.3", &p),
            "Could not reach 100.1.2.3. Is the host's app open and Tailscale on?"
        );
        assert_eq!(
            problem_text("100.1.2.3", &problem("Wrong password.", None)),
            "Wrong password."
        );
    }

    #[test]
    fn a_launch_join_retries_and_carries_the_admin_key() {
        let dir = std::env::temp_dir().join(format!("pf-join-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut saved = Saved::load(&dir);
        saved.set_key("ws://s/room/jam", "KEY").unwrap();
        let launch = join_request("ws://s", &saved, "Ann", "Jam", "pw", true);
        assert!(launch.retry);
        assert_eq!(
            (launch.url.0.as_str(), launch.key.as_deref()),
            ("ws://s/room/jam", Some("KEY"))
        );
        assert!(!join_request("ws://s", &saved, "Ann", "other", "", false).retry);
        assert_eq!(join_request("ws://s", &saved, "Ann", "other", "", false).key, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
