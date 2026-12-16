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
