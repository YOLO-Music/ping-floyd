//! Spike M0f's proof against the plug-ins installed on this computer. Ignored: CI runners have none. Run with
//! `cargo test -p pf-plugins -- --ignored --test-threads=1`. In memory only: nothing plays.

use std::rc::Rc;
use std::time::{Duration, Instant};

use vst3::Steinberg::Vst::ParameterInfo_::ParameterFlags_::{kCanAutomate, kIsBypass, kIsReadOnly};

#[cfg(windows)]
use crate::editor::pump;
use crate::processor::tests::rust_allocations;
use crate::{Module, ParamId, Plugin, PluginInfo, Processor, find_bundles, vst3_dirs};

const RATE: f64 = 48_000.0;
const BLOCK: usize = 128;

fn installed() -> Vec<(Rc<Module>, PluginInfo)> {
    let mut out = Vec::new();
    for b in find_bundles(&vst3_dirs()) {
        match Module::load(&b) {
            Ok(m) => {
                let m = Rc::new(m);
                out.extend(m.plugins().into_iter().map(|p| (Rc::clone(&m), p)));
            }
            Err(e) => eprintln!("skipped: {e}"),
        }
    }
    assert!(!out.is_empty(), "no VST3 plug-ins installed");
    out
}

/// Runs `blocks` blocks of a 110 Hz sine; returns (all output finite, Rust allocations in `process`).
fn run(p: &mut Processor, blocks: usize) -> (bool, u64) {
    let (mut left, mut right, mut sine) = ([0f32; BLOCK], [0f32; BLOCK], [0f32; BLOCK]);
    let (mut finite, mut allocations) = (true, 0);
    for b in 0..blocks {
        for (i, s) in sine.iter_mut().enumerate() {
            let t = (b * BLOCK + i) as f64 / RATE;
            *s = (0.25 * (2.0 * std::f64::consts::PI * 110.0 * t).sin()) as f32;
        }
        allocations += rust_allocations(|| {
            p.process(&[&sine], &mut [&mut left, &mut right]).unwrap();
        });
        finite &= left.iter().chain(&right).all(|s| s.is_finite());
        std::thread::sleep(Duration::from_secs_f64(BLOCK as f64 / RATE)); // paced like a device
    }
    (finite, allocations)
}

/// A parameter for the state check: automatable, not bypass, not read-only, continuous.
fn continuous(p: &Plugin) -> Option<(ParamId, f64)> {
    p.params().into_iter().find_map(|(id, steps, flags, default)| {
        (flags & kCanAutomate != 0 && flags & (kIsBypass | kIsReadOnly) == 0 && steps == 0).then_some((id, default))
    })
}

#[test]
#[ignore = "needs installed VST3 plug-ins"]
fn every_installed_effect_processes_shows_its_editor_and_restores_its_state() {
    let (mut misses, mut round_trips) = (Vec::new(), 0);
    for (module, info) in installed() {
        let t = Instant::now();
        let mut a = Plugin::new(Rc::clone(&module), info.class).unwrap();
        let mut proc_a = a.activate(RATE, BLOCK).unwrap();
        eprintln!("{}: made and activated in {} ms", info.name, t.elapsed().as_millis());
        let change = continuous(&a).map(|(id, def)| {
            a.set_param(id, if def < 0.5 { 0.83 } else { 0.17 });
            id
        });

        // The audio thread runs while this (UI) thread shows the editor: VST3's two-thread model. On the Mac the
        // editor needs the main thread, which libtest never gives: pf-engine's process test
        // `editors_open_in_the_engine_process_for_a_vst3_and_an_audio_unit` opens them there.
        let editor = std::thread::scope(|s| {
            let audio = s.spawn(|| run(&mut proc_a, 375)); // 1 s
            #[cfg(windows)]
            let editor = {
                let editor = a.open_editor(&format!("pf-plugins test: {}", info.name));
                pump(Duration::from_millis(1500));
                let size = editor.as_ref().ok().and_then(|()| a.editor_size());
                a.close_editor();
                editor.map(|()| size)
            };
            #[cfg(not(windows))]
            let editor: Result<Option<(i32, i32)>, crate::Error> = Ok(None);
            let (finite, allocations) = audio.join().unwrap();
            assert!(finite, "{}: non-finite output", info.name);
            assert_eq!(allocations, 0, "{}: our process code allocated", info.name);
            editor
        });
        eprintln!(
            "  editor {editor:?}; plug-in heap allocations in process: {}",
            proc_a.plugin_allocations()
        );
        assert_eq!(
            proc_a.silenced_blocks(),
            0,
            "{}: blocks failed or weren't finite",
            info.name
        );
        #[cfg(windows)]
        assert!(
            matches!(editor, Ok(Some((w, h))) if w > 0 && h > 0),
            "{}: editor {editor:?}",
            info.name
        );

        // Save, restore into a fresh instance, and compare.
        let saved = a.state().unwrap();
        let mut b = Plugin::new(Rc::clone(&module), info.class).unwrap();
        let fresh = b.state().unwrap();
        b.set_state(&saved).unwrap();
        let mut proc_b = b.activate(RATE, BLOCK).unwrap();
        assert!(run(&mut proc_b, 20).0, "{}: restored instance output", info.name);
        // The round trip is the plug-in's side too: some save per-instance data (Toontrack Audio Sender numbers its
        // instances) or leave a change out (Archetype Gojira X, unlicensed). Each miss is listed; the host passes
        // when at least one plug-in round-trips.
        let why_not = if b.state().unwrap().component != saved.component {
            Some("restored state differs")
        } else if change.is_some_and(|_| fresh.component == saved.component) {
            Some("the change didn't reach the state")
        } else if change.is_some_and(|id| (b.param(id) - a.param(id)).abs() >= 1e-6) {
            Some("parameter not restored")
        } else {
            None
        };
        match why_not {
            Some(why) => {
                eprintln!("  state round trip: {why}");
                misses.push(format!("{}: {why}", info.name));
            }
            // only a plug-in whose state carried a change proves the restore
            None if change.is_some() => round_trips += 1,
            None => {}
        }
        // Processors go first, as the engine drops them (ADR-032); then the instances, then the module.
        drop((proc_a, proc_b));
        drop((a, b));
    }
    eprintln!("state round trips: {round_trips}; plug-in misses: {misses:?}");
    assert!(round_trips > 0, "no plug-in's state round-tripped: {misses:?}");
}

