//! A loaded VST3 module (one bundle) and the plug-in classes it offers.

use std::ffi::{c_char, c_void};
use std::fmt;
use std::path::{Path, PathBuf};
use std::ptr;

use vst3::Steinberg::{FIDString, IPluginFactory, IPluginFactory2, IPluginFactory2Trait, IPluginFactoryTrait};
use vst3::Steinberg::{PClassInfo, PClassInfo2, TUID, kResultOk};
use vst3::{ComPtr, Interface};

use crate::error::{Error, check};

/// A plug-in class's 16-byte id, as the factory names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClassId(pub [u8; 16]);

impl ClassId {
    fn from_tuid(t: &TUID) -> Self {
        Self(t.map(|c| c as u8))
    }
    pub(crate) fn to_tuid(self) -> TUID {
        self.0.map(|b| b as c_char)
    }
    /// From the 32 hex digits `Display` writes.
    pub fn from_hex(s: &str) -> Option<Self> {
        let mut id = [0u8; 16];
        if s.len() != 32 || !s.is_ascii() {
            return None;
        }
        for (i, b) in id.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self(id))
    }
}

impl fmt::Display for ClassId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02X}"))
    }
}

/// One effect or instrument a bundle offers: what the scan reports and the picker lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    /// The `.vst3` bundle (or single file) it lives in.
    pub bundle: PathBuf,
    /// Its class, to create it with.
    pub class: ClassId,
    /// Its name, as the plug-in gives it.
    pub name: String,
    /// Its maker, or empty.
    pub vendor: String,
    /// VST3 sub-categories, `|`-separated (`Fx|Reverb`, `Instrument|Synth`), or empty.
    pub categories: String,
}

/// The class category of effects and instruments (`kVstAudioEffectClass`).
const AUDIO_MODULE_CLASS: &str = "Audio Module Class";

/// A loaded bundle. Instances hold it (`Rc`), so it unloads after the last one is released.
pub struct Module {
    path: PathBuf,
    factory: Option<ComPtr<IPluginFactory>>,
    lib: Option<libloading::Library>,
}

