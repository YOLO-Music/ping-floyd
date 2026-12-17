//! A shared app's sound through WASAPI process loopback (Windows 10 2004 and later): a window's process tree only,
//! or for a screen everything but ours, so friends never hear themselves.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{self, SyncSender};
use std::thread;
use std::time::Duration;

use ::windows::Win32::Foundation::{HANDLE, WAIT_EVENT, WAIT_OBJECT_0};
use ::windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceCompletionHandler, IAudioCaptureClient, IAudioClient,
    PROCESS_LOOPBACK_MODE, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use ::windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use ::windows::Win32::System::Com::BLOB;
use ::windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use ::windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use ::windows::Win32::System::Variant::VT_BLOB;
use ::windows::core::{HRESULT, Interface};

use super::graphics::{Target, own_pid, target, window_pid};
use super::{Owned, com, tree};
use crate::audio::audio_ring;
use crate::{APP_AUDIO_CHANNELS, APP_AUDIO_RATE_HZ, AudioStream, CaptureError, Running, Source};

/// WASAPI's buffer: 20 ms, in 100 ns units.
const BUFFER_100NS: i64 = 200_000;

pub(crate) fn start_app_audio(source: &Source) -> Result<AudioStream, CaptureError> {
    match target(&source.id)? {
        Target::Window(w) => {
            // the include mode takes the app's whole process tree: never one that holds ours
            let pid = window_pid(w);
            if let Some(why) = tree::carries_ours(pid) {
                return Err(CaptureError::Unsupported(why));
            }
            start(pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)
        }
        Target::Screen(_) => start(own_pid(), PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE),
    }
}

/// Captures `pid`'s process tree (include) or everything else (exclude) on a thread of its own.
pub(super) fn start(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<AudioStream, CaptureError> {
    let (producer, ring) = audio_ring();
    // SAFETY: a new unnamed manual-reset event; closed by the stop closure below or on failure.
    let stop = Owned(unsafe { CreateEventW(None, true, false, None) }?);
    let stop_raw = stop.0.0 as usize; // HANDLE isn't Send; the event is process-wide
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let thread = thread::Builder::new()
        .name("pf-capture app audio".into())
        .spawn(move || run(pid, mode, producer, stop_raw, &ready_tx))
        .map_err(|e| CaptureError::Os(e.to_string()))?;
    match ready_rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(CaptureError::Os("the app audio thread died".into())),
    }
    std::mem::forget(stop); // now owned by the stop closure
    let running = Running::new(move || {
        let stop = Owned(HANDLE(stop_raw as _));
        // SAFETY: the event is alive until `stop` drops after the join.
        let _ = unsafe { SetEvent(stop.0) };
        let _ = thread.join();
    });
    Ok(AudioStream { ring, running })
}

fn run(
    pid: u32,
    mode: PROCESS_LOOPBACK_MODE,
    mut ring: rtrb::Producer<f32>,
    stop: usize,
    ready: &SyncSender<Result<(), CaptureError>>,
) {
    com();
    let opened = open(pid, mode);
    let (client, capture, event) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let waits = [HANDLE(stop as _), event.0];
    loop {
        // SAFETY: both events live past the loop (stop until Running joins us, event until we return).
        // anything but our buffer event (stop, or a failed wait) ends it, rather than spin on a broken wait
        if unsafe { WaitForMultipleObjects(&waits, false, INFINITE) } != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
            break;
        }
        if drain(&capture, &mut ring).is_err() {
            break; // the device or the app went away: the reader sees no more samples
        }
    }
    // SAFETY: a started client.
    let _ = unsafe { client.Stop() };
}

/// Activates and starts the loopback client: (client, its capture service, its buffer event).
fn open(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<(IAudioClient, IAudioCaptureClient, Owned), CaptureError> {
    let client = activate(pid, mode)?;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: APP_AUDIO_CHANNELS as u16,
        nSamplesPerSec: APP_AUDIO_RATE_HZ,
        nAvgBytesPerSec: APP_AUDIO_RATE_HZ * APP_AUDIO_CHANNELS as u32 * 4,
        nBlockAlign: APP_AUDIO_CHANNELS as u16 * 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
    // SAFETY: format outlives Initialize; the event is set as the client's and outlives it (dropped after).
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_100NS,
            0,
            &raw const format,
            None,
        )?;
        let event = Owned(CreateEventW(None, false, false, None)?);
        client.SetEventHandle(event.0)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok((client, capture, event))
    }
}

/// Moves every ready packet into the ring; drops what doesn't fit (the reader is behind).
fn drain(capture: &IAudioCaptureClient, ring: &mut rtrb::Producer<f32>) -> ::windows::core::Result<()> {
    // SAFETY: GetBuffer's pointer is valid for `frames` frames of our float stereo format until ReleaseBuffer.
    unsafe {
        while capture.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
            capture.GetBuffer(&raw mut data, &raw mut frames, &raw mut flags, None, None)?;
            let len = frames as usize * APP_AUDIO_CHANNELS;
            let fit = len.min(ring.slots()) & !1; // whole frames, so L and R never swap
            if let Ok(chunk) = ring.write_chunk_uninit(fit) {
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    chunk.fill_from_iter(std::iter::repeat(0.0));
                } else {
                    #[expect(clippy::cast_ptr_alignment, reason = "WASAPI buffers are frame-aligned floats")]
                    let samples = std::slice::from_raw_parts(data.cast::<f32>(), len);
                    chunk.fill_from_iter(samples.iter().copied());
                }
            }
            capture.ReleaseBuffer(frames)?;
        }
    }
    Ok(())
}

/// Signals when the async activation finishes; must be agile, as the docs require.
mod handler {
    #![allow(clippy::pedantic, reason = "the implement macro's output")]

    use std::sync::mpsc::SyncSender;

    use ::windows::Win32::Media::Audio::{
        IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
        IActivateAudioInterfaceCompletionHandler_Impl,
    };
    use ::windows::Win32::System::Com::{IAgileObject, IAgileObject_Impl};
    use ::windows::core::{Ref, implement};

    #[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
    pub(super) struct Activated(pub(super) SyncSender<()>);

    impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
        fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> ::windows::core::Result<()> {
            let _ = self.0.try_send(());
            Ok(())
        }
    }

    impl IAgileObject_Impl for Activated_Impl {}
}

fn activate(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<IAudioClient, CaptureError> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: mode,
            },
        },
    };
    // a VT_BLOB pointing at `params`: ManuallyDrop, as its Drop would PropVariantClear (free) our stack blob
    let prop = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&raw mut params).cast(),
                    },
                },
            }),
        },
    });
    let (tx, rx) = mpsc::sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = handler::Activated(tx).into();
    // SAFETY: prop and params outlive the activation, which we wait for below before returning.
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const *prop),
            &handler,
        )
    }?;
    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|_| CaptureError::Os("app audio activation timed out".into()))?;
    let (mut result, mut client) = (HRESULT(0), None);
    // SAFETY: the operation has completed; valid out-pointers.
    unsafe { operation.GetActivateResult(&raw mut result, &raw mut client) }?;
    result.ok()?;
    Ok(client.ok_or(CaptureError::NotFound)?.cast()?)
}
