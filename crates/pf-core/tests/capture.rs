//! The Capture contract on the fake (ADR-021): handles stop on drop, one camera at a time, MIDI flows.

use pf_core::testing::FakeCapture;
use pf_core::{
    Camera, CameraId, CameraSize, Capture, CaptureError, MidiMessage, MidiPort, MidiPortId, ShareFps, ShareSize,
    ShareSource, SourceId, SourceKind,
};

fn fake() -> FakeCapture {
    let screen = ShareSource {
        id: SourceId("screen:1".into()),
        kind: SourceKind::Screen,
        title: "Screen 1".into(),
        app: String::new(),
        thumbnail: None,
    };
    let camera = |id: &str| Camera {
        id: CameraId(id.into()),
        name: id.into(),
    };
    let pedal = MidiPort {
        id: MidiPortId("pedal".into()),
        name: "pedal".into(),
    };
    FakeCapture::new(vec![screen], vec![camera("brio"), camera("c920")], vec![pedal])
}

#[tokio::test]
async fn a_share_runs_until_its_handle_drops() {
    let capture = fake();
    let source = capture.sources().await.unwrap().remove(0);
    let share = capture
        .share(source, ShareSize::default(), ShareFps::default(), true)
        .await
        .unwrap();
    assert_eq!(capture.running(), ["share:screen:1:P1080:F60:true"]);
    drop(share);
    assert_eq!(capture.running(), Vec::<String>::new());
}

#[tokio::test]
async fn one_camera_at_a_time() {
    let capture = fake();
    let brio = capture
        .camera(CameraId("brio".into()), CameraSize::default())
        .await
        .unwrap();
    let second = capture.camera(CameraId("c920".into()), CameraSize::P480).await;
    assert_eq!(second.err(), Some(CaptureError::CameraBusy));
    drop(brio);
    assert!(capture.camera(CameraId("c920".into()), CameraSize::P480).await.is_ok());
    let gone = capture.camera(CameraId("unplugged".into()), CameraSize::P480).await;
    assert_eq!(gone.err(), Some(CaptureError::NotFound));
}

#[tokio::test]
async fn midi_messages_reach_the_open_input() {
    let capture = fake();
    let (_input, mut messages) = capture.open_midi(MidiPortId("pedal".into())).await.unwrap();
    capture.midi(MidiMessage {
        bytes: [0xB0, 64, 127],
        len: 3,
    });
    assert_eq!(messages.recv().await.unwrap().message(), [0xB0, 64, 127]);
}
