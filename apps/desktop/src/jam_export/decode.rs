//! A cached jam file as Export mixes it: `pf_files::decode_48k`, [left] or [left, right] at 48 kHz.
use std::path::Path;

use anyhow::Context as _;

/// The file at `path`, planar at 48 kHz.
pub fn load(path: &Path) -> anyhow::Result<Vec<Vec<f32>>> {
    let bytes = std::fs::read(path).context("the file is gone")?;
    Ok(pf_files::decode_48k(bytes, path.extension().and_then(|e| e.to_str()))?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(load(Path::new("no-such-dir/gone.wav")).is_err());
    }
}
