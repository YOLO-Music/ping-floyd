//! Global hotkeys (Mute, Deafen, the overlay's): keys that work while another app has the focus. None by default; the
//! shell hands this the ones the user set. A test copy (`--mute-audio`) never registers one with the OS, so two copies
//! on one computer can't fight over a key. Windows registers them with `RegisterHotKey` on a thread of its own with a
//! message loop; the Mac with Carbon's `RegisterEventHotKey` (no permission prompt) on the main thread, where its
//! presses arrive. The Mac's bookkeeping (`Registry`) is plain code over a small `Os` trait, so a fake tests it.
#[cfg(target_os = "macos")]
use std::cell::RefCell;
use std::sync::atomic::Ordering;
#[cfg(any(target_os = "macos", test))]
use std::sync::{Arc, Mutex};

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
    #[cfg(target_os = "macos")]
    mac: RefCell<Registry<mac::Carbon>>,
    #[cfg(target_os = "macos")]
    events: UnboundedSender<HotEvent>,
}

impl Hotkeys {
    /// Starts the thread; `None` in a test copy and where this OS has no half yet.
    #[must_use]
    #[cfg_attr(not(windows), allow(clippy::needless_pass_by_value))] // only Windows consumes them
    pub fn start(events: UnboundedSender<HotEvent>) -> Option<Self> {
        if super::TEST_COPY.load(Ordering::Relaxed) {
            return None;
        }
        #[cfg(windows)]
        return win::start(events).map(|win| Self { win });
        #[cfg(target_os = "macos")]
        {
            let live = Arc::default();
            let os = mac::Carbon::new(&live, events.clone())?;
            Some(Self {
                mac: RefCell::new(Registry { os, live }),
                events,
            })
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = events;
            None
        }
    }

