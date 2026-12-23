//! The Opus SDP munge, today's `mungeOpus` (renderer/sdp.ts).

/// The ICE user name an SDP starts with (its bundle's): new after an ICE restart, and only then.
#[must_use]
pub fn ice_ufrag(sdp: &str) -> Option<&str> {
    sdp.lines().find_map(|l| l.strip_prefix("a=ice-ufrag:"))
}

/// The mids of the slots in which an SDP's writer sends.
#[cfg(any(windows, target_os = "macos"))] // as `call`, its only user
pub(crate) fn sending(sdp: &str) -> Vec<&str> {
    let sections = sdp.split("\nm=").skip(1);
    let sends = sections.filter(|s| !s.lines().any(|l| matches!(l.trim_end(), "a=recvonly" | "a=inactive")));
    sends
        .filter_map(|s| s.lines().find_map(|l| l.trim_end().strip_prefix("a=mid:")))
        .collect()
}

/// A finished exchange (our `answer` to their `offer`) told the other way round: ours as the offer, theirs as the answer
/// to it. Same slots, same logins; only who asked changes.
#[must_use]
pub fn turned(answer: &str, offer: &str) -> (String, String) {
    let (we_connect, ours) = if answer.contains("a=setup:active") {
        ("a=setup:active", "a=setup:passive")
    } else {
        ("a=setup:passive", "a=setup:active")
    };
    let way = |section: &str| {
        let has = |w: &str| section.lines().any(|l| l.trim_end() == w);
        let (send, recv) = (has("a=sendonly"), has("a=recvonly"));
        let none = has("a=inactive");
        (!none && !recv, !none && !send) // sends, receives
    };
    // an answer says no more than the offer allows: their way, less what we turned down
    let mut asked = answer.split("\nm=");
    let mut theirs = Vec::new();
    for section in offer.replace("a=setup:actpass", ours).split("\nm=") {
        let (we_send, we_receive) = asked.next().map_or((true, true), way);
        let (sends, receives) = way(section);
        let now = match (sends && we_receive, receives && we_send) {
            (true, true) => "a=sendrecv",
            (true, false) => "a=sendonly",
            (false, true) => "a=recvonly",
            (false, false) => "a=inactive",
        };
        let ways = ["a=sendrecv", "a=sendonly", "a=recvonly", "a=inactive"];
        let lines = section.split_inclusive('\n').map(|l| {
            let bare = l.trim_end();
            if ways.contains(&bare) {
                l.replacen(bare, now, 1)
            } else {
                l.to_owned()
            }
        });
        theirs.push(lines.collect::<String>());
    }
    (answer.replace(we_connect, "a=setup:actpass"), theirs.join("\nm="))
}