/// Windows only: the spike's case is BYOD there; no plug-in on the Mac test machine snaps (all read back as set).
#[cfg(windows)]
#[test]
#[ignore = "needs installed VST3 plug-ins"]
fn stepped_parameters_snap_once_processed_so_the_ui_reads_them_back() {
    let mut snapped = Vec::new();
    for (module, info) in installed() {
        let mut p = Plugin::new(module, info.class).unwrap();
        let stepped = p
            .params()
            .into_iter()
            .find(|&(_, steps, flags, _)| steps > 1 && flags & kIsReadOnly == 0);
        let Some((id, steps, _, _)) = stepped else { continue };
        p.set_param(id, 0.83);
        let mut processor = p.activate(RATE, BLOCK).unwrap();
        std::thread::scope(|s| {
            let audio = s.spawn(|| run(&mut processor, 40));
            #[cfg(windows)]
            pump(Duration::from_millis(500)); // JUCE tells its controller on the message thread
            audio.join().unwrap();
        });
        let got = p.param(id);
        eprintln!(
            "{}: parameter {} ({steps} steps) set 0.83, reads back {got:.4}",
            info.name, id.0
        );
        let on_step = ((got * f64::from(steps)).round() / f64::from(steps) - got).abs() < 1e-6;
        if on_step && (got - 0.83).abs() > 1e-6 {
            snapped.push(info.name.clone());
        }
        drop(processor);
    }
    // The spike's case (BYOD's Oversampling: 0.83 -> 0.75) is why the slot UI shows `param`, not what it set.
    assert!(!snapped.is_empty(), "no installed plug-in snapped a stepped parameter");
}

/// Quieter than this is noise, not a note (−80 dBFS).
const HEARD: f32 = 1e-4;

/// Runs `blocks` blocks with nothing in and `before` each; the output's peak. `paced`: like a device.
fn listen(p: &mut Processor, blocks: usize, paced: bool, mut before: impl FnMut(&mut Processor, usize)) -> f32 {
    let (mut left, mut right, mut peak) = ([0f32; BLOCK], [0f32; BLOCK], 0f32);
    for block in 0..blocks {
        before(p, block);
        let allocations = rust_allocations(|| p.process(&[], &mut [&mut left, &mut right]).unwrap());
        assert_eq!(allocations, 0, "our process code allocated");
        peak = left.iter().chain(&right).fold(peak, |m, s| m.max(s.abs()));
        if paced {
            let block = Duration::from_secs_f64(BLOCK as f64 / RATE);
            #[cfg(windows)]
            pump(block); // a library may load on the UI thread's messages
            #[cfg(not(windows))]
            std::thread::sleep(block);
        }
    }
    peak
}

/// Each installed instrument plays keys 28 to 60 into memory (drums start at 36), after a few seconds to load its
/// library; one that stays silent is listed, never counted as played. Each effect without a note input says so.
#[test]
#[ignore = "needs installed VST3 plug-ins"]
fn every_installed_instrument_plays_a_note() {
    let (mut played, mut silent) = (0, Vec::new());
    for (module, info) in installed() {
        let is_instrument = info.is_instrument();
        let mut plugin = match Plugin::new(module, info.class) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("skipped: {e}");
                continue;
            }
        };
        if let Err(e) = plugin.play_notes() {
            assert!(!is_instrument, "{}: {e}", info.name);
            assert_eq!(e.to_string(), "the plug-in has no note input");
            continue;
        }
        if !is_instrument {
            continue; // an effect that takes notes too
        }
        plugin.offline();
        let mut p = plugin.activate(RATE, BLOCK).unwrap();
        listen(&mut p, 1_500, true, |_, _| {}); // 4 s
        let mut peak = 0f32;
        for key in (28..=60).step_by(2) {
            let loud = listen(&mut p, 100, false, |p, block| match block {
                0 => p.note(5, key, 100),
                80 => p.all_notes_off(),
                _ => {}
            });
            eprintln!("  key {key}: {loud:e}");
            peak = peak.max(loud);
        }
        if peak <= HEARD {
            let why = if cfg!(target_os = "macos") {
                "no main loop on a Mac"
            } else {
                "it may need a library or a sound chosen in its window"
            };
            eprintln!("{}: silent here: {why}", info.name);
            silent.push(info.name);
            continue;
        }
        listen(&mut p, 1_500, false, |_, _| {});
        let later = listen(&mut p, 100, false, |_, _| {});
        eprintln!("{}: {peak:e} while it plays, {later:e} long after", info.name);
        assert!(later < peak, "{} hangs", info.name);
        played += 1;
    }
    eprintln!("{played} instruments played; silent: {silent:?}");
    assert!(played > 0 || silent.is_empty(), "no instrument was heard: {silent:?}");
}
