//! BGRA capture textures to NV12 at the asked size, on the GPU's video processor, then read back; or, with
//! no video processor (WARP, basic display driver, some VMs), on the CPU (#1050).

use std::mem::ManuallyDrop;

use ::windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use ::windows::Win32::Foundation::{E_FAIL, HMODULE, RECT};
use ::windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use ::windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use ::windows::Win32::Graphics::Dxgi::IDXGIDevice;
use ::windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use ::windows::core::{Interface, Result};

use super::nv12::{Matrix, Scratch, bgra_to_nv12};
use crate::{CaptureError, Fps, Res};

/// One D3D11 device for a capture, and the video processor sized for its current frames.
pub(super) struct Converter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// `None`: no video processor, convert on the CPU.
    video: Option<(ID3D11VideoDevice, ID3D11VideoContext)>,
    res: Res,
    fps: Fps,
    out: Option<Output>,
    cpu: Cpu,
}

/// The CPU path's staging texture (for one input size) and scratch.
#[derive(Default)]
struct Cpu {
    staging: Option<((u32, u32), ID3D11Texture2D)>,
    scratch: Scratch,
}

// SAFETY: D3D11 devices are free-threaded and the device is multithread-protected (see `new`); the
// converter is only used under its capture's mutex, so the immediate context is never used concurrently.
unsafe impl Send for Converter {}

/// The processor and textures for one (input size, output size).
struct Output {
    key: (u32, u32, u32, u32),
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    target: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    staging: ID3D11Texture2D,
}