/// Edits an SDP so Opus runs stereo at a constant rate (up to 510 kbps) in 10 ms packets.
///
/// Goes on both descriptions: the remote one tells our encoder what to send, our own tells a Chromium
/// listener to decode stereo. Every Opus `a=fmtp` line gets the same params: the voice and instrument
/// tracks are bundled, and a mismatch fails negotiation ("BUNDLE codec collision").
#[must_use]
pub fn munge_opus(sdp: &str) -> String {
    let pt = sdp.lines().find_map(|l| {
        let (pt, codec) = l.strip_prefix("a=rtpmap:")?.split_once(' ')?;
        codec.eq_ignore_ascii_case("opus/48000/2").then_some(pt)
    });
    let Some(pt) = pt else { return sdp.to_owned() };
    let head = format!("a=fmtp:{pt} ");
    let mut out = String::with_capacity(sdp.len() + 256);
    for line in sdp.split_inclusive("\r\n") {
        if line.starts_with("a=ptime:") {
            continue;
        }
        let Some(params) = line.strip_prefix(&head) else {
            out.push_str(line);
            continue;
        };
        let mut set: Vec<(&str, &str)> = params
            .trim_end_matches("\r\n")
            .split(';')
            .filter(|p| !p.is_empty())
            .map(|p| p.split_once('=').unwrap_or((p, "")))
            .collect();
        // cbr=1: a fixed rate (owner: "I don't want bitrate to auto adjust")
        for (k, v) in [
            ("useinbandfec", "1"),
            ("stereo", "1"),
            ("sprop-stereo", "1"),
            ("maxaveragebitrate", "510000"),
            ("cbr", "1"),
        ] {
            match set.iter_mut().find(|(key, _)| *key == k) {
                Some(kv) => kv.1 = v,
                None => set.push((k, v)),
            }
        }
        out.push_str(&head);
        let joined: Vec<String> = set.iter().map(|(k, v)| format!("{k}={v}")).collect();
        out.push_str(&joined.join(";"));
        // 10 ms frames instead of the default 20 ms: 10 ms less delay, more packets
        out.push_str("\r\na=ptime:10\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::munge_opus;

    /// Today's host.test.js "mungeOpus adds stereo, cbr + 10 ms params to every opus fmtp line, idempotently".
    #[test]
    fn every_opus_fmtp_line_once_and_idempotent() {
        let sdp = [
            "m=audio 9 UDP/TLS/RTP/SAVPF 111 63",
            "a=rtpmap:111 opus/48000/2",
            "a=fmtp:111 minptime=10;useinbandfec=1",
            "a=rtpmap:63 red/48000/2",
            "a=fmtp:63 111/111",
            "m=audio 9 UDP/TLS/RTP/SAVPF 111",
            "a=rtpmap:111 opus/48000/2",
            "a=fmtp:111 minptime=10;useinbandfec=1;cbr=0",
            "a=ptime:20",
            "",
        ]
        .join("\r\n");
        let once = munge_opus(&sdp);
        // cbr=1 also over a remote's own cbr=0
        assert!(once.contains(
            "a=fmtp:111 minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=510000;cbr=1\r\na=ptime:10\r\n"
        ));
        assert!(once.contains(
            "a=fmtp:111 minptime=10;useinbandfec=1;cbr=1;stereo=1;sprop-stereo=1;maxaveragebitrate=510000\r\na=ptime:10\r\n"
        ));
        // both audio sections get the same params, or bundled negotiation fails
        let mut lines: Vec<Vec<&str>> = once
            .split("\r\n")
            .filter_map(|l| l.strip_prefix("a=fmtp:111 "))
            .map(|l| {
                let mut p: Vec<&str> = l.split(';').collect();
                p.sort_unstable();
                p
            })
            .collect();
        assert_eq!(lines.len(), 2);
        lines.dedup();
        assert_eq!(lines.len(), 1);
        assert_eq!(once.matches("a=ptime").count(), 2);
        assert!(once.contains("a=fmtp:63 111/111\r\n"));
        assert_eq!(munge_opus(&once), once);
        assert_eq!(munge_opus("v=0\r\n"), "v=0\r\n");
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn sending_lists_the_slots_that_send() {
        let slot = |mid: &str, way: &str| format!("m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:{mid}\r\na={way}\r\n");
        let slots = [
            ("0", "sendrecv"),
            ("1", "recvonly"),
            ("2", "sendonly"),
            ("3", "inactive"),
        ];
        let sdp: String = slots.iter().map(|(m, w)| slot(m, w)).collect();
        assert_eq!(super::sending(&format!("v=0\r\n{sdp}")), ["0", "2"]);
        assert_eq!(super::sending("v=0\r\n"), [""; 0]);
    }

    #[test]
    fn a_turned_exchange_keeps_each_slots_way() {
        let slot = |mid: &str, setup: &str, way: &str| {
            format!("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=setup:{setup}\r\na=mid:{mid}\r\na={way}\r\n")
        };
        let sdp = |setup: &str, ways: [&str; 4]| {
            let slots = ways.iter().enumerate().map(|(i, w)| slot(&i.to_string(), setup, w));
            format!("v=0\r\n{}", slots.collect::<String>())
        };
        let offer = sdp("actpass", ["sendrecv", "sendrecv", "sendrecv", "sendonly"]);
        let answer = sdp("active", ["sendrecv", "recvonly", "inactive", "recvonly"]);
        let (ours, theirs) = super::turned(&answer, &offer);
        assert_eq!(ours, sdp("actpass", ["sendrecv", "recvonly", "inactive", "recvonly"]));
        assert_eq!(theirs, sdp("passive", ["sendrecv", "sendonly", "inactive", "sendonly"]));
        let (_, theirs) = super::turned(&sdp("passive", ["sendrecv"; 4]), &offer);
        assert_eq!(theirs, sdp("active", ["sendrecv", "sendrecv", "sendrecv", "sendonly"]));
    }
}
