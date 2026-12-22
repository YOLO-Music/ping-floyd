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

impl PluginInfo {
    /// It plays notes, not audio. An effect that can also be loaded as one (`Fx|Instrument`) is an effect.
    #[must_use]
    pub fn is_instrument(&self) -> bool {
        self.categories.split('|').next() == Some("Instrument")
    }
}

/// The class category of effects and instruments (`kVstAudioEffectClass`).
const AUDIO_MODULE_CLASS: &str = "Audio Module Class";

/// A loaded bundle. Instances hold it (`Rc`), so it unloads after the last one is released.
pub struct Module {
    path: PathBuf,
    factory: Option<ComPtr<IPluginFactory>>,
    lib: Option<lib::Lib>,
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
        // SAFETY: loading runs the plug-in's own initialisers. The user installed it and the app trusts it as
        // pf-host does; the scan runs out of process (scan.rs), so one that crashes on load is skipped before here.
        let lib = unsafe { lib::open(bundle) }.map_err(fail)?;
        // SAFETY: the SDK's documented entry (`InitDll`, or the Mac's `bundleEntry`), called once, first.
        if !unsafe { lib::init(&lib) } {
            return Err(fail("its entry function failed".into()));
        }
        // From here Drop pairs the entry with the exit function, on the error paths below too.
        let mut module = Self {
            path: bundle.to_path_buf(),
            factory: None,
            lib: Some(lib),
        };
        if let Some(lib) = &module.lib {
            // SAFETY: `GetPluginFactory` is the SDK's documented export with this signature.
            let get =
                unsafe { lib::symbol::<unsafe extern "system" fn() -> *mut IPluginFactory>(lib, "GetPluginFactory") }
                    .ok_or_else(|| fail("no GetPluginFactory".into()))?;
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
            // SAFETY: the SDK's documented exit; every object from this module is released by now (instances hold
            // the module, so they went first).
            unsafe { lib::exit(lib) };
        }
    }
}

/// Windows: the DLL inside the bundle (`Contents/x86_64-win/<name>.vst3`), or an old single-file `.vst3`.
#[cfg(windows)]
mod lib {
    use std::path::Path;

    pub(super) type Lib = libloading::Library;

    /// # Safety
    /// Runs the DLL's `DllMain`.
    pub(super) unsafe fn open(bundle: &Path) -> Result<Lib, String> {
        let file = if bundle.is_dir() {
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64-win"
            } else {
                "x86_64-win"
            };
            let name = bundle.file_name().ok_or("not a bundle")?;
            bundle.join("Contents").join(arch).join(name)
        } else {
            bundle.to_path_buf()
        };
        // SAFETY: the caller's.
        let lib = unsafe { libloading::Library::new(&file) }.map_err(|e| e.to_string())?;
        #[cfg(debug_assertions)]
        let lib = crate::alloc_check::hook_library(lib);
        Ok(lib)
    }

    /// # Safety
    /// `T` is the named export's type.
    pub(super) unsafe fn symbol<T: Copy>(lib: &Lib, name: &str) -> Option<T> {
        // SAFETY: the caller's.
        unsafe { lib.get::<T>(name.as_bytes()) }.ok().map(|f| *f)
    }

    /// `InitDll`, which is optional. # Safety: once, before anything else in the module.
    pub(super) unsafe fn init(lib: &Lib) -> bool {
        // SAFETY: the SDK's signature; the caller's contract.
        unsafe { symbol::<unsafe extern "C" fn() -> bool>(lib, "InitDll").is_none_or(|f| f()) }
    }

    /// `ExitDll`. # Safety: once, after every object from the module is released.
    pub(super) unsafe fn exit(lib: &Lib) {
        // SAFETY: the SDK's signature; the caller's contract.
        if let Some(f) = unsafe { symbol::<unsafe extern "C" fn() -> bool>(lib, "ExitDll") } {
            // SAFETY: as above.
            unsafe { f() };
        }
    }
}

/// Mac: a `CFBundle`, loaded as the SDK's own host does; `bundleEntry` gets the bundle so the plug-in finds its
/// resources. The binary stays loaded after `bundleExit`, as in the SDK: plug-ins leave Objective-C classes behind.
#[cfg(target_os = "macos")]
mod lib {
    use std::ffi::c_void;
    use std::path::Path;

    use objc2_core_foundation::{CFBundle, CFRetained, CFString, CFURL};

    pub(super) type Lib = CFRetained<CFBundle>;

    /// # Safety
    /// Runs the binary's initialisers.
    pub(super) unsafe fn open(bundle: &Path) -> Result<Lib, String> {
        let url = CFURL::from_directory_path(bundle).ok_or("not a path")?;
        let lib = CFBundle::new(None, Some(&url)).ok_or("not a bundle")?;
        // SAFETY: the caller's; a null error pointer asks for no error object.
        if !unsafe { lib.load_executable_and_return_error(std::ptr::null_mut()) } {
            return Err("its binary didn't load (wrong architecture, unsigned or damaged)".into());
        }
        Ok(lib)
    }

    /// # Safety
    /// `T` is the named export's function type.
    pub(super) unsafe fn symbol<T: Copy>(lib: &Lib, name: &str) -> Option<T> {
        let f = lib.function_pointer_for_name(Some(&CFString::from_str(name)));
        // SAFETY: a non-null function pointer, which the caller says is a `T` (a function pointer too).
        (!f.is_null()).then(|| unsafe { std::mem::transmute_copy::<*mut c_void, T>(&f) })
    }

    /// `bundleEntry(CFBundleRef)`, required on the Mac. # Safety: once, before anything else in the module.
    pub(super) unsafe fn init(lib: &Lib) -> bool {
        // SAFETY: the SDK's signature; the caller's contract. The bundle outlives the module.
        unsafe { symbol::<unsafe extern "C" fn(*const CFBundle) -> bool>(lib, "bundleEntry") }
            .is_some_and(|f| unsafe { f(CFRetained::as_ptr(lib).as_ptr()) })
    }

    /// `bundleExit`. # Safety: once, after every object from the module is released.
    pub(super) unsafe fn exit(lib: &Lib) {
        // SAFETY: the SDK's signature; the caller's contract.
        if let Some(f) = unsafe { symbol::<unsafe extern "C" fn() -> bool>(lib, "bundleExit") } {
            // SAFETY: as above.
            unsafe { f() };
        }
    }
}

/// Elsewhere (Linux): VST3 isn't hosted yet.
#[cfg(not(any(windows, target_os = "macos")))]
mod lib {
    use std::path::Path;

    pub(super) enum Lib {}

    pub(super) unsafe fn open(_bundle: &Path) -> Result<Lib, String> {
        Err("VST3 isn't hosted on this OS".into())
    }
    pub(super) unsafe fn symbol<T>(lib: &Lib, _name: &str) -> Option<T> {
        match *lib {}
    }
    pub(super) unsafe fn init(lib: &Lib) -> bool {
        match *lib {}
    }
    pub(super) unsafe fn exit(lib: &Lib) {
        match *lib {}
    }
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
