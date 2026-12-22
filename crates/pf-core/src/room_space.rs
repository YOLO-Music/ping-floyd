//! How full the room's storage is (#644), from the room server's `drive` answer: the meters in Room settings and the
//! admins' "running out of space" banner.
use pf_proto::DriveAnswer;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomSpace {
    /// The room's own storage on the server; `None` from a room that doesn't say (a self-hosted or older one).
    pub server: Option<Usage>,
    /// The linked Google Drive's room budget.
    pub drive: Option<Usage>,
    /// This server can't link a Google Drive: offer no Link.
    pub unset: bool,
    /// Past 80% of the server's storage with a Drive that could still be linked: admins get the banner.
    pub low: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Usage {
    /// 0 to 1.
    pub full: f64,
    /// "640 MB of 1 GB on the server".
    pub text: String,
}

impl RoomSpace {
    #[must_use]
    pub fn of(a: &DriveAnswer) -> Self {
        let server = usage(a.used, a.max, "on the server");
        let linked = a.linked == Some(true);
        Self {
            unset: a.unset == Some(true),
            low: !linked && a.unset != Some(true) && server.as_ref().is_some_and(|u| u.full >= 0.8),
            server,
            drive: usage(a.drive_used, a.drive_max, "in Google Drive"),
        }
    }
}

fn usage(used: Option<f64>, max: Option<f64>, place: &str) -> Option<Usage> {
    let (used, max) = (used?, max.filter(|m| *m > 0.0)?);
    Some(Usage {
        full: (used / max).clamp(0.0, 1.0),
        text: format!("{} of {} {place}", size(used), size(max)),
    })
}

/// "640 MB", "3.2 GB".
fn size(bytes: f64) -> String {
    const GB: f64 = 1_073_741_824.0;
    if bytes < GB {
        return format!("{:.0} MB", bytes / 1_048_576.0);
    }
    let gb = format!("{:.1}", bytes / GB);
    format!("{} GB", gb.strip_suffix(".0").unwrap_or(&gb))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(v: serde_json::Value) -> RoomSpace {
        serde_json::from_value(v).map_or_else(|_| RoomSpace::default(), |a| RoomSpace::of(&a))
    }

    #[test]
    fn meters_say_the_use_and_the_banner_wants_80_percent_and_a_linkable_drive() {
        let gb = 1_073_741_824.0;
        let s = answer(serde_json::json!({"linked": false, "used": 640.0 * 1_048_576.0, "max": gb}));
        assert_eq!(
            s.server.map(|u| u.text).as_deref(),
            Some("640 MB of 1 GB on the server")
        );
        assert!(!s.low);
        assert!(answer(serde_json::json!({"linked": false, "used": 80, "max": 100})).low);
        assert!(!answer(serde_json::json!({"linked": false, "used": 90, "max": 100, "unset": true})).low);
        let s = answer(
            serde_json::json!({"linked": true, "used": 90, "max": 100, "driveUsed": 3.2 * gb, "driveMax": 10.0 * gb}),
        );
        assert_eq!(
            s.drive.map(|u| u.text).as_deref(),
            Some("3.2 GB of 10 GB in Google Drive")
        );
        assert!(!s.low);
        assert_eq!(
            answer(serde_json::json!({"linked": false})),
            RoomSpace::default(),
            "an older server"
        );
    }
}
