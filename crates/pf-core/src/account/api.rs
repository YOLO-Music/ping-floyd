//! `POST /account/<action>` as today's `accountCall` (protocol.md section 8): JSON as `text/plain`, `enc: 'v1'` (this
//! app reads encrypted values) and the session token in the body, never a URL. The answers pf-proto doesn't type are
//! read here.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{Http, MaybeSend, Storage};

const OFFLINE: &str = "Couldn't reach the account server. Check your internet connection.";

/// Why an account call failed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fail {
    /// No answer (or not JSON): a password change can't know whether it went through.
    Offline,
    /// The session ended (401), or the account's salt changed (a reset or a change elsewhere): this device's key is stale.
    /// The device is signed out.
    SignedOut(String),
    /// The server's refusal and its words; `code` `privateServer` with Discord's `name` on a private server.
    Refused {
        error: String,
        code: Option<String>,
        name: Option<String>,
    },
}

impl Fail {
    pub(crate) fn message(&self) -> String {
        match self {
            Fail::Offline => OFFLINE.into(),
            Fail::SignedOut(m) | Fail::Refused { error: m, .. } => m.clone(),
        }
    }
}

/// The account server's address and this device's token.
#[derive(Clone)]
pub(crate) struct Api<H, St> {
    pub http: H,
    pub st: St,
    /// `http(s)://host/account`.
    pub base: String,
}

impl<H: Http, St: Storage> Api<H, St> {
    /// One call. A 401 or another `ksalt` signs the device out (the caller forgets its state).
    pub(crate) fn call<T: DeserializeOwned>(
        &self,
        what: &str,
        body: Value,
    ) -> impl Future<Output = Result<T, Fail>> + MaybeSend + use<T, H, St> {
        let mut body = match body {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        body.insert("enc".into(), "v1".into());
        let token = self.st.get("account");
        if let Some(t) = &token {
            body.insert("token".into(), t.clone().into());
        }
        let had = self.st.get("accountKsalt");
        let changing = what == "password";
        let fetch = self
            .http
            .fetch(format!("{}/{what}", self.base), Some(Value::Object(body).to_string()));
        async move {
            let res = fetch.await.map_err(|_| Fail::Offline)?;
            let mut out: Value = serde_json::from_str(&res.body).map_err(|_| Fail::Offline)?;
            // an account from before ksalt that never signed in with a password has none: keyless, as today
            if out.get("ksalt").is_some_and(Value::is_null) {
                out["ksalt"] = "".into();
            }
            if res.status == 401 && token.is_some() {
                return Err(Fail::SignedOut(
                    text(&out, "error").unwrap_or_else(|| "Signed out. Sign in again.".into()),
                ));
            }
            // the server failed on the way: the change may have gone through, as with no answer at all
            if changing && res.status >= 500 {
                return Err(Fail::Offline);
            }
            if !(200..300).contains(&res.status) {
                return Err(Fail::Refused {
                    error: text(&out, "error").unwrap_or_else(|| "Something went wrong. Try again.".into()),
                    code: text(&out, "code"),
                    name: text(&out, "name"),
                });
            }
            if let (Some(k), Some(had)) = (text(&out, "ksalt"), had)
                && !k.is_empty()
                && k != had
            {
                return Err(Fail::SignedOut("Signed out. Sign in again.".into()));
            }
            serde_json::from_value(out).map_err(|_| Fail::Refused {
                error: "Something went wrong. Try again.".into(),
                code: None,
                name: None,
            })
        }
    }

    /// `GET /account/discord`: whether the server has Sign in with Discord, and whether it is private.
    pub(crate) fn discord_on(&self) -> impl Future<Output = Option<DiscordOn>> + MaybeSend + use<H, St> {
        let fetch = self.http.fetch(format!("{}/discord", self.base), None);
        async move { serde_json::from_str(&fetch.await.ok()?.body).ok() }
    }
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// `GET /account/discord`
#[derive(Deserialize, Default)]
pub(crate) struct DiscordOn {
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub private: bool,
}

/// `invites`: what waits for this account (#548).
#[derive(Deserialize)]
pub(crate) struct Waiting {
    pub invites: Vec<super::WaitingInvite>,
}

/// `refresh`
#[derive(Deserialize)]
pub(crate) struct Refresh {
    pub user: String,
    #[serde(default)]
    pub discord: bool,
}

/// A signed-in answer: `login`, `signup`, `recover` and a Discord sign-in (`pass`, `made`).
#[derive(Deserialize)]
pub(crate) struct SignedIn {
    pub token: String,
    pub user: String,
    #[serde(default)]
    pub ksalt: String,
    #[serde(default)]
    pub recovery: Option<String>,
    #[serde(default)]
    pub pass: Option<bool>,
    #[serde(default)]
    pub made: bool,
}

/// One row of `devices`.
#[derive(Deserialize)]
pub(crate) struct Device {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub last: u64,
    #[serde(default)]
    pub current: bool,
}

/// A private server's list.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Access {
    pub built_in: Vec<String>,
    pub added: Vec<Added>,
}

#[derive(Deserialize)]
pub(crate) struct Added {
    pub name: String,
    #[serde(default)]
    pub by: Option<String>,
}

/// `devices`
#[derive(Deserialize)]
pub(crate) struct DeviceList {
    pub devices: Vec<Device>,
    pub pass: bool,
    pub discord: bool,
    #[serde(default)]
    pub access: Option<Access>,
}

/// `dms`: rows this device doesn't have as they are (`None`: gone), the ones written with their new rev, and the ones the
/// account has no room for.
#[derive(Deserialize)]
pub(crate) struct Dms {
    #[serde(default)]
    pub rows: BTreeMap<String, Option<DmRow>>,
    #[serde(default)]
    pub revs: BTreeMap<String, u64>,
    #[serde(default)]
    pub full: Vec<String>,
    /// There are more rows: ask again.
    #[serde(default)]
    pub more: bool,
}

#[derive(Deserialize)]
pub(crate) struct DmRow {
    pub v: String,
    pub rev: u64,
}

/// `password`
#[derive(Deserialize)]
pub(crate) struct Password {
    pub ksalt: String,
    #[serde(default)]
    pub recovery: Option<String>,
}

/// `recovery`
#[derive(Deserialize)]
pub(crate) struct Recovery {
    pub recovery: String,
}

/// `discord/start`
#[derive(Deserialize)]
pub(crate) struct Start {
    pub url: String,
    pub flow: String,
}

/// `discord/finish`: waiting (also for a wrong code), a link, or a sign-in.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Finish {
    Waiting {
        #[serde(rename = "waiting")]
        _waiting: bool,
    },
    Linked {
        #[serde(rename = "linked")]
        _linked: bool,
        #[serde(default)]
        name: Option<String>,
    },
    SignedIn(SignedIn),
}
