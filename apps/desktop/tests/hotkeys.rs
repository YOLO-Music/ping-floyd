//! Windows: a global hotkey really reaches the app through `RegisterHotKey`, and a key another app has comes back as
//! taken. Presses a real key (F24, which no keyboard has), so it needs an interactive desktop: `#[ignore]`.
//! `cargo test -p pf-desktop --test hotkeys -- --ignored`
#![cfg(windows)]
#![allow(unsafe_code, clippy::unwrap_used, missing_docs)]
use std::time::Duration;

use pf_desktop::platform::hotkeys::{HotEvent, Hotkeys};
use tokio::sync::mpsc::unbounded_channel;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
};

fn tap_f24() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0x87),
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let both = [key(KEYBD_EVENT_FLAGS::default()), key(KEYEVENTF_KEYUP)];
    // SAFETY: two well-formed INPUT records.
    unsafe { SendInput(&both, i32::try_from(std::mem::size_of::<INPUT>()).unwrap()) };
}

#[test]
#[ignore = "presses a real key on an interactive desktop"]
fn a_registered_key_fires_and_a_key_someone_has_is_taken() {
    let (tx, mut rx) = unbounded_channel();
    let hk = Hotkeys::start(tx).expect("hotkeys start outside a test copy");
    hk.set(vec![("mute".into(), "F24".into())]);
    std::thread::sleep(Duration::from_millis(300));
    tap_f24();
    let got = (0..40).find_map(|_| {
        std::thread::sleep(Duration::from_millis(50));
        rx.try_recv().ok()
    });
    assert_eq!(got, Some(HotEvent::Fired("mute".into())));
    // a second registration of the same key (another app, as far as the OS can tell) is refused
    let (tx2, mut rx2) = unbounded_channel();
    let other = Hotkeys::start(tx2).unwrap();
    other.set(vec![("deafen".into(), "F24".into())]);
    let taken = (0..40).find_map(|_| {
        std::thread::sleep(Duration::from_millis(50));
        rx2.try_recv().ok()
    });
    assert_eq!(taken, Some(HotEvent::Taken(vec!["deafen".into()])));
    // clearing the set lets the key go
    hk.set(vec![]);
    std::thread::sleep(Duration::from_millis(300));
    other.set(vec![("deafen".into(), "F24".into())]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(rx2.try_recv().is_err(), "freed key is taken without a complaint");
}
