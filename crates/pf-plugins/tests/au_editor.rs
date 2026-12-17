//! Opens and closes Audio Unit editors on the main thread: `AUDelay`'s own view, and TONE3000's when installed.
//! Opens windows, so it's skipped unless asked for, like an ignored test: `cargo test -p pf-plugins --test au_editor
//! -- --ignored`. Nothing is clicked and no sound plays.
#![allow(clippy::expect_used)]

#[cfg(target_os = "macos")]
fn main() {
    use pf_plugins::mac::{AuId, AuPlugin};

    if !std::env::args().any(|a| a == "--ignored" || a == "--include-ignored") {
        eprintln!("au_editor: ignored (opens windows): pass --ignored to run it");
        return;
    }
    let code = |s: &[u8; 4]| u32::from_be_bytes(*s);
    let delay = AuId {
        kind: code(b"aufx"),
        sub: code(b"dely"),
        maker: code(b"appl"),
    };
    let tone3000 = AuId {
        kind: code(b"aumf"),
        sub: code(b"T3K0"),
        maker: code(b"TFTF"),
    };
    for id in [delay, tone3000] {
        let Ok(mut p) = AuPlugin::new(id) else {
            eprintln!("au_editor: {id} isn't installed, skipped");
            continue;
        };
        p.open_editor("pf-plugins test").expect("opens");
        p.open_editor("pf-plugins test").expect("comes to the front");
        p.close_editor();
        p.open_editor("pf-plugins test").expect("opens again");
        drop(p);
        eprintln!("au_editor: {id} opened and closed");
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
