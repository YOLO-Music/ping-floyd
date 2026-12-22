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
    const INFO_STARTS: [&str; 10] = [
        "Reminder: ",
        "Saved for later",
        "Reconnected to a new session",
        "Password changed.",
        "Everyone banned can join again",
        "Access given.",
        "Their access is removed.",
        "Invite link copied.",
        "Invite link to ",
        "Inviting ",
    ];
    // how the room's own announcements end
    const INFO_ENDS: [&str; 8] = [
        " is now an admin.",
        " is no longer an admin.",
        " baby talk.",
        " let anyone join without the password.",
        " give access to the room.",
        " turned the room password back on: new joins need it.",
        " removed the room password: only people with access can join now.",
        " removed everyone's access: new joins need the password or a new invite.",
    ];
    // "Ada removed Bea.": told apart from a sentence about something failing, which names what you or it did not do
    const INFO_VERBS: [&str; 11] = [
        " is now ",
        " banned ",
        " removed ",
        " added #",
        " added 🔊 ",
        " deleted #",
        " deleted 🔊 ",
        " set the topic of #",
        " cleared the topic of #",
        " renamed ",
        " disconnected ",
    ];
    const NOT_NEWS: [&str; 8] = ["n't", "You ", " you", " was ", " are ", " be ", "(", ":"];
    let announced = text.ends_with('.')
        && INFO_VERBS.iter().any(|p| text.contains(p))
        && !NOT_NEWS.iter().any(|p| text.contains(p));
    if text.starts_with("Slow down") || text.starts_with("Reconnecting") {
        Tone::Wait
    } else if INFO_STARTS.iter().any(|p| text.starts_with(p))
        || INFO_ENDS.iter().any(|p| text.ends_with(p))
        // a scheduled jam's reminder
        || text.contains(" starts in ") && text.contains(" min")
        || text.contains(" is invited to ")
        || announced
    {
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
            "Ada banned Bea.",
            "Ada let only admins give access to the room.",
            "Access given.",
            "Invite link copied. It works once, for a week.",
            "Invite link to The den copied (address: den).",
            "Inviting Bea to den…",
            "Bea is invited to den.",
            "Ada added #riffs.",
            "Ada deleted 🔊 lounge.",
            "Ada cleared the topic of #general.",
            "Ada renamed the room to Night Room.",
            "Ada renamed #riffs to #licks.",
            "Ada renamed 🔊 lounge to den.",
            "Ada disconnected Bea from voice.",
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
            "macOS didn't let Ping Floyd Next record your computer's sound, so your screen is shared without it. \
             Allow it in System Settings, then share again.",
            "macOS doesn't let Ping Floyd Next record your screen or its sound. Allow it in System Settings.",
            "Google Drive was unlinked (its access was removed or ran out). A room admin must link it again.",
            "Built-in names can't be removed in the app.",
            "You are banned from this room.",
            "Ada removed you from the room.",
            "Only room admins can give access here.",
            "Only room admins can invite here.",
            "You've made a lot of invite links today: try again tomorrow.",
            "They have no access to remove.",
        ] {
            assert_eq!(tone(error), Tone::Error, "{error}");
        }
    }
}
