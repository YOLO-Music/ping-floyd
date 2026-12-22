use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::Ms;

/// `GET /room/<name>/peek`: another room's newest message times for the rail dot. `reads` and `mentions` only with a
/// signed identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Peek {
    pub latest: BTreeMap<String, Ms>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads: Option<BTreeMap<String, Ms>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mentions: Option<BTreeMap<String, u32>>,
}

/// `POST /room/<name>/jam/<ticket>`: `{blob}` or `{error}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct UploadAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `GET /busy`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Busy {
    pub in_voice: u32,
}

/// The payload of a signed identity (`server/identity.ts`): `base64url(json) + '.' + base64url(Ed25519 signature)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct IdentityPayload {
    pub sub: String,
    pub aud: String,
    pub exp: Ms,
    pub kid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dl: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

/// `{error}` from any account action (status 4xx/5xx); `code` is `privateServer` on a private server's sign-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct AccountError {
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// `POST /account/signup`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SignupReq {
    pub user: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// The answer to `signup`, and to `recover` (same fields).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SignupAnswer {
    pub token: String,
    pub user: String,
    pub recovery: String,
    pub ksalt: String,
}

/// `POST /account/login`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct LoginReq {
    pub user: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct LoginAnswer {
    pub token: String,
    pub user: String,
    pub ksalt: String,
}

/// One synced setting: `v` is `null` for a removal, `t` is when it changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SettingEntry {
    #[ts(type = "string | null", optional = false)]
    pub v: Option<String>,
    pub t: Ms,
}

/// The only `enc` value there is: the app encrypts secrets on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum SettingsEnc {
    #[serde(rename = "v1")]
    V1,
}

/// `POST /account/settings`: no `set` just reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SettingsReq {
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<BTreeMap<String, SettingEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enc: Option<SettingsEnc>,
}

/// `skipped` (key names left out) is there only after a write that skipped some.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SettingsAnswer {
    pub settings: BTreeMap<String, SettingEntry>,
    pub ksalt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Vec<String>>,
    /// This server keeps effect racks (#1093); absent from one that doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub racks: Option<bool>,
    /// This server keeps direct message history (#625); absent from one that doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dms: Option<bool>,
}

/// `POST /account/identity`: `aud` is a room's `ws:` or `wss:` origin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct IdentityReq {
    pub token: String,
    pub aud: String,
}

/// `relink` is `true` or absent: Discord linked on a private server but no name kept yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct IdentityAnswer {
    pub identity: String,
    pub exp: Ms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relink: Option<bool>,
}
