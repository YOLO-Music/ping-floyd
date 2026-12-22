//! Windows: puts the app's icon and name into the exe (packaging/win/app.rc).
//! Mac: links `ScreenCaptureKit` weakly: it's macOS 12.3+, and pf-capture's screen sharing checks for macOS 14 at run
//! time, so older Macs still start the app.
#![allow(clippy::print_stdout)] // cargo reads a build script's instructions from stdout

fn main() -> Result<(), embed_resource::CompilationResult> {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
    }
    println!("cargo:rerun-if-changed=packaging/win/icon.ico");
    // does nothing for other systems
    embed_resource::compile("packaging/win/app.rc", embed_resource::NONE).manifest_optional()
}
