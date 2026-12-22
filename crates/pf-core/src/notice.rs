//! What kind of line a notice is. The room sends plain sentences, so this reads them; one it doesn't know is an error.

/// How a notice should look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Something happened: a reminder, what an admin did, what was saved.
    Info,
    /// Hold on: it will work shortly.
    Wait,
    /// It didn't work, or can't.
    Error,
}

#[must_use]
pub fn tone(text: &str) -> Tone {
    // whole sentences, and the parts of the room's announcements that sit between names
    const INFO_STARTS: [&str; 5] = [
        "Reminder: ",
        "Saved for later",
        "Reconnected to a new session",
        "Password changed.",
        "Everyone banned can join again",
    ];
    const INFO_PARTS: [&str; 14] = [
        " starts in ", // a scheduled jam's reminder
        " is now ",    // a rename, or an admin
        " is no longer an admin",
        " banned ",
        " removed ",
        " added #",
        " added 🔊 ",
        " deleted #",
        " deleted 🔊 ",
        " set the topic of #",
        " cleared the topic of #",
        " let ",
        " turned the room password back on",
        " baby talk.",
    ];
    if text.starts_with("Slow down") || text.starts_with("Reconnecting") {
        Tone::Wait
    } else if INFO_STARTS.iter().any(|p| text.starts_with(p)) || INFO_PARTS.iter().any(|p| text.contains(p)) {
        Tone::Info
    } else {
        Tone::Error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rooms_sentences_get_their_look() {
        for info in [
            "Bass practice starts in 9 min, in lounge.",
            "Reminder: Bea: bring the cable",
            "Saved for later. Find it under the bookmark.",
            "Ada is now Ada B.",
            "Bea is no longer an admin.",
            "Ada removed Bea.",
            "Ada added #riffs.",
            "Ada deleted 🔊 lounge.",
            "Ada cleared the topic of #general.",
            "Ada let anyone join without the password.",
            "🍼 Ada turned off baby talk.",
        ] {
            assert_eq!(tone(info), Tone::Info, "{info}");
        }
        assert_eq!(tone("Slow down: too many messages at once."), Tone::Wait);
        assert_eq!(tone("Reconnecting…"), Tone::Wait);
        for error in [
            "That channel is gone.",
            "There's no #riffs in this room.",
            "Not connected to the room.",
            "The song was deleted, so you left its jam voice.",
            "They aren't in the room anymore.",
        ] {
            assert_eq!(tone(error), Tone::Error, "{error}");
        }
    }
}
