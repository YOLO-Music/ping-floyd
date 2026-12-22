//! The synced secrets (room passwords, admin keys, the jam key), encrypted on the device exactly as today's
//! `renderer/sync.ts`: a key from the password (PBKDF2-SHA256, 600,000 iterations, on the account's `ksalt`), AES-GCM
//! with a random 12-byte IV and the setting's name as additional data, stored as `{"enc":"v1","iv","ct"}`. The key never
//! leaves the device.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde::{Deserialize, Serialize};

const ITERATIONS: u32 = 600_000;
/// The envelope's ciphertext cap: the server's largest, the racks' (`RACKS_MAX` in `server/accounts.ts`).
const SEALED_MAX: usize = 132_000;

/// base64url without padding; reading takes it with or without (as `atob` does).
pub(crate) const B64: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Whether a synced key holds a secret, sent only sealed (`isSecret`).
pub(crate) fn is_secret(k: &str) -> bool {
    matches!(k, "rooms" | "roomsGone" | "ownerKey" | "racks") || k.starts_with("adminKey:")
}

/// The sync key for a password or passphrase on the account's salt (`syncKey`), as base64url. ~0.3 s: once per sign-in.
// shortcut: 600,000 rounds run on the calling task (~0.3 s native, more in wasm), when a shell wires accounts derive it off
// the UI thread (WebCrypto on the web, spawn_blocking on native)
pub(crate) fn sync_key(password: &str, ksalt: &str) -> String {
    let mut out = [0u8; 32];
    // its own context: never the sign-in's hash
    let salt = format!("ping-floyd sync key v1:{ksalt}");
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), salt.as_bytes(), ITERATIONS, &mut out);
    B64.encode(out)
}

/// A conversation's id on the account: a keyed hash (HMAC-SHA256), so the server can't tell who it's with.
pub(crate) fn dm_id(key: &str, conversation: &str) -> String {
    let mut out = [0u8; 32];
    let of = format!("ping-floyd dm v1:{conversation}");
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(key.as_bytes(), of.as_bytes(), 1, &mut out); // one round is one HMAC
    B64.encode(out)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    enc: String,
    iv: String,
    ct: String,
}

/// An envelope as its canonical JSON, if it is one (`sealedOf`): `v1`, exactly those three fields, a 16-character IV and
/// a ciphertext of 22 to [`SEALED_MAX`] base64url characters.
pub(crate) fn sealed_of(v: &str) -> Option<String> {
    let b64 = |s: &str| s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-');
    let e: Envelope = serde_json::from_str(v).ok()?;
    let ok = e.enc == "v1" && e.iv.len() == 16 && b64(&e.iv) && (22..=SEALED_MAX).contains(&e.ct.len()) && b64(&e.ct);
    ok.then(|| serde_json::to_string(&e).ok()).flatten()
}

/// Whether a secret's value is an envelope, good or not: no plain secret starts with `{`, and the racks were never
/// sent plain. One this device can't open is left alone, never stored as the value or sealed again.
pub(crate) fn is_envelope(k: &str, v: &str) -> bool {
    k == "racks" || v.trim_start().starts_with('{')
}

fn cipher(key: &str) -> Option<Aes256Gcm> {
    Aes256Gcm::new_from_slice(&B64.decode(key).ok()?).ok()
}

/// `plain` sealed under `key` for the setting `name` (`sealValue`). `None` only if the key is junk or no randomness.
pub(crate) fn seal(key: &str, name: &str, plain: &str) -> Option<String> {
    let mut iv = [0u8; 12];
    getrandom::fill(&mut iv).ok()?;
    let ct = cipher(key)?
        .encrypt(
            &Nonce::from(iv),
            Payload {
                msg: plain.as_bytes(),
                aad: name.as_bytes(),
            },
        )
        .ok()?;
    serde_json::to_string(&Envelope {
        enc: "v1".into(),
        iv: B64.encode(iv),
        ct: B64.encode(ct),
    })
    .ok()
}

/// The plaintext, or `None`: not sealed, another key (another password, a reset), another setting's value, or tampered
/// with (`openValue`).
pub(crate) fn open(key: &str, name: &str, v: &str) -> Option<String> {
    let e: Envelope = serde_json::from_str(&sealed_of(v)?).ok()?;
    let iv: [u8; 12] = B64.decode(&e.iv).ok()?.try_into().ok()?;
    let plain = cipher(key)?
        .decrypt(
            &Nonce::from(iv),
            Payload {
                msg: &B64.decode(&e.ct).ok()?,
                aad: name.as_bytes(),
            },
        )
        .ok()?;
    String::from_utf8(plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // made by today's renderer/sync.ts in Node's WebCrypto (syncKey, then sealValue)
    const KEY: &str = "le7Cv_nqEb6FgioTxVwWwUVpAQ7zm7ZoMeh7QjI9doQ";
    const NAME: &str = "adminKey:wss://ping.shittydev.com/room/jam";
    const SEALED: &str =
        r#"{"enc":"v1","iv":"AE7j8ere4A22mmK5","ct":"KQIsycMHncAR9xfTj_33GsOeDiEMa90neqYaeNeS88qXzaXp"}"#;

    #[test]
    fn the_key_and_a_sealed_value_match_todays_webcrypto() {
        assert_eq!(sync_key("correct horse battery staple", "c2FsdHNhbHRzYWx0c2E"), KEY);
        assert_eq!(open(KEY, NAME, SEALED).as_deref(), Some("k3y-ünïcødé 🎸"));
    }

    #[test]
    fn another_key_another_name_or_a_changed_byte_never_opens() {
        let other = sync_key("another password!", "c2FsdHNhbHRzYWx0c2E");
        assert_eq!(open(&other, NAME, SEALED), None);
        assert_eq!(open(KEY, "rooms", SEALED), None, "a value moved to another key");
        let tampered = SEALED.replace("KQIs", "KQIt");
        assert_eq!(open(KEY, NAME, &tampered), None);
        assert_eq!(open(KEY, NAME, "plain text"), None);
    }

    #[test]
    fn a_seal_opens_again_with_a_new_iv_each_time() {
        let a = seal(KEY, "rooms", "[]").unwrap_or_default();
        let b = seal(KEY, "rooms", "[]").unwrap_or_default();
        assert_ne!(a, b);
        assert_eq!(sealed_of(&a).as_deref(), Some(a.as_str()));
        assert_eq!(open(KEY, "rooms", &a).as_deref(), Some("[]"));
    }

    #[test]
    fn only_a_v1_envelope_counts_as_sealed() {
        assert!(sealed_of(SEALED).is_some());
        for junk in [
            r#"{"enc":"v2","iv":"AE7j8ere4A22mmK5","ct":"KQIsycMHncAR9xfTj_33GsOeDiEMa90neqYaeNeS88qXzaXp"}"#,
            r#"{"enc":"v1","iv":"short","ct":"KQIsycMHncAR9xfTj_33GsOeDiEMa90neqYaeNeS88qXzaXp"}"#,
            r#"{"enc":"v1","iv":"AE7j8ere4A22mmK5","ct":"KQIs"}"#,
            r#"{"enc":"v1","iv":"AE7j8ere4A22mmK5","ct":"KQIsycMHncAR9xfTj_33GsOeDiEMa90n","x":1}"#,
            r#"[{"address":"jam","password":"pw"}]"#,
        ] {
            assert_eq!(sealed_of(junk), None, "{junk}");
        }
        assert!(is_secret("rooms") && is_secret("adminKey:x") && !is_secret("name"));
    }
}
