//! A track group's rack: jam strips into a bus, and the strip that sums it.

use super::*;

/// Channel `c` of five holds `LEVEL[c]`.
const LEVEL: [f32; 5] = [0.1, 0.2, 0.05, 0.01, 0.02];

fn input() -> Vec<f32> {
    LEVEL.iter().flat_map(|&x| [x; N]).collect()
}

fn jam(c: u16) -> Strip {
    Strip::new(InputRoute::Mono(c), listening()).on_jam_track()
}

/// Members on channels 0 and 1, the bus (its own audio on 2, halved), a track outside it (3) and a voice strip (4),
/// which friends hear.
fn grouped() -> Vec<Strip> {
    let voice = Mix {
        send: true,
        ..listening()
    };
    vec![
        jam(0).into_bus(3),
        jam(1).into_bus(3),
        jam(3),
        jam(2).summing(3).with_insert(0, gain(0.5)),
        Strip::new(InputRoute::Mono(4), voice),
    ]
}

/// The output and the call bus of `blocks` blocks.
fn heard(engine: &mut Engine, c: &mut Controller, blocks: usize) -> (Vec<f32>, Vec<f32>) {
    let out = (0..blocks).flat_map(|_| block(engine, &mut input(), 5)).collect();
    (out, call_left(c))
}

fn settled(out: &[f32], want: f32) {
    let got = out[out.len() - 1];
    assert!((got - want).abs() < 1e-6, "{got}, not {want}");
}

#[test]
fn members_and_the_buss_own_audio_go_through_its_rack_and_the_rest_past_it() {
    let (mut engine, mut c) = engine_with(grouped());
    let (out, call) = heard(&mut engine, &mut c, 40);
    settled(&out, 0.5 * (0.1 + 0.2 + 0.05) + 0.01 + 0.02);
    // friends get the voice strip as they do without any of it
    let mix = Mix {
        send: true,
        ..listening()
    };
    let (mut alone, mut rc) = engine_with(vec![Strip::new(InputRoute::Mono(4), mix)]);
    assert_eq!(call, heard(&mut alone, &mut rc, 40).1);
}

#[test]
fn a_bus_nobody_sums_changes_no_sample() {
    let strips = |into: bool| {
        let member = |c: u16| {
            let s = jam(c).with_insert(0, gain(0.7));
            if into { s.into_bus(3) } else { s }
        };
        vec![member(0), member(1), Strip::new(InputRoute::Mono(4), listening())]
    };
    let (mut with, mut c) = engine_with(strips(true));
    let (mut without, mut rc) = engine_with(strips(false));
    assert_eq!(heard(&mut with, &mut c, 40), heard(&mut without, &mut rc, 40));
}

#[test]
fn a_member_that_leaves_and_a_bus_strip_that_goes_take_effect_in_one_swap() {
    let (mut engine, mut c) = engine_with(grouped());
    heard(&mut engine, &mut c, 40);
    let swap = |c: &mut Controller, strips: Vec<Strip>| {
        send(c, Command::Graph(Box::new(Graph::try_new(strips).unwrap())));
    };
    let carried = |strips: Vec<Strip>| {
        let carried = strips.into_iter().enumerate();
        carried.map(|(i, s)| s.carrying(StripIndex(i))).collect::<Vec<_>>()
    };
    // the first member leaves
    let mut left = grouped();
    left[0] = jam(0);
    swap(&mut c, carried(left));
    settled(&heard(&mut engine, &mut c, 4).0, 0.125 + 0.1 + 0.01 + 0.02);
    // the group's rack goes: the members are heard as they are, at once
    let mut gone = grouped();
    gone.remove(3);
    swap(&mut c, gone);
    let out = heard(&mut engine, &mut c, 40).0;
    settled(&out, 0.1 + 0.2 + 0.01 + 0.02);
}

#[test]
fn a_second_strip_on_a_bus_plays_nothing() {
    let mut strips = grouped();
    strips.push(jam(2).summing(3));
    let (mut engine, mut c) = engine_with(strips);
    settled(
        &heard(&mut engine, &mut c, 40).0,
        0.5 * (0.1 + 0.2 + 0.05) + 0.01 + 0.02,
    );
}

#[test]
fn a_graphs_tags_arrive_with_it() {
    let (mut engine, mut c) = Engine::new();
    let graph = |id| Box::new(Graph::try_new(Vec::new()).unwrap().tagged([id; crate::MAX_STRIPS]));
    send(&mut c, Command::Graph(graph(7)));
    assert_eq!(engine.begin_block()[0], 7);
    // one sent after the block began waits for the next, and its audio with it
    send(&mut c, Command::Graph(graph(8)));
    block(&mut engine, &mut input(), 5);
    assert_eq!(engine.begin_block()[0], 8);
}