impl Converter {
    pub(super) fn new(res: Res, fps: Fps) -> std::result::Result<Self, CaptureError> {
        // the real GPU if it has a video processor, else WARP and the CPU converter
        let gpu = create(D3D_DRIVER_TYPE_HARDWARE).ok().and_then(|(device, context)| {
            let video = (device.cast().ok()?, context.cast().ok()?);
            Some((device, context, Some(video)))
        });
        let (device, context, video) = if let Some(gpu) = gpu {
            gpu
        } else {
            let (device, context) = create(D3D_DRIVER_TYPE_WARP)
                .map_err(|_| CaptureError::Unsupported("screen share needs a Direct3D 11 device"))?;
            (device, context, None)
        };
        // the capture's thread-pool threads and ours share the device
        // SAFETY: a plain flag on a live device.
        let _ = unsafe { device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true) };
        Ok(Self {
            device,
            context,
            video,
            res,
            fps,
            out: None,
            cpu: Cpu::default(),
        })
    }

    /// The same device as `WinRT` wants it for the capture's frame pool.
    pub(super) fn winrt_device(&self) -> Result<IDirect3DDevice> {
        let dxgi: IDXGIDevice = self.device.cast()?;
        // SAFETY: dxgi is a live DXGI device.
        unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()
    }

    /// Converts the top-left `w`×`h` of `texture`, then calls `emit(width, height, copy)`, where `copy` writes
    /// the NV12 frame, tightly packed (stride = width), into a buffer of `width * height * 3 / 2` bytes.
    pub(super) fn convert(
        &mut self,
        texture: &ID3D11Texture2D,
        w: u32,
        h: u32,
        emit: impl FnOnce(u32, u32, &mut dyn FnMut(&mut [u8])),
    ) -> Result<()> {
        if w < 2 || h < 2 {
            return Ok(());
        }
        let (out_w, out_h) = self.res.fit(w, h);
        let Some((video, video_context)) = &self.video else {
            return self.convert_cpu(texture, (w, h), (out_w, out_h), emit);
        };
        let key = (w, h, out_w, out_h);
        let out = match &mut self.out {
            Some(out) if out.key == key => out,
            slot => slot.insert(Output::new(&self.device, video, key, self.fps)?),
        };
        let mut input: Option<ID3D11VideoProcessorInputView> = None;
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let source = RECT {
            left: 0,
            top: 0,
            right: w.cast_signed(),
            bottom: h.cast_signed(),
        };
        let scaled = RECT {
            left: 0,
            top: 0,
            right: out_w.cast_signed(),
            bottom: out_h.cast_signed(),
        };
        // SAFETY: every interface is live; the rects and desc outlive the calls; the stream's view is released after Blt.
        unsafe {
            video.CreateVideoProcessorInputView(texture, &out.enumerator, &raw const desc, Some(&raw mut input))?;
            video_context.VideoProcessorSetStreamSourceRect(&out.processor, 0, true, Some(&raw const source));
            video_context.VideoProcessorSetStreamDestRect(&out.processor, 0, true, Some(&raw const scaled));
            video_context.VideoProcessorSetOutputTargetRect(&out.processor, true, Some(&raw const scaled));
            // RGB full range in (bitfield 0), BT.601 limited range out (Nominal_Range 16-235 in bits 4-5):
            // what receivers assume for an untagged frame
            let rgb_full = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
            let bt601_limited = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 4 };
            video_context.VideoProcessorSetStreamColorSpace(&out.processor, 0, &raw const rgb_full);
            video_context.VideoProcessorSetOutputColorSpace(&out.processor, &raw const bt601_limited);
            // no driver "enhancements" (contrast, denoise, edge, super resolution): they smear text in a share
            video_context.VideoProcessorSetStreamAutoProcessingMode(&out.processor, 0, false);
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let blt = video_context.VideoProcessorBlt(&out.processor, &out.view, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            blt?;
            self.context.CopyResource(&out.staging, &out.target);
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: staging is a CPU-readable texture; unmapped below before anything else touches it.
        unsafe {
            self.context
                .Map(&out.staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
        };
        let pitch = mapped.RowPitch as usize;
        let (ow, oh) = (out_w as usize, out_h as usize);
        // SAFETY: a mapped NV12 texture is oh rows of Y then oh/2 rows of UV, each `pitch` bytes apart (pitch ≥ ow).
        let mapped_bytes = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * (oh + oh / 2)) };
        emit(out_w, out_h, &mut |buf: &mut [u8]| {
            for (row, dst) in buf.chunks_exact_mut(ow).take(oh + oh / 2).enumerate() {
                dst.copy_from_slice(&mapped_bytes[row * pitch..row * pitch + ow]);
            }
        });
        // SAFETY: mapped above; mapped_bytes isn't used past here.
        unsafe { self.context.Unmap(&out.staging, 0) };
        Ok(())
    }

    /// The no-video-processor path: copy the top-left `w`×`h` to a staging texture, map it, convert on the CPU.
    fn convert_cpu(
        &mut self,
        texture: &ID3D11Texture2D,
        (w, h): (u32, u32),
        (out_w, out_h): (u32, u32),
        emit: impl FnOnce(u32, u32, &mut dyn FnMut(&mut [u8])),
    ) -> Result<()> {
        let cpu = &mut self.cpu;
        let staging = match &cpu.staging {
            Some((key, t)) if *key == (w, h) => t.clone(),
            _ => {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                // SAFETY: texture is live; desc is a valid out-pointer.
                unsafe { texture.GetDesc(&raw mut desc) };
                desc.Width = w;
                desc.Height = h;
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                let mut t = None;
                // SAFETY: desc outlives the call; the out-pointer is valid.
                unsafe { self.device.CreateTexture2D(&raw const desc, None, Some(&raw mut t))? };
                let t = t.ok_or(E_FAIL)?;
                cpu.staging = Some(((w, h), t.clone()));
                t
            }
        };
        let region = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: w,
            bottom: h,
            back: 1,
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are live and the box is inside the source; staging is unmapped below.
        unsafe {
            self.context
                .CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, 0, Some(&raw const region));
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
        }
        let pitch = mapped.RowPitch as usize;
        // SAFETY: a mapped BGRA texture is h rows of `pitch` bytes, the first w*4 of each pixels.
        let bytes =
            unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * (h as usize - 1) + w as usize * 4) };
        emit(out_w, out_h, &mut |buf: &mut [u8]| {
            bgra_to_nv12(
                &mut cpu.scratch,
                bytes,
                pitch,
                (w, h),
                (out_w, out_h),
                Matrix::Bt601,
                buf,
            );
        });
        // SAFETY: mapped above; bytes isn't used past here.
        unsafe { self.context.Unmap(&staging, 0) };
        Ok(())
    }
}

fn create(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: valid out-pointers; no feature-level list (the defaults).
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )?;
    }
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(E_FAIL.into()),
    }
}

impl Output {
    fn new(device: &ID3D11Device, video: &ID3D11VideoDevice, key: (u32, u32, u32, u32), fps: Fps) -> Result<Self> {
        let (in_w, in_h, out_w, out_h) = key;
        let rate = DXGI_RATIONAL {
            Numerator: fps.per_second(),
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: in_w,
            InputHeight: in_h,
            OutputFrameRate: rate,
            OutputWidth: out_w,
            OutputHeight: out_h,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: out_w,
            Height: out_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut target, mut staging, mut view) = (None, None, None);
        let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        // SAFETY: the descs outlive the calls; the out-pointers are valid.
        unsafe {
            let enumerator = video.CreateVideoProcessorEnumerator(&raw const content)?;
            let processor = video.CreateVideoProcessor(&enumerator, 0)?;
            device.CreateTexture2D(&raw const desc, None, Some(&raw mut target))?;
            let target = target.ok_or(E_FAIL)?;
            video.CreateVideoProcessorOutputView(&target, &enumerator, &raw const view_desc, Some(&raw mut view))?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            device.CreateTexture2D(&raw const desc, None, Some(&raw mut staging))?;
            Ok(Self {
                key,
                enumerator,
                processor,
                target,
                view: view.ok_or(E_FAIL)?,
                staging: staging.ok_or(E_FAIL)?,
            })
        }
    }
}
