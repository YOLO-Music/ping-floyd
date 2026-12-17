//! Spell check for the message box (#1152): one [`Speller`] trait over the OS checkers (macOS `NSSpellChecker` in
//! pf-mac, Windows `ISpellChecker` in pf-win), a fake for tests, and [`candidates`], the words worth checking.
//! Both OS checkers follow the system language; today's app has no spell-check toggle, so neither does this.
use std::collections::HashSet;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use pf_core::chat::compose::{self, Mark};
use unicode_segmentation::UnicodeSegmentation;

/// A spell checker. Called off the UI thread (checking) and on it (the right-click menu's one word).
pub trait Speller: Send + Sync {
    /// Whether the checker flags `word`.
    fn misspelt(&self, word: &str) -> bool;
    /// Up to 5 fixes for `word`.
    fn suggest(&self, word: &str) -> Vec<String>;
    /// Adds `word` to the user's dictionary.
    fn learn(&self, word: &str);
}

/// The OS checker, shared by every box; `None` where there isn't one (Linux, or Windows without a checker).
pub fn system() -> Option<Arc<dyn Speller>> {
    static SYSTEM: OnceLock<Option<Arc<dyn Speller>>> = OnceLock::new();
    SYSTEM.get_or_init(os).clone()
}

#[cfg(target_os = "macos")]
#[allow(clippy::unnecessary_wraps)] // the other OSes can come up empty
fn os() -> Option<Arc<dyn Speller>> {
    // NSSpellChecker isn't documented as thread-safe: one caller at a time (the batch thread, the menu on the UI thread)
    struct Mac(Mutex<()>);
    impl Speller for Mac {
        fn misspelt(&self, word: &str) -> bool {
            let _g = self.0.lock();
            pf_mac::is_misspelt(word)
        }
        fn suggest(&self, word: &str) -> Vec<String> {
            let _g = self.0.lock();
            pf_mac::spelling_fixes(word).unwrap_or_default()
        }
        fn learn(&self, word: &str) {
            let _g = self.0.lock();
            pf_mac::learn_spelling(word);
        }
    }
    Some(Arc::new(Mac(Mutex::new(()))))
}

#[cfg(windows)]
fn os() -> Option<Arc<dyn Speller>> {
    impl Speller for pf_win::Speller {
        fn misspelt(&self, word: &str) -> bool {
            self.misspelt(word)
        }
        fn suggest(&self, word: &str) -> Vec<String> {
            self.suggest(word)
        }
        fn learn(&self, word: &str) {
            self.learn(word);
        }
    }
    pf_win::Speller::new().map(|s| Arc::new(s) as Arc<dyn Speller>)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os() -> Option<Arc<dyn Speller>> {
    None // shortcut: no Linux checker (Hunspell would be a new dependency); upgrade if Linux becomes a target
}

/// What Learn and Ignore changed, shared by every box: the words ignored this session, and a count that moves on each
/// change so a box drops its cached answers.
static IGNORED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Ignores `word` in every box until the app restarts.
pub fn ignore(word: &str) {
    if let Ok(mut g) = IGNORED.lock() {
        g.get_or_insert_with(HashSet::new).insert(word.to_string());
    }
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// Whether `word` was ignored.
pub fn ignored(word: &str) -> bool {
    IGNORED
        .lock()
        .is_ok_and(|g| g.as_ref().is_some_and(|s| s.contains(word)))
}

/// Tells every box a word was learnt (the dictionary changed).
pub fn learnt() {
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// How many times Learn or Ignore ran.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

/// The words of `text` worth checking, by byte range: not in code or links, not a mention (`@x`, `#x`), an emoji
/// shortcode (`:x`), a web address, or a word with a digit or a single letter.
pub fn candidates(text: &str) -> Vec<Range<usize>> {
    let skip_marks = Mark::Code.bit() | Mark::Block.bit() | Mark::Link.bit();
    let mut skip: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for r in compose::look(text) {
        if r.marks & skip_marks != 0 {
            skip.push(at..at + r.len);
        }
        at += r.len;
    }
    let mut out = Vec::new();
    for (i, w) in text.split_word_bound_indices() {
        let first = w.chars().next().is_some_and(char::is_alphabetic);
        if !first || w.chars().count() < 2 || w.chars().any(|c| c.is_ascii_digit()) {
            continue;
        }
        let before = text[..i].chars().next_back();
        let token = text[..i].rsplit(char::is_whitespace).next().unwrap_or("");
        let rest = text[i..].split(char::is_whitespace).next().unwrap_or("");
        let addr = format!("{token}{rest}");
        if matches!(before, Some('@' | '#' | ':' | '/' | '.' | '_'))
            || addr.contains("://")
            || addr.starts_with("www.")
            || skip.iter().any(|s| s.contains(&i))
        {
            continue;
        }
        out.push(i..i + w.len());
    }
    out
}

/// A checker that flags a fixed list of words, for tests.
#[cfg(test)]
pub struct Fake(pub Vec<&'static str>);

#[cfg(test)]
impl Speller for Fake {
    fn misspelt(&self, word: &str) -> bool {
        self.0.contains(&word)
    }
    fn suggest(&self, word: &str) -> Vec<String> {
        vec![format!("{word}!")]
    }
    fn learn(&self, _: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(t: &str) -> Vec<&str> {
        candidates(t).into_iter().map(|r| &t[r]).collect()
    }

    #[test]
    fn plain_words_are_checked() {
        assert_eq!(words("hello wrold, don't"), ["hello", "wrold", "don't"]);
    }

    #[test]
    fn code_links_mentions_shortcodes_and_addresses_are_skipped() {
        let t = "bad `codee` [lnk](https://exmple.com) @frend :smle: see https://exmple.org/pth www.exmple.com x9 end";
        assert_eq!(words(t), ["bad", "see", "end"]);
    }

    #[test]
    fn the_fake_flags_its_words() {
        let f = Fake(vec!["wrold"]);
        assert!(f.misspelt("wrold") && !f.misspelt("world"));
        assert_eq!(f.suggest("wrold"), ["wrold!"]);
    }
}