    /// Makes `binds` (action, accelerator) the registered set; the ones the OS refuses come back as `Taken`.
    #[cfg_attr(not(windows), allow(clippy::needless_pass_by_value))]
    pub fn set(&self, binds: Vec<(String, String)>) {
        #[cfg(windows)]
        self.win.set(binds);
        #[cfg(target_os = "macos")]
        {
            let taken = self.mac.borrow_mut().set(&binds);
            if !taken.is_empty() {
                let _ = self.events.send(HotEvent::Taken(taken));
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = binds;
    }
}

#[cfg(any(target_os = "macos", test))]
const CMD: u32 = 1 << 8;
#[cfg(any(target_os = "macos", test))]
const SHIFT: u32 = 1 << 9;
#[cfg(any(target_os = "macos", test))]
const OPTION: u32 = 1 << 11;
#[cfg(any(target_os = "macos", test))]
const CONTROL: u32 = 1 << 12;
#[cfg(any(target_os = "macos", test))]
const LETTERS: [u32; 26] = [
    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6,
];
#[cfg(any(target_os = "macos", test))]
const DIGITS: [u32; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
#[cfg(any(target_os = "macos", test))]
const FKEYS: [u32; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];

/// An accelerator as Carbon's modifier bits and macOS virtual key code. On a Mac `CommandOrControl` is ⌘, `Control`
/// is ⌃, `Alt` is ⌥; `Super` and keys a Mac lacks (Insert, F21–F24) give `None`. Key codes are positions on an ANSI
/// keyboard, the same as `RegisterEventHotKey` wants.
#[must_use]
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn parse_mac(acc: &str) -> Option<(u32, u32)> {
    let mut mods = 0;
    let mut parts: Vec<&str> = acc.split('+').collect();
    let key = parts.pop()?;
    for m in parts {
        mods |= match m {
            "CommandOrControl" => CMD,
            "Control" => CONTROL,
            "Alt" => OPTION,
            "Shift" => SHIFT,
            _ => return None,
        };
    }
    let code = match key {
        "Space" => 49,
        "Enter" => 36,
        "Tab" => 48,
        "Backspace" => 51,
        "Delete" => 117,
        "Home" => 115,
        "End" => 119,
        "PageUp" => 116,
        "PageDown" => 121,
        "Left" => 123,
        "Right" => 124,
        "Down" => 125,
        "Up" => 126,
        "-" => 27,
        "=" => 24,
        "[" => 33,
        "]" => 30,
        "\\" => 42,
        ";" => 41,
        "'" => 39,
        "," => 43,
        "." => 47,
        "/" => 44,
        "`" => 50,
        k => {
            let mut c = k.chars();
            match (c.next(), c.next()) {
                (Some(ch), None) if ch.is_ascii_alphabetic() => {
                    LETTERS[usize::from(ch.to_ascii_uppercase() as u8 - b'A')]
                }
                (Some(ch), None) if ch.is_ascii_digit() => DIGITS[usize::from(ch as u8 - b'0')],
                (Some('F'), Some(_)) => {
                    let n = k[1..].parse::<usize>().ok().filter(|n| (1..=20).contains(n))?;
                    FKEYS[n - 1]
                }
                _ => return None,
            }
        }
    };
    Some((mods, code))
}

/// What the Mac registry needs of the OS: one key at a time, and letting them all go.
#[cfg(any(target_os = "macos", test))]
trait Os {
    /// Registers `(mods, code)` under `id`; `false` when another app holds it.
    fn register(&mut self, id: u32, mods: u32, code: u32) -> bool;
    fn unregister_all(&mut self);
}

/// The Mac's bookkeeping: which action each registered id fires.
#[cfg(any(target_os = "macos", test))]
struct Registry<O: Os> {
    os: O,
    /// (id, action), shared with the OS press handler.
    live: Arc<Mutex<Vec<(u32, String)>>>,
}

#[cfg(any(target_os = "macos", test))]
impl<O: Os> Registry<O> {
    /// Makes `binds` (action, accelerator) the registered set, replacing the last; returns the actions whose key the
    /// OS refused or that can't be registered here. An empty set unregisters everything.
    fn set(&mut self, binds: &[(String, String)]) -> Vec<String> {
        self.os.unregister_all();
        let mut live = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        live.clear();
        let mut taken = Vec::new();
        for (n, (action, acc)) in binds.iter().enumerate() {
            let id = u32::try_from(n + 1).unwrap_or(1);
            if parse_mac(acc).is_some_and(|(mods, code)| self.os.register(id, mods, code)) {
                live.push((id, action.clone()));
            } else {
                taken.push(action.clone());
            }
        }
        taken
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::sync::{Arc, Mutex};

    use tokio::sync::mpsc::UnboundedSender;

    use super::{HotEvent, Os};

    /// `pf_mac`'s Carbon hotkeys as the registry's OS. Unregisters on drop (the shell's end or the app's quit).
    pub struct Carbon(pf_mac::HotKeys);

    impl Carbon {
        pub fn new(live: &Arc<Mutex<Vec<(u32, String)>>>, events: UnboundedSender<HotEvent>) -> Option<Self> {
            let live = Arc::clone(live);
            pf_mac::HotKeys::new(move |id| {
                let live = live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some((_, action)) = live.iter().find(|(i, _)| *i == id) {
                    let _ = events.send(HotEvent::Fired(action.clone()));
                }
            })
            .map(Self)
        }
    }

    impl Os for Carbon {
        fn register(&mut self, id: u32, mods: u32, code: u32) -> bool {
            self.0.register(id, mods, code)
        }

        fn unregister_all(&mut self) {
            self.0.unregister_all();
        }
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
        pub fn set(&self, binds: Vec<(String, String)>) {
            if self.sets.send(binds).is_ok() {
                // SAFETY: posts to our own thread, whose queue exists (`start` waited for it).
                unsafe {
                    let _ = PostThreadMessageW(self.thread, WM_SET, WPARAM::default(), LPARAM::default());
                }
            }
        }
    }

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
    use std::collections::HashSet;

    use super::{Arc, Mutex, Os, Registry, parse, parse_mac};

    /// An OS where another app holds some keys.
    #[derive(Default)]
    struct Fake {
        held_elsewhere: HashSet<(u32, u32)>,
        ours: Vec<(u32, u32, u32)>,
    }

    impl Os for Fake {
        fn register(&mut self, id: u32, mods: u32, code: u32) -> bool {
            let ok = !self.held_elsewhere.contains(&(mods, code)) && !self.ours.iter().any(|k| k.0 == id);
            if ok {
                self.ours.push((id, mods, code));
            }
            ok
        }

        fn unregister_all(&mut self) {
            self.ours.clear();
        }
    }

    fn binds(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(a, k)| ((*a).into(), (*k).into())).collect()
    }

    fn registry() -> Registry<Fake> {
        Registry {
            os: Fake::default(),
            live: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn actions(r: &Registry<Fake>) -> Vec<String> {
        r.live.lock().unwrap().iter().map(|(_, a)| a.clone()).collect()
    }

    #[test]
    fn a_mac_accelerator_is_carbon_bits_and_a_key_code() {
        assert_eq!(parse_mac("CommandOrControl+Shift+M"), Some((1 << 8 | 1 << 9, 46)));
        assert_eq!(parse_mac("Control+Alt+0"), Some((1 << 12 | 1 << 11, 29)));
        assert_eq!(parse_mac("F19"), Some((0, 80)));
        assert_eq!(parse_mac("Alt+F13"), Some((1 << 11, 105)));
        assert_eq!(parse_mac("CommandOrControl+Space"), Some((1 << 8, 49)));
        assert_eq!(parse_mac("Control+\\"), Some((1 << 12, 42)));
        assert_eq!(parse_mac("Super+M"), None, "a Mac has no Windows key");
        assert_eq!(parse_mac("F24"), None);
        assert_eq!(parse_mac("Insert"), None);
        assert_eq!(parse_mac(""), None);
    }

    #[test]
    fn bind_rebind_clash_and_unbind() {
        let mut r = registry();
        r.os.held_elsewhere
            .insert(parse_mac("CommandOrControl+Shift+D").unwrap());
        // bind: both keys, one taken by another app
        let taken = r.set(&binds(&[
            ("mute", "CommandOrControl+Shift+M"),
            ("deafen", "CommandOrControl+Shift+D"),
        ]));
        assert_eq!(taken, ["deafen"]);
        assert_eq!(actions(&r), ["mute"]);
        // rebind: the old key is let go, the new one registered, no stale action
        let taken = r.set(&binds(&[("mute", "CommandOrControl+Shift+K")]));
        assert_eq!(taken, Vec::<String>::new());
        assert_eq!(r.os.ours.len(), 1);
        assert_eq!(r.os.ours[0].2, parse_mac("CommandOrControl+Shift+K").unwrap().1);
        assert_eq!(actions(&r), ["mute"]);
        // a key a Mac can't register is reported like a clash
        assert_eq!(r.set(&binds(&[("mute", "Super+M")])), ["mute"]);
        // unbind everything
        assert_eq!(r.set(&[]), Vec::<String>::new());
        assert!(r.os.ours.is_empty() && actions(&r).is_empty());
    }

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
