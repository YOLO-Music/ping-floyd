//! Audio files: the decoder, the MP3 encoder, the WAV and FLAC writers, and the offline mixdown of a song, for the jam room's
//! Export and takes, and riffs. Pure Rust, no I/O: it builds for wasm32 too.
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
mod reader;
mod wav;

pub use decode::{Decoded, decode, decode_48k, decode_48k_file, decode_48k_max, decode_chunks};
pub use error::Error;
pub use flac::{FLAC_LENGTH_AT, FlacStream, flac_bytes, flac_bytes_16, flac_length};
pub use mixdown::{MAX, MixClip, MixTrack, RATE, mixdown};
pub use mp3::{DECODER_DELAY, encode_mp3};
pub use reader::Reader;
pub use wav::{Depth, clamp, dither, wav_bytes, wav_header};
