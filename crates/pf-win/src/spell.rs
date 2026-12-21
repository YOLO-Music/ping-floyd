//! `ISpellChecker` (`Win32_Globalization`). COM objects stay on one thread that owns them (apartment rules): callers
//! send a request and wait, so `Speller` is `Send + Sync` and any thread may call it.
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};

use windows::Win32::Globalization::{
    GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

enum Req {
    Misspelt(String, Sender<bool>),
    Suggest(String, Sender<Vec<String>>),
    Learn(String),
}

/// The system spell checker, in the user's language (en-US when Windows has no dictionary for it).
pub struct Speller {
    tx: Mutex<Sender<Req>>,
}

impl Speller {
    /// Starts the checker's thread and returns at once: Windows creates the checker there, not on the caller's (UI)
    /// thread. Until it's ready requests wait; with no spell checker at all they get "not misspelt" and no fixes.
    #[must_use]
    pub fn new() -> Option<Self> {
        let (tx, rx) = channel::<Req>();
        std::thread::Builder::new()
            .name("spell".into())
            .spawn(move || {
                let Some(mut checker) = create() else { return }; // the channel closes: every ask answers its default
                while let Ok(req) = rx.recv() {
                    match req {
                        Req::Misspelt(w, back) => {
                            back.send(misspelt(&checker, &w)).ok();
                        }
                        Req::Suggest(w, back) => {
                            back.send(suggest(&checker, &w)).ok();
                        }
                        Req::Learn(w) => {
                            let w = HSTRING::from(w);
                            // SAFETY: `w` is a NUL-terminated UTF-16 string alive for the call.
                            unsafe { checker.Add(&w) }.ok();
                            // the checker that added it still flags it (seen on Windows 11); a new one doesn't
                            checker = create().unwrap_or(checker);
                        }
                    }
                }
            })
            .ok()?;
        Some(Self { tx: Mutex::new(tx) })
    }

    fn ask<T>(&self, make: impl FnOnce(Sender<T>) -> Req) -> Option<T> {
        let (back, got) = channel();
        self.tx.lock().ok()?.send(make(back)).ok()?;
        got.recv().ok()
    }

    /// Whether `word` is flagged. A dead checker flags nothing.
    pub fn misspelt(&self, word: &str) -> bool {
        self.ask(|b| Req::Misspelt(word.to_string(), b)).unwrap_or(false)
    }

    /// Windows' guesses for `word`, at most 5.
    pub fn suggest(&self, word: &str) -> Vec<String> {
        self.ask(|b| Req::Suggest(word.to_string(), b)).unwrap_or_default()
    }

    /// Adds `word` to the user's dictionary.
    pub fn learn(&self, word: &str) {
        if let Ok(tx) = self.tx.lock() {
            tx.send(Req::Learn(word.to_string())).ok();
        }
    }
}

fn create() -> Option<ISpellChecker> {
    // SAFETY: plain COM start-up on this thread, then the factory's own calls with strings that outlive them.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let factory: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut name = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
        let n = GetUserDefaultLocaleName(&mut name);
        let lang = if n > 1 {
            HSTRING::from_wide(&name[..n as usize - 1])
        } else {
            HSTRING::from("en-US")
        };
        let lang = if factory.IsSupported(&lang).is_ok_and(windows::core::BOOL::as_bool) {
            lang
        } else {
            HSTRING::from("en-US")
        };
        factory.CreateSpellChecker(&lang).ok()
    }
}

fn misspelt(c: &ISpellChecker, word: &str) -> bool {
    let w = HSTRING::from(word);
    // SAFETY: `w` is NUL-terminated UTF-16 alive for the calls; the enumerator is ours.
    unsafe {
        let Ok(errors) = c.Check(&w) else { return false };
        // S_OK with an error object when the word is wrong; S_FALSE (no item) when it is fine
        let mut one = None;
        errors.Next(&raw mut one).0 == 0 && one.is_some()
    }
}

fn suggest(c: &ISpellChecker, word: &str) -> Vec<String> {
    let w = HSTRING::from(word);
    let mut out = Vec::new();
    // SAFETY: `w` outlives the call; each string `Next` hands over is CoTaskMem-allocated, read once, then freed.
    unsafe {
        let Ok(list) = c.Suggest(&w) else { return out };
        while out.len() < 5 {
            let mut one = [PWSTR::null()];
            let mut got = 0u32;
            if list.Next(&mut one, Some(&raw mut got)).0 != 0 || got == 0 {
                break;
            }
            if let Ok(s) = PCWSTR(one[0].0).to_string() {
                out.push(s);
            }
            CoTaskMemFree(Some(one[0].0.cast()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::Speller;

    #[test]
    fn flags_and_fixes_a_misspelling() {
        // skipped where Windows has no checker (a bare CI image)
        let Some(s) = Speller::new() else { return };
        if !s.misspelt("wrold") {
            return;
        }
        assert!(!s.misspelt("world"));
        assert!(s.suggest("wrold").iter().any(|w| w == "world"));
    }
}
