//! Spelling fixes for the message box's right-click menu, from the OS's own checker (Windows `ISpellChecker`, in the
//! user's language). shortcut: macOS answers none yet; `NSSpellChecker` through objc2-app-kit (already in the tree)
//! is the Mac half.

/// The fixes for a misspelled `word` (at most 5), or `None` when it is spelled right or there is no checker.
pub fn fixes(word: &str) -> Option<Vec<String>> {
    os::fixes(word)
}

/// Add to dictionary: the checker accepts `word` from now on.
pub fn learn(word: &str) {
    os::learn(word);
}

#[cfg(windows)]
#[allow(unsafe_code)] // COM (ADR-051): this module only
mod os {
    use windows::Win32::Globalization::{
        GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, ISpellingError, SpellCheckerFactory,
    };
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::core::{HSTRING, PWSTR};

    thread_local! {
        // made once on the UI thread, where GPUI has already initialised OLE
        static CHECKER: Option<ISpellChecker> = make();
    }

    fn make() -> Option<ISpellChecker> {
        let mut buf = [0u16; 85];
        // SAFETY: the buffer is LOCALE_NAME_MAX_LENGTH long, as the call requires.
        let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
        let mine = String::from_utf16_lossy(&buf[..usize::try_from(n - 1).unwrap_or(0)]);
        // SAFETY: COM is initialised on this thread (GPUI's OleInitialize); the factory is a system in-proc server.
        let factory: ISpellCheckerFactory =
            unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;
        [mine.as_str(), "en-US"].into_iter().find_map(|lang| {
            let lang = HSTRING::from(lang);
            // SAFETY: plain COM calls on a live factory with a valid HSTRING.
            unsafe {
                factory.IsSupported(&lang).ok()?.as_bool().then_some(())?;
                factory.CreateSpellChecker(&lang).ok()
            }
        })
    }

    pub fn fixes(word: &str) -> Option<Vec<String>> {
        CHECKER.with(|c| {
            let c = c.as_ref()?;
            let w = HSTRING::from(word);
            // SAFETY: COM calls on a live checker; each returned PWSTR is ours to read once and free.
            unsafe {
                let errors = c.Check(&w).ok()?;
                let mut first: Option<ISpellingError> = None;
                if errors.Next(&raw mut first).is_err() || first.is_none() {
                    return None; // spelled right
                }
                let list = c.Suggest(&w).ok()?;
                let mut out = Vec::new();
                while out.len() < 5 {
                    let mut one = [PWSTR::null()];
                    let mut got = 0u32;
                    if list.Next(&mut one, Some(&raw mut got)).is_err() || got == 0 {
                        break;
                    }
                    out.push(one[0].to_string().unwrap_or_default());
                    CoTaskMemFree(Some(one[0].0.cast()));
                }
                Some(out)
            }
        })
    }

    pub fn learn(word: &str) {
        CHECKER.with(|c| {
            if let Some(c) = c {
                // SAFETY: a COM call on a live checker with a valid HSTRING.
                let _ = unsafe { c.Add(&HSTRING::from(word)) }; // a word it can't keep just stays flagged
            }
        });
    }
}

#[cfg(not(windows))]
mod os {
    pub fn fixes(_: &str) -> Option<Vec<String>> {
        None
    }

    pub fn learn(_: &str) {}
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    #[allow(unsafe_code)]
    fn a_misspelled_word_gets_fixes_and_a_right_one_none() {
        // SAFETY: the test thread joins an apartment, as the UI thread has one from GPUI.
        let _ = unsafe {
            windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED)
        };
        // shortcut: a Windows without any spell checker language skips this
        let Some(f) = super::fixes("wrld") else { return };
        assert!(!f.is_empty() && f.len() <= 5, "{f:?}");
        assert_eq!(super::fixes("world"), None);
    }
}