fn text(b: &[c_char]) -> String {
    let bytes: Vec<u8> = b.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Module {
    /// Loads a bundle: runs its entry function and gets its factory. On the UI thread (ADR-030).
    pub fn load(bundle: &Path) -> Result<Self, Error> {
        let fail = |reason: String| Error::LoadFailed {
            path: bundle.to_path_buf(),
            reason,
        };
        let file = binary(bundle)?;
        // SAFETY: loading runs the plug-in's DllMain. The user installed it and the app trusts it as pf-host does;
        // the scan runs out of process (scan.rs), so one that crashes on load is skipped before it gets here.
        let lib = unsafe { libloading::Library::new(&file) }.map_err(|e| fail(e.to_string()))?;
        #[cfg(all(windows, debug_assertions))]
        let lib = crate::alloc_check::hook_library(lib);
        // SAFETY: `InitDll` is the SDK's documented export with this signature.
        if let Ok(init) = unsafe { lib.get::<unsafe extern "C" fn() -> bool>(entry::INIT) }
            // SAFETY: as above; called once, before anything else in the module.
            && !unsafe { init() }
        {
            return Err(fail("its entry function failed".into()));
        }
        // From here Drop pairs InitDll with ExitDll, on the error paths below too.
        let mut module = Self {
            path: bundle.to_path_buf(),
            factory: None,
            lib: Some(lib),
        };
        if let Some(lib) = &module.lib {
            // SAFETY: `GetPluginFactory` is the SDK's documented export with this signature.
            let get = unsafe { lib.get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory") }
                .map_err(|e| fail(e.to_string()))?;
            // SAFETY: as above. It hands over one reference, which ComPtr now owns.
            let factory = unsafe { ComPtr::from_raw(get()) };
            module.factory = Some(factory.ok_or_else(|| fail("GetPluginFactory returned null".into()))?);
        }
        Ok(module)
    }

    /// The effects and instruments it offers.
    pub fn plugins(&self) -> Vec<PluginInfo> {
        let Some(f) = &self.factory else { return Vec::new() };
        let f2 = f.cast::<IPluginFactory2>();
        // SAFETY: a live factory.
        let count = unsafe { f.countClasses() };
        (0..count)
            // SAFETY: a live factory; the class info structs are plain data the calls fill in.
            .filter_map(|i| unsafe {
                if let Some(f2) = &f2 {
                    let mut c: PClassInfo2 = std::mem::zeroed();
                    if f2.getClassInfo2(i, &raw mut c) == kResultOk {
                        return (text(&c.category) == AUDIO_MODULE_CLASS).then(|| PluginInfo {
                            bundle: self.path.clone(),
                            class: ClassId::from_tuid(&c.cid),
                            name: text(&c.name),
                            vendor: text(&c.vendor),
                            categories: text(&c.subCategories),
                        });
                    }
                }
                let mut c: PClassInfo = std::mem::zeroed();
                (f.getClassInfo(i, &raw mut c) == kResultOk && text(&c.category) == AUDIO_MODULE_CLASS).then(|| {
                    PluginInfo {
                        bundle: self.path.clone(),
                        class: ClassId::from_tuid(&c.cid),
                        name: text(&c.name),
                        vendor: String::new(),
                        categories: String::new(),
                    }
                })
            })
            .collect()
    }

    /// A new object of class `class` as interface `I`.
    pub(crate) fn create<I: Interface>(&self, class: ClassId) -> Result<ComPtr<I>, Error> {
        let f = self.factory.as_ref().ok_or(Error::Missing("factory"))?;
        let (cid, mut obj) = (class.to_tuid(), ptr::null_mut::<c_void>());
        // SAFETY: cid and IID are 16-byte ids; on success `obj` holds one reference to an `I`, which ComPtr owns.
        unsafe {
            check(
                f.createInstance(
                    cid.as_ptr(),
                    I::IID.as_ptr().cast::<c_char>() as FIDString,
                    &raw mut obj,
                ),
                "createInstance",
            )?;
            ComPtr::from_raw(obj.cast::<I>()).ok_or(Error::Missing("instance"))
        }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        self.factory = None; // released before the module's exit function
        if let Some(lib) = &self.lib {
            // SAFETY: the SDK's documented export; every object from this module is released by now
            // (instances hold the module, so they went first).
            unsafe {
                if let Ok(exit) = lib.get::<unsafe extern "C" fn() -> bool>(entry::EXIT) {
                    exit();
                }
            }
        }
    }
}

#[cfg(windows)]
mod entry {
    pub(super) const INIT: &[u8] = b"InitDll";
    pub(super) const EXIT: &[u8] = b"ExitDll";
}
#[cfg(not(windows))]
mod entry {
    // shortcut: the Mac's bundleEntry takes a CFBundleRef; `binary` refuses before these are used.
    pub(super) const INIT: &[u8] = b"bundleEntry";
    pub(super) const EXIT: &[u8] = b"bundleExit";
}

/// The binary inside a bundle (`Contents/x86_64-win/<name>.vst3`), or an old single-file `.vst3`.
#[cfg(windows)]
fn binary(bundle: &Path) -> Result<PathBuf, Error> {
    if !bundle.is_dir() {
        return Ok(bundle.to_path_buf());
    }
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64-win"
    } else {
        "x86_64-win"
    };
    let name = bundle.file_name().ok_or_else(|| Error::LoadFailed {
        path: bundle.to_path_buf(),
        reason: "not a bundle".into(),
    })?;
    Ok(bundle.join("Contents").join(arch).join(name))
}

#[cfg(not(windows))]
fn binary(_bundle: &Path) -> Result<PathBuf, Error> {
    Err(Error::Unsupported(
        "VST3 on this OS (the Mac's VST3 and AU are the Mac session's)",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_ids_round_trip_through_hex() {
        let id = ClassId(std::array::from_fn(|i| (i * 17) as u8));
        assert_eq!(ClassId::from_hex(&id.to_string()), Some(id));
        assert_eq!(ClassId::from_tuid(&id.to_tuid()), id);
        assert_eq!(ClassId::from_hex("zz"), None);
    }

    #[test]
    fn loading_a_missing_bundle_fails_cleanly() {
        assert!(Module::load(Path::new("no-such.vst3")).is_err());
    }
}
