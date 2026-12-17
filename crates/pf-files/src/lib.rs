//! Audio files: the decoder, the MP3 encoder, the WAV and FLAC writers, and the offline mixdown of a song, for the jam
//! room's Export and takes, Clip that and riffs. Pure Rust: it opens no files (a take writer gets any `Write + Seek`),
//! so it builds for wasm32 too.
#![allow(
    clippy::many_single_char_names,
    reason = "the codecs keep the standard's and the TypeScript's names"
)]
#![allow(
    clippy::cast_possible_wrap,
    reason = "sample counts and stream offsets are far below 2^31"
)]

mod decode;
mod error;
mod flac;
mod mixdown;
mod mp3;
mod take;
mod wav;

pub use decode::{Decoded, decode};
pub use error::Error;
pub use flac::flac_bytes;
pub use mixdown::{MAX, MixClip, MixTrack, RATE, mixdown};
pub use mp3::{DECODER_DELAY, encode_mp3};
pub use take::{FlacTake, WavTake};
pub use wav::{Depth, clamp, dither, wav_bytes, wav_header};
