/// What can go wrong making a file.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Not 1 or 2 channels, or channels of different lengths.
    #[error("audio files need 1 or 2 channels of one length")]
    Channels,
    /// A sample rate, bitrate or size the format can't hold.
    #[error("unsupported {0}")]
    Unsupported(&'static str),
    /// A file this can't read back, in words for the user.
    #[error("{0}")]
    Decode(&'static str),
    /// The FLAC encoder refused the audio.
    #[error("FLAC: {0}")]
    Flac(String),
    /// Writing a take failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// 1 or 2 channels of one length, or `Error::Channels`.
pub(crate) fn check_channels<C: AsRef<[f32]>>(channels: &[C]) -> Result<usize, Error> {
    let n = channels.first().map_or(0, |c| c.as_ref().len());
    if !(1..=2).contains(&channels.len()) || channels.iter().any(|c| c.as_ref().len() != n) {
        return Err(Error::Channels);
    }
    Ok(n)
}
