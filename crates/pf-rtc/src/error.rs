//! What can go wrong in a call (ADR-024).

/// A call failure.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The drift-steering resampler couldn't be made.
    #[error("resampler: {0}")]
    Resampler(String),
    /// libwebrtc refused an operation.
    #[error("webrtc: {0}")]
    WebRtc(String),
    /// A description or candidate from a friend didn't parse.
    #[error("bad sdp from a friend: {0}")]
    BadSdp(String),
    /// The calls task has stopped.
    #[error("calls stopped")]
    Stopped,
}
