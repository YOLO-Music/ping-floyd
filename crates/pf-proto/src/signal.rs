use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SessionDescription {
    #[serde(rename = "type")]
    pub kind: String,
    pub sdp: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct IceCandidate {
    pub candidate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdp_mid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdp_m_line_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username_fragment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    Camera,
    Guitar,
}

/// The next offer's stream with this id is a camera or the guitar track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct StreamLabel {
    pub stream: String,
    pub kind: StreamKind,
}

/// A peer-to-peer file download's handshake, inside a `signal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct FileSignal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub want: Option<String>,
    pub xfer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<SessionDescription>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pings: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    /// The asker can pull byte ranges (`range:<start>-<end>` over the channel) to play a file as it comes; a sender
    /// from before it ignores this and sends the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranged: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<FileError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase")]
pub enum FileError {
    Gone,
    Busy,
    Failed,
}

/// `signal.data`: what the servers relay without reading (protocol.md section 7). Each shape has its own key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(untagged)]
pub enum Signal {
    Description { description: SessionDescription },
    Reset { reset: bool },
    Label { label: StreamLabel },
    Watch { watch: bool },
    File { file: FileSignal },
    Candidate { candidate: IceCandidate },
}

/// A shared file's name without direction overrides or isolates (files.ts `unBidi`): `photo\u{202e}gpj.exe` shows as
/// `photogpj.exe`, not `photoexe.jpg`. The chat's 📎 line, the card, the check against what arrives and the saved
/// file all use it.
#[must_use]
pub fn un_bidi(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}
