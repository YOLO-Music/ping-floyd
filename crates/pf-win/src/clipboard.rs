//! The clipboard's HTML on Windows (#1286's other half): the `HTML Format` (`CF_HTML`) a browser, Word or Docs puts there.
//! Only read, never kept. The data is a text header of byte offsets, then the HTML; it is untrusted, so every size is
//! bounded and a bad header gives `None`, never a panic.
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::core::w;

/// The most `CF_HTML` bytes read (a whole page copy is a few hundred KB).
const MAX: usize = 4 << 20;

/// The HTML in a `CF_HTML` blob: its fragment (what was selected), else the whole document.
///
/// Header lines are `Key:digits`, within the first 1 KiB; offsets count bytes from the blob's start.
#[must_use]
pub fn html_from_cf(data: &[u8]) -> Option<String> {
    let data = &data[..data.len().min(MAX)];
    // the clipboard's block is NUL-terminated (and may be padded)
    let data = &data[..data.iter().position(|&b| b == 0).unwrap_or(data.len())];
    let head = String::from_utf8_lossy(&data[..data.len().min(1024)]);
    let get = |key: &str| -> Option<usize> {
        head.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?
            .trim()
            .parse()
            .ok()
    };
    let slice = |a: &str, b: &str| -> Option<String> {
        let (s, e) = (get(a)?, get(b)?);
        let part = data.get(s..e)?;
        String::from_utf8(part.to_vec()).ok().filter(|h| !h.trim().is_empty())
    };
    slice("StartFragment", "EndFragment").or_else(|| slice("StartHTML", "EndHTML"))
}

/// The clipboard's HTML, if it holds any. Nothing on any trouble (the clipboard busy, no HTML, a bad header).
#[must_use]
#[allow(unsafe_code)] // the clipboard's Win32 calls
pub fn clipboard_html() -> Option<String> {
    // SAFETY: a plain registration call with a static string.
    let format = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
    if format == 0 {
        return None;
    }
    // SAFETY: opened and closed on this thread; the locked memory is copied out before it is unlocked and the clipboard
    // closed, and its size bounds the copy.
    unsafe {
        OpenClipboard(None).ok()?;
        let bytes = (|| {
            let h: HANDLE = GetClipboardData(format).ok()?;
            let mem = HGLOBAL(h.0);
            let size = GlobalSize(mem).min(MAX);
            let p = GlobalLock(mem).cast::<u8>();
            if p.is_null() {
                return None;
            }
            let copy = std::slice::from_raw_parts(p, size).to_vec();
            let _ = GlobalUnlock(mem);
            Some(copy)
        })();
        let _ = CloseClipboard();
        html_from_cf(&bytes?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cf(frag: &str) -> Vec<u8> {
        let (pre, post) = ("<html><body><!--StartFragment-->", "<!--EndFragment--></body></html>");
        let hdr = |s: usize, e: usize, fs: usize, fe: usize| {
            format!(
                "Version:0.9\r\nStartHTML:{s:010}\r\nEndHTML:{e:010}\r\nStartFragment:{fs:010}\r\nEndFragment:{fe:010}\r\n"
            )
        };
        let n = hdr(0, 0, 0, 0).len();
        let (fs, fe) = (n + pre.len(), n + pre.len() + frag.len());
        let mut v = hdr(n, fe + post.len(), fs, fe).into_bytes();
        v.extend_from_slice(format!("{pre}{frag}{post}\0").as_bytes());
        v
    }

    #[test]
    fn a_good_blob_gives_its_fragment() {
        assert_eq!(html_from_cf(&cf("<b>héllo</b>")).as_deref(), Some("<b>héllo</b>"));
    }

    #[test]
    fn without_a_fragment_the_whole_document_is_used() {
        let h = "StartHTML:0000000042\r\nEndHTML:0000000056\r\n";
        assert_eq!(h.len(), 42);
        let d = format!("{h}<html><b>x</b>");
        assert_eq!(html_from_cf(d.as_bytes()).as_deref(), Some("<html><b>x</b>"));
    }

    #[test]
    fn bad_headers_give_nothing_and_never_panic() {
        for bad in [
            &b""[..],
            b"no header at all",
            b"StartFragment:abc\r\nEndFragment:5\r\n<b>x</b>",
            b"StartFragment:10\r\nEndFragment:5\r\n<b>x</b>", // backwards
            b"StartFragment:0\r\nEndFragment:99999999999999999999\r\n<b>", // overflows usize
            b"StartFragment:0\r\nEndFragment:4000000000\r\n<b>", // past the end
            b"StartFragment:-1\r\nEndFragment:3\r\n<b>",
            b"StartFragment:0\r\nEndFragment:0\r\n<b>",        // empty
            b"StartFragment:34\r\nEndFragment:36\r\n\xff\xfe", // not UTF-8 (offsets must land on the body)
            b"StartFragment:\r\nEndFragment:\r\n",
        ] {
            assert_eq!(html_from_cf(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn a_header_past_the_first_kib_is_ignored_and_a_huge_blob_is_cut() {
        let mut d = vec![b'x'; 2000];
        d.extend_from_slice(b"\r\nStartFragment:0\r\nEndFragment:5\r\n");
        assert_eq!(html_from_cf(&d), None);
        let mut big = b"StartFragment:0\r\nEndFragment:4\r\n<b>x".to_vec();
        big.resize(MAX * 2, b'y');
        assert!(html_from_cf(&big).is_some());
    }
}
