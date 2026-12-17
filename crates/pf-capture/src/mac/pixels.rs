//! Copying `CoreVideo` pixel buffers into tightly packed frames.

use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};

use super::instant_at;
use crate::PixelFormat;
use crate::video::{FrameInfo, FrameSink};

/// Sends a sample's picture to `sink`. Samples with no picture (a still screen) are skipped. False once the
/// reader is gone.
pub(super) fn send_sample(sink: &mut FrameSink, sample: &CMSampleBuffer) -> bool {
    // SAFETY: `sample` is a valid sample buffer the OS handed us for this call.
    let (Some(image), time) = (unsafe { sample.image_buffer() }, unsafe {
        sample.presentation_time_stamp()
    }) else {
        return true;
    };
    let at_ns = if time.timescale > 0 {
        (i128::from(time.value) * 1_000_000_000 / i128::from(time.timescale)).max(0) as u64
    } else {
        u64::MAX // no time: now
    };
    let Some(locked) = Locked::new(&image) else { return true };
    let (format, width, height) = locked.shape();
    let Some(format) = format else { return true };
    let stride = Locked::row_bytes(format, width);
    let info = FrameInfo {
        format,
        width: width as u32,
        height: height as u32,
        stride: stride as u32,
        at: instant_at(at_ns),
    };
    sink.send(info, format_len(format, stride, height), |out| {
        locked.copy_into(format, width, height, out);
    })
}

/// A picture's BGRA pixels, tightly packed, or `None` when it isn't BGRA.
pub(super) fn bgra(image: &CVPixelBuffer) -> Option<(u32, u32, Vec<u8>)> {
    let locked = Locked::new(image)?;
    let (Some(PixelFormat::Bgra), width, height) = locked.shape() else {
        return None;
    };
    let mut out = vec![0; width * height * 4];
    locked.copy_into(PixelFormat::Bgra, width, height, &mut out);
    Some((width as u32, height as u32, out))
}

fn format_len(format: PixelFormat, stride: usize, height: usize) -> usize {
    match format {
        PixelFormat::Bgra => stride * height,
        PixelFormat::Nv12 => stride * height + stride * (height / 2),
    }
}

/// A pixel buffer locked for reading.
struct Locked<'a>(&'a CVPixelBuffer);

impl<'a> Locked<'a> {
    fn new(image: &'a CVPixelBuffer) -> Option<Self> {
        // SAFETY: `image` is a valid pixel buffer; unlocked in `drop`.
        (unsafe { CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) } == 0).then_some(Self(image))
    }

    fn shape(&self) -> (Option<PixelFormat>, usize, usize) {
        #[allow(non_upper_case_globals)]
        let format = match CVPixelBufferGetPixelFormatType(self.0) {
            kCVPixelFormatType_32BGRA => Some(PixelFormat::Bgra),
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange | kCVPixelFormatType_420YpCbCr8BiPlanarFullRange => {
                Some(PixelFormat::Nv12)
            }
            _ => None,
        };
        // NV12 needs even sides; a stray odd row or column is dropped
        let even = |v: usize| if format == Some(PixelFormat::Nv12) { v & !1 } else { v };
        (
            format,
            even(CVPixelBufferGetWidth(self.0)),
            even(CVPixelBufferGetHeight(self.0)),
        )
    }

    /// The frame's row length: the packed row, not the OS's padded one.
    fn row_bytes(format: PixelFormat, width: usize) -> usize {
        match format {
            PixelFormat::Bgra => width * 4,
            PixelFormat::Nv12 => width,
        }
    }

    /// Copies each plane's rows into `out`, packed.
    fn copy_into(&self, format: PixelFormat, width: usize, height: usize, out: &mut [u8]) {
        let row = Self::row_bytes(format, width);
        let planes: &[(usize, usize)] = match format {
            PixelFormat::Bgra => &[(0, height)],
            PixelFormat::Nv12 => &[(0, height), (1, height / 2)],
        };
        let mut dst = out.chunks_exact_mut(row);
        for &(plane, rows) in planes {
            let (base, src_stride) = match format {
                PixelFormat::Bgra => (CVPixelBufferGetBaseAddress(self.0), CVPixelBufferGetBytesPerRow(self.0)),
                PixelFormat::Nv12 => (
                    CVPixelBufferGetBaseAddressOfPlane(self.0, plane),
                    CVPixelBufferGetBytesPerRowOfPlane(self.0, plane),
                ),
            };
            let base = base.cast::<u8>().cast_const();
            if base.is_null() || src_stride < row {
                return;
            }
            for (r, d) in (0..rows).zip(&mut dst) {
                // SAFETY: the buffer is locked; row `r` of this plane starts `r * src_stride` bytes in and holds at
                // least `row` bytes (`src_stride >= row`, and `rows` is within the plane's height).
                d.copy_from_slice(unsafe { std::slice::from_raw_parts(base.add(r * src_stride), row) });
            }
        }
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: locked read-only in `new`.
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly) };
    }
}
