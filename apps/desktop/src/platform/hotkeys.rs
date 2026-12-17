//! Global hotkeys (Mute, Deafen, the overlay's): keys that work while another app has the focus. None by default; the
//! shell hands this the ones the user set. A test copy (`--mute-audio`) never registers one with the OS, so two copies
//! on one computer can't fight over a key. Windows registers them with `RegisterHotKey` on a thread of its own with a
//! message loop; the Mac half is not written yet (it needs Carbon's `RegisterEventHotKey`), so there nothing registers.
use std::sync::atomic::Ordering;

use tokio::sync::mpsc::UnboundedSender;

/// What the hotkey thread tells the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotEvent {
    /// The action's key was pressed.
    Fired(String),
    /// These actions' keys are taken by another app (the OS refused them).
    Taken(Vec<String>),
}

/// An accelerator (`CommandOrControl+Shift+M`) as Windows' modifier flags and virtual-key code, or `None` for one it
/// can't register.
#[must_use]
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse(acc: &str) -> Option<(u32, u32)> {
    const ALT: u32 = 1;
    const CTRL: u32 = 2;
    const SHIFT: u32 = 4;
    const WIN: u32 = 8;
    let mut mods = 0;
    let mut parts: Vec<&str> = acc.split('+').collect();
    let key = parts.pop()?;
    for m in parts {
        mods |= match m {
            "CommandOrControl" | "Control" => CTRL,
            "Alt" => ALT,
            "Shift" => SHIFT,
            "Super" => WIN,
            _ => return None,
        };
    }
    let vk = match key {
        "Space" => 0x20,
        "Enter" => 0x0D,
        "Tab" => 0x09,
        "Backspace" => 0x08,
        "Delete" => 0x2E,
        "Insert" => 0x2D,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "Left" => 0x25,
        "Up" => 0x26,
        "Right" => 0x27,
        "Down" => 0x28,
        "-" => 0xBD,
        "=" => 0xBB,
        "[" => 0xDB,
        "]" => 0xDD,
        "\\" => 0xDC,
        ";" => 0xBA,
        "'" => 0xDE,
        "," => 0xBC,
        "." => 0xBE,
        "/" => 0xBF,
        "`" => 0xC0,
        k => {
            let mut c = k.chars();
            match (c.next(), c.next()) {
                (Some(ch), None) if ch.is_ascii_alphanumeric() => u32::from(ch.to_ascii_uppercase()),
                (Some('F'), Some(_)) => k[1..]
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=24).contains(n))
                    .map(|n| 0x6F + n)?,
                _ => return None,
            }
        }
    };
    Some((mods, vk))
}

/// The running hotkey thread.
pub struct Hotkeys {
    #[cfg(windows)]
    win: win::Handle,
}

impl Hotkeys {
    /// Starts the thread; `None` in a test copy and where this OS has no half yet.
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // consumed by the Windows half
    pub fn start(events: UnboundedSender<HotEvent>) -> Option<Self> {
        if super::TEST_COPY.load(Ordering::Relaxed) {
            return None;
        }
        #[cfg(windows)]
        return win::start(events).map(|win| Self { win });
        #[cfg(not(windows))]
        {
            let _ = events;
            None
        }
    }

    /// Makes `binds` (action, accelerator) the registered set; the ones the OS refuses come back as `Taken`.
    #[allow(clippy::needless_pass_by_value)] // consumed by the Windows half
    pub fn set(&self, binds: Vec<(String, String)>) {
        #[cfg(windows)]
        self.win.set(binds);
        #[cfg(not(windows))]
        let _ = binds;
    }
}

#[cfg(windows)]
mod win {
    #![allow(unsafe_code, clippy::cast_possible_wrap)] // Win32: each call has its SAFETY note; a hotkey id is small
    use std::sync::mpsc;

    use tokio::sync::mpsc::UnboundedSender;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
    };

    use super::{HotEvent, parse};

    const WM_SET: u32 = WM_APP + 10;
    const NOREPEAT: u32 = 0x4000;

    pub struct Handle {
        thread: u32,
        sets: mpsc::Sender<Vec<(String, String)>>,
    }

    impl Handle {
        #[allow(clippy::needless_pass_by_value)] // consumed by the Windows half
        pub fn set(&self, binds: Vec<(String, String)>) {
            if self.sets.send(binds).is_ok() {
                // SAFETY: posts to our own thread, whose queue exists (`start` waited for it).
                unsafe {
                    let _ = PostThreadMessageW(self.thread, WM_SET, WPARAM::default(), LPARAM::default());
                }
            }
        }
    }

    #[allow(clippy::needless_pass_by_value)] // consumed by the Windows half
    pub fn start(events: UnboundedSender<HotEvent>) -> Option<Handle> {
        let (sets, rx) = mpsc::channel();
        let (ready, up) = mpsc::channel();
        std::thread::Builder::new()
            .name("hotkeys".into())
            .spawn(move || run(&rx, &events, &ready))
            .ok()?;
        up.recv().ok().map(|thread| Handle { thread, sets })
    }

    fn run(
        sets: &mpsc::Receiver<Vec<(String, String)>>,
        events: &UnboundedSender<HotEvent>,
        ready: &mpsc::Sender<u32>,
    ) {
        let mut msg = MSG::default();
        // SAFETY: a no-op peek makes this thread's message queue exist before anyone posts to it.
        unsafe {
            let _ = PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE);
        }
        // SAFETY: reads this thread's id.
        let _ = ready.send(unsafe { GetCurrentThreadId() });
        let mut live: Vec<(i32, String)> = Vec::new();
        // SAFETY: the standard message loop on the thread that registers the keys.
        while unsafe { GetMessageW(&raw mut msg, None, 0, 0) }.0 > 0 {
            match msg.message {
                WM_HOTKEY => {
                    let id = msg.wParam.0 as i32;
                    if let Some((_, action)) = live.iter().find(|(i, _)| *i == id)
                        && events.send(HotEvent::Fired(action.clone())).is_err()
                    {
                        break;
                    }
                }
                WM_SET => {
                    let Some(binds) = std::iter::from_fn(|| sets.try_recv().ok()).last() else {
                        continue;
                    };
                    for (id, _) in live.drain(..) {
                        // SAFETY: releases a key this thread registered.
                        unsafe {
                            let _ = UnregisterHotKey(None, id);
                        }
                    }
                    let mut taken = Vec::new();
                    for (n, (action, acc)) in binds.into_iter().enumerate() {
                        let id = i32::try_from(n + 1).unwrap_or(1);
                        let ok = parse(&acc).is_some_and(|(mods, vk)| {
                            // SAFETY: registers on this thread; the OS says whether it took it.
                            unsafe { RegisterHotKey(None, id, HOT_KEY_MODIFIERS(mods | NOREPEAT), vk) }.is_ok()
                        });
                        if ok {
                            live.push((id, action));
                        } else {
                            taken.push(action);
                        }
                    }
                    if !taken.is_empty() && events.send(HotEvent::Taken(taken)).is_err() {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn an_accelerator_is_windows_flags_and_a_virtual_key() {
        assert_eq!(parse("CommandOrControl+Shift+M"), Some((2 | 4, u32::from(b'M'))));
        assert_eq!(parse("Alt+F13"), Some((1, 0x7C)));
        assert_eq!(parse("F24"), Some((0, 0x87)));
        assert_eq!(parse("Super+Space"), Some((8, 0x20)));
        assert_eq!(parse("Control+/"), Some((2, 0xBF)));
        assert_eq!(parse("Hyper+M"), None);
        assert_eq!(parse("F25"), None);
        assert_eq!(parse(""), None);
    }
}
