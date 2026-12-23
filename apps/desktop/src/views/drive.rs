//! `--smoke`'s input steps (a build with `--features smoke`, test copies only): tap, drag, scroll, type and press keys
//! in our own windows through GPUI's event dispatch, wait for things, and save pictures. Nothing goes through the OS's
//! input, so it can't touch the mouse or another app, and it needs no permission.
//!
//! A target is named by its accessible label, read from the window's accessibility tree (element ids aren't in it).
//! The tree's bounds aren't clipped, so what a scroll area hides is told by its node (`widgets::scroll`), and what
//! other clips hide by the target's painted faces.
//! shortcut: a target that paints no face, under an overlay with nothing in the tree, or cut off by a clip that isn't
//! a scroll area, goes unnoticed.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use accesskit::{Node, NodeId, TreeUpdate};
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, OperatingSystem, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent,
    ScrollSource, TouchPhase, Window, point, px,
};
use serde_json::Value;

use gpui::{ScaledPixels, Size};

use super::Shell;
use super::jam::popout::JamWindow;
use crate::widgets::SCROLLS;
use crate::widgets::motion::HELD;

thread_local! {
    /// Every (window, label) seen in this run, (window, "") for the window: `gone` means something was there.
    static SEEN: RefCell<HashSet<(String, String)>> = RefCell::default();
}

fn seen(st: &Value, label: &str) -> bool {
    SEEN.with_borrow(|s| s.contains(&(window_name(st), label.to_owned())))
}

fn window_name(st: &Value) -> String {
    st["window"].as_str().unwrap_or("main").to_lowercase()
}

/// How long a step waits for its target, unless it says (`for`, ms).
const PATIENCE: u64 = 3000;

/// What a step needs of its target.
#[derive(Clone, Copy, PartialEq)]
enum Need {
    /// On screen, enabled and on top: it's about to get input.
    Input,
    /// On screen and on top, whatever its state: where a drag ends.
    Visible,
    /// There, whatever its state.
    There,
    Disabled,
    Gone,
}

pub(super) async fn run(st: &Value, cx: &mut AsyncApp) -> Result<(), String> {
    let mods = modifiers(st["mods"].as_str().unwrap_or_default())?;
    match st["do"].as_str().unwrap_or_default() {
        "tap" => {
            let (win, at) = find(st, Need::Input, cx).await?;
            let button = match st["button"].as_str() {
                Some("right") => MouseButton::Right,
                _ => MouseButton::Left,
            };
            send(win, mouse_move(at, None, mods), cx)?;
            for n in 1..=usize::try_from(st["count"].as_u64().unwrap_or(1)).unwrap_or(1) {
                send(win, mouse_down(at, button, mods, n), cx)?;
                send(win, mouse_up(at, button, mods, n), cx)?;
            }
        }
        // {"do":"resize","to":[800,700]}: the window's size, for a narrow one
        "resize" => {
            let to = pair(&st["to"]).ok_or("resize needs `to`: [w, h]")?;
            window(st, cx)?
                .update(cx, |_, w, _| w.resize(gpui::size(to.x, to.y)))
                .map_err(|e| e.to_string())?;
        }
        "hover" => {
            let (win, at) = find(st, Need::Input, cx).await?;
            send(win, mouse_move(at, None, mods), cx)?;
        }
        "drag" => drag(st, mods, cx).await?,
        "scroll" => {
            let (win, at) = find(st, Need::Input, cx).await?;
            let by = pair(&st["by"]).ok_or("scroll needs `by`: [x, y]")?;
            send(win, mouse_move(at, None, mods), cx)?;
            let wheel = ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(by),
                modifiers: mods,
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::default(),
            };
            send(win, PlatformInput::Scroll(wheel), cx)?;
        }
        "type" => {
            let win = window(st, cx)?;
            for c in st["text"].as_str().ok_or("type needs `text`")?.chars() {
                let key = if c == ' ' { "space".into() } else { c.to_string() };
                let stroke = Keystroke {
                    modifiers: Modifiers::default(),
                    key,
                    key_char: Some(c.to_string()),
                };
                if !keystroke(win, stroke, cx)? {
                    return Err(format!("nothing took \"{c}\": tap a field first"));
                }
            }
        }
        "key" => {
            let win = window(st, cx)?;
            let key = st["key"]
                .as_str()
                .ok_or("key needs `key`, like \"enter\" or \"cmd-z\"")?;
            let stroke = Keystroke::parse_with_os(key, OperatingSystem::Mac).map_err(|e| e.to_string())?;
            // `ignored`: a key that is meant to do nothing (or whose listener doesn't claim it)
            if !keystroke(win, stroke, cx)? && st["ignored"].as_bool() != Some(true) {
                return Err(format!("nothing took {key} (`ignored: true` if that's meant)"));
            }
        }
        "wait" => {
            let need = if st["gone"].as_bool() == Some(true) {
                Need::Gone
            } else if st["disabled"].as_bool() == Some(true) {
                Need::Disabled
            } else {
                Need::There
            };
            // a window that closed is gone with all it held
            if !(need == Need::Gone && window(st, cx).is_err() && seen(st, "")) {
                find(st, need, cx).await?;
            }
        }
        "shot" => shot(st, cx).await?,
        // holds the motion clock before the step that starts the motion, so `frames` counts from its start
        "hold" => hold(cx),
        "frames" => motion_frames(st, cx).await?,
        "fx" => fx(st, cx).await?,
        // a share with no media peer: {"who":"Robin"} (none: yours), {"watch":false}: its Watch card
        "share" => window(st, cx)?
            .downcast::<Shell>()
            .ok_or("shares show in the main window")?
            .update(cx, |s, _, cx| {
                s.test_share(st["who"].as_str(), st["watch"].as_bool().unwrap_or(true), cx)
            })
            .map_err(|e| e.to_string())??,
        // speaking lights with no media: {"who":["Jo"]} ([] puts them out)
        "speak" => window(st, cx)?
            .downcast::<Shell>()
            .ok_or("the call shows in the main window")?
            .update(cx, |s, _, cx| {
                let who = st["who"].as_array().into_iter().flatten();
                s.test_speak(&who.filter_map(Value::as_str).collect::<Vec<_>>(), cx);
            })
            .map_err(|e| e.to_string())?,
        other => return Err(format!("unknown step {other}")),
    }
    pause(cx, 100).await; // let what it set off land before the next step
    Ok(())
}

async fn drag(st: &Value, mods: Modifiers, cx: &mut AsyncApp) -> Result<(), String> {
    let (win, from) = find(st, Need::Input, cx).await?;
    // to another target in the same window, or `by` so many pixels
    let to = if st["to"].is_object() {
        let mut to = st["to"].clone();
        to["window"] = st["window"].clone();
        find(&to, Need::Visible, cx).await?.1
    } else {
        let to = from + pair(&st["by"]).ok_or("drag needs `to` or `by`")?;
        let view = cx
            .update_window(win, |_, w, _| w.viewport_size())
            .map_err(|e| e.to_string())?;
        if outside(to, view) {
            return Err("the drag ends outside the window".into());
        }
        to
    };
    send(win, mouse_move(from, None, mods), cx)?;
    send(win, mouse_down(from, MouseButton::Left, mods, 1), cx)?;
    for k in 1..=8_u8 {
        let t = f32::from(k) / 8.;
        let at = from + point((to.x - from.x) * t, (to.y - from.y) * t);
        send(win, mouse_move(at, Some(MouseButton::Left), mods), cx)?;
        pause(cx, 30).await;
    }
    // `hold`: the button stays down, for a picture of the drag
    if st["hold"].as_bool() == Some(true) {
        return Ok(());
    }
    send(win, mouse_up(to, MouseButton::Left, mods, 1), cx)
}

async fn shot(st: &Value, cx: &mut AsyncApp) -> Result<(), String> {
    let path = st["path"].as_str().ok_or("shot needs `path`")?;
    let win = window(st, cx)?;
    pause(cx, 100).await;
    save(win, path, cx)
}

fn save(win: AnyWindowHandle, path: &str, cx: &mut AsyncApp) -> Result<(), String> {
    let image = cx
        .update_window(win, |_, window, cx| {
            window.refresh(); // cached views too: the motion clock may have moved
            window.draw(cx).clear(cx);
            window.render_to_image()
        })
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("no picture: {e}"))?;
    let size = image.size();
    #[allow(clippy::cast_sign_loss)] // a picture's size
    let (w, h) = (size.width.0 as u32, size.height.0 as u32);
    let mut rgba = image::RgbaImage::from_raw(w, h, image.into_bytes()).ok_or("an odd picture")?;
    rgba.pixels_mut().for_each(|p| p.0.swap(0, 2));
    rgba.save(path).map_err(|e| format!("{path}: {e}"))
}

/// Holds the motion clock where it is (a `frames` step's `at` counts from here).
pub(super) fn hold(cx: &mut AsyncApp) {
    if HELD.get().is_none() {
        HELD.set(Some(cx.background_executor().now()));
    }
}

/// Pictures of the motion the step before set off, at each `at` ms of the held clock (`{path}-{ms}.png`), display or
/// no display. Then the clock runs again, and a second later it says how many frames the window still asks for.
async fn motion_frames(st: &Value, cx: &mut AsyncApp) -> Result<(), String> {
    let path = st["path"].as_str().ok_or("frames needs `path`")?;
    let at = st["at"].as_array().ok_or("frames needs `at`: [ms, ..]")?;
    let win = window(st, cx)?;
    hold(cx);
    let from = HELD.get().ok_or("no clock")?;
    for ms in at.iter().filter_map(Value::as_u64) {
        HELD.set(Some(from + Duration::from_millis(ms)));
        save(win, &format!("{path}-{ms}.png"), cx)?;
    }
    HELD.set(None);
    pause(cx, 1000).await;
    let asked = cx
        .update_window(win, |_, window, cx| {
            // the first draw settles what was due, the second is what it asks for when nothing is
            for _ in 0..2 {
                window.simulate_next_frame(cx);
                window.refresh();
                window.draw(cx).clear(cx);
            }
            window.simulate_next_frame(cx)
        })
        .map_err(|e| e.to_string())?;
    eprintln!("smoke: {path}: {asked} frames asked for 1 s after");
    Ok(())
}

/// The chat effects held at a moment (`effects/stage.rs`); `each` is a list of them, each saved to its `path` at once
/// (no waits between: macOS slows a hidden app's timers).
async fn fx(st: &Value, cx: &mut AsyncApp) -> Result<(), String> {
    let win = window(st, cx)?
        .downcast::<Shell>()
        .ok_or("effects play in the main window")?;
    for one in st["each"].as_array().map_or_else(|| vec![st], |a| a.iter().collect()) {
        win.update(cx, |shell, _, cx| {
            shell.notify_ui.fx.stage(one);
            cx.notify();
        })
        .map_err(|e| e.to_string())?;
        if let Some(path) = one["path"].as_str() {
            save(win.into(), path, cx)?;
        }
        if let Some(secs) = one["bench"].as_f64() {
            bench(win, secs, cx)?;
        }
        if let Some(secs) = one["frames"].as_f64() {
            frames(win, secs, cx).await?;
        }
    }
    Ok(())
}

/// `bench` seconds of the staged effects at 60 a second, each frame drawn whole (the app's render, layout and paint),
/// then ten read back from the GPU: what they cost, printed. A hidden window shows no frames of its own.
fn bench(win: gpui::WindowHandle<Shell>, secs: f64, cx: &mut AsyncApp) -> Result<(), String> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few hundred frames
    let frames = (secs * 60.0) as u16;
    let (mut drawn, mut read) = (Vec::new(), Vec::new());
    for i in 0..frames {
        cx.update_window(win.into(), |root, window, cx| {
            if let Ok(shell) = root.downcast::<Shell>() {
                shell.update(cx, |s, _| s.notify_ui.fx.seek(f32::from(i) / 60.0));
            }
            window.refresh();
            let t = Instant::now();
            window.draw(cx).clear(cx);
            drawn.push(t.elapsed().as_secs_f32() * 1000.0);
            if i % (frames / 10).max(1) == 0 {
                let t = Instant::now();
                if window.render_to_image().is_ok() {
                    read.push(t.elapsed().as_secs_f32() * 1000.0);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    }
    for (name, v) in [("frame", &mut drawn), ("gpu and read back", &mut read)] {
        v.sort_by(f32::total_cmp);
        let at = |q: usize| v.get(v.len().saturating_sub(1) * q / 100).copied().unwrap_or_default();
        eprintln!(
            "fx bench: {name} median {:.2} p95 {:.2} max {:.2} ms ({})",
            at(50),
            at(95),
            at(100),
            v.len()
        );
    }
    Ok(())
}

/// What the window showed of the effects playing live over `secs` (an entry with no `at_s`): the time between one
/// frame and the next, and what making each frame's pictures cost, printed.
async fn frames(win: gpui::WindowHandle<Shell>, secs: f64, cx: &mut AsyncApp) -> Result<(), String> {
    win.update(cx, |s, _, _| s.notify_ui.fx.frames.clear())
        .map_err(|e| e.to_string())?;
    cx.background_executor().timer(Duration::from_secs_f64(secs)).await;
    let got = win
        .update(cx, |s, _, _| std::mem::take(&mut s.notify_ui.fx.frames))
        .map_err(|e| e.to_string())?;
    let mut gaps: Vec<f32> = (got.windows(2))
        .map(|w| (w[1].0 - w[0].0).as_secs_f32() * 1000.0)
        .collect();
    let long = gaps.iter().filter(|g| **g > 25.0).count();
    let mut made: Vec<f32> = got.iter().map(|f| f.1).collect();
    for (name, v) in [("between frames", &mut gaps), ("making pictures", &mut made)] {
        v.sort_by(f32::total_cmp);
        let at = |q: usize| v.get(v.len().saturating_sub(1) * q / 100).copied().unwrap_or_default();
        eprintln!(
            "fx frames: {name} median {:.1} p95 {:.1} max {:.1} ms ({})",
            at(50),
            at(95),
            at(100),
            v.len()
        );
    }
    eprintln!("fx frames: {long} over 25 ms");
    Ok(())
}

async fn pause(cx: &AsyncApp, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// The window a step means: `main` (the default), `song` (the popped-out one, whatever its title), else the first
/// whose title holds the word (`mixer`, a sharer's name).
fn window(st: &Value, cx: &mut AsyncApp) -> Result<AnyWindowHandle, String> {
    let want = st["window"].as_str().unwrap_or("main").to_lowercase();
    let mut titles = Vec::new();
    for h in cx.update(|cx: &mut App| cx.windows()) {
        if want == "main" {
            if h.downcast::<Shell>().is_some() {
                return Ok(h);
            }
            continue;
        }
        let Ok(title) = cx.update_window(h, |_, w, _| w.window_title()) else {
            continue;
        };
        // a popped-out song by what it is: its title is the song's
        if title.to_lowercase().contains(&want) || (want == "song" && h.downcast::<JamWindow>().is_some()) {
            return Ok(h);
        }
        titles.push(title);
    }
    Err(format!("no window \"{want}\" (there are: {})", titles.join(", ")))
}

/// Waits until the step's `label` (its `nth`, from 0, when several have it) meets `need`, and returns where to put
/// the pointer: its middle, or `offset` [x, y] from its top left.
async fn find(st: &Value, need: Need, cx: &mut AsyncApp) -> Result<(AnyWindowHandle, Point<Pixels>), String> {
    let label = st["label"].as_str().ok_or("needs `label`")?;
    let until = Instant::now() + Duration::from_millis(st["for"].as_u64().unwrap_or(PATIENCE));
    loop {
        let found = match window(st, cx) {
            Ok(win) => cx
                .update_window(win, |_, window, cx| look(st, label, need, window, cx))
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .map(|at| (win, at)),
            Err(e) => Err(e),
        };
        if found.is_ok() || Instant::now() >= until {
            return found;
        }
        pause(cx, 100).await;
    }
}

/// The accessibility tree is built only for an assistive app: ask as one would.
fn ask_for_tree(window: &Window) {
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        pf_mac::activate_accessibility();
    }
    #[cfg(windows)]
    if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window)
        && let raw_window_handle::RawWindowHandle::Win32(h) = handle.as_raw()
    {
        pf_win::activate_accessibility(h.hwnd.get());
    }
}

fn look(st: &Value, label: &str, need: Need, window: &mut Window, cx: &mut App) -> Result<Point<Pixels>, String> {
    // then draw (the first draw only turns it on)
    ask_for_tree(window);
    window.draw(cx).clear(cx);
    window.draw(cx).clear(cx);
    let tree = window
        .last_a11y_tree_update()
        .ok_or("no accessibility tree (input steps find their targets only on macOS and Windows so far)")?;
    let (nodes, parents) = index(tree);
    // as they're drawn (the tree's own list is in no useful order), so `nth` counts the way the eye does
    let mut order = Vec::new();
    if let Some(t) = &tree.tree {
        walk(t.root, &nodes, &mut order);
    }
    SEEN.with_borrow_mut(|s| {
        let labels = order.iter().filter_map(|id| nodes[id].label());
        s.extend(labels.chain([""]).map(|l| (window_name(st), l.to_owned())));
    });
    let matching: Vec<NodeId> = (order.iter().copied())
        .filter(|id| nodes[id].label() == Some(label))
        .collect();
    let nth = st["nth"].as_u64();
    if need == Need::Gone {
        return match (matching.is_empty(), seen(st, label)) {
            (true, true) => Ok(Point::default()),
            (true, false) => Err(format!("\"{label}\" was never seen in this run, so it can't have gone")),
            (false, _) => Err(format!("\"{label}\" is still there")),
        };
    }
    let id = match (matching.as_slice(), nth) {
        ([], _) => {
            let labels: Vec<&str> = order.iter().filter_map(|id| nodes[id].label()).collect();
            return Err(format!("\"{label}\" not found. There are: {}", labels.join(" | ")));
        }
        ([id], None) => *id,
        (all, Some(n)) => *all
            .get(usize::try_from(n).unwrap_or(usize::MAX))
            .ok_or_else(|| format!("only {} \"{label}\"", all.len()))?,
        (all, None) => return Err(format!("{} elements are \"{label}\": add `nth`", all.len())),
    };
    // what a wait may also ask of it
    if let Some(want) = st["value"].as_str() {
        let is = (nodes[&id].value().map(str::to_owned)).or_else(|| nodes[&id].numeric_value().map(|n| n.to_string()));
        if is.as_deref() != Some(want) {
            return Err(format!("\"{label}\" reads {is:?}, not \"{want}\""));
        }
    }
    if let Some(on) = st["on"].as_bool() {
        let is = nodes[&id]
            .toggled()
            .map(|t| t == accesskit::Toggled::True)
            .or(nodes[&id].is_selected());
        if is != Some(on) {
            return Err(format!("\"{label}\" is on: {is:?}, not {on}"));
        }
    }
    let disabled = std::iter::successors(Some(id), |i| parents.get(i).copied()).any(|i| nodes[&i].is_disabled());
    match need {
        Need::Disabled if !disabled => return Err(format!("\"{label}\" is not disabled")),
        Need::Input if disabled => return Err(format!("\"{label}\" is disabled")),
        _ => {}
    }
    let scale = f64::from(window.scale_factor());
    let b = nodes[&id].bounds().ok_or_else(|| format!("\"{label}\" has no place"))?;
    #[allow(clippy::cast_possible_truncation)] // screen pixels
    let logical = |v: f64| px((v / scale) as f32);
    let origin = point(logical(b.x0), logical(b.y0));
    let at = match pair(&st["offset"]) {
        Some(o) => origin + o,
        None => point(logical(f64::midpoint(b.x0, b.x1)), logical(f64::midpoint(b.y0, b.y1))),
    };
    if matches!(need, Need::Input | Need::Visible) {
        if outside(at, window.viewport_size()) {
            return Err(format!(
                "\"{label}\" is outside the window: scroll to it, or make the window bigger"
            ));
        }
        let (x, y) = (f64::from(f32::from(at.x)) * scale, f64::from(f32::from(at.y)) * scale);
        let hidden = std::iter::successors(parents.get(&id).copied(), |i| parents.get(i).copied())
            .any(|i| hides(nodes[&i], x, y));
        if hidden || clipped(window, b, x, y) {
            return Err(format!(
                "\"{label}\" is scrolled or clipped out of sight there: scroll to it"
            ));
        }
        let top = tree.tree.as_ref().and_then(|t| on_top(t.root, x, y, &nodes));
        let mine = |hit| std::iter::successors(Some(hit), |i| parents.get(i).copied()).any(|i| i == id);
        // a point beside the target (an `offset` past it) has nothing to be covered
        if let Some(hit) = top
            && !mine(hit)
            && b.contains(accesskit::Point::new(x, y))
        {
            let by = nodes[&hit].label().unwrap_or("something");
            return Err(format!("\"{label}\" is covered by \"{by}\""));
        }
        if painted_over(window, b, x, y) {
            return Err(format!("\"{label}\" is covered"));
        }
    }
    Ok(at)
}

type Nodes<'a> = HashMap<NodeId, &'a Node>;

fn index(tree: &TreeUpdate) -> (Nodes<'_>, HashMap<NodeId, NodeId>) {
    let nodes = tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let parents = (tree.nodes.iter())
        .flat_map(|(id, n)| n.children().iter().map(|c| (*c, *id)))
        .collect();
    (nodes, parents)
}

fn walk(id: NodeId, nodes: &Nodes<'_>, out: &mut Vec<NodeId>) {
    if let Some(node) = nodes.get(&id) {
        out.push(id);
        node.children().iter().for_each(|c| walk(*c, nodes, out));
    }
}

/// The deepest node at (x, y): what's drawn later is on top.
fn on_top(id: NodeId, x: f64, y: f64, nodes: &Nodes<'_>) -> Option<NodeId> {
    let node = nodes.get(&id)?;
    if hides(node, x, y) {
        return None;
    }
    (node.children().iter().rev())
        .find_map(|c| on_top(*c, x, y, nodes))
        .or_else(|| {
            node.bounds()
                .filter(|b| b.contains(accesskit::Point::new(x, y)))
                .map(|_| id)
        })
}

fn outside(at: Point<Pixels>, view: Size<Pixels>) -> bool {
    at.x < px(0.) || at.y < px(0.) || at.x >= view.width || at.y >= view.height
}

/// A scroll area that shows nothing at (x, y): what's inside it isn't there.
fn hides(node: &Node, x: f64, y: f64) -> bool {
    (node.role() == accesskit::Role::ScrollView || node.author_id() == Some(SCROLLS))
        && node.bounds().is_some_and(|b| !b.contains(accesskit::Point::new(x, y)))
}

fn edges(b: gpui::Bounds<ScaledPixels>) -> accesskit::Rect {
    let (x0, y0) = (f64::from(b.origin.x), f64::from(b.origin.y));
    accesskit::Rect::new(x0, y0, x0 + f64::from(b.size.width), y0 + f64::from(b.size.height))
}

fn within(r: accesskit::Rect, target: accesskit::Rect) -> bool {
    r.x0 >= target.x0 - 1. && r.y0 >= target.y0 - 1. && r.x1 <= target.x1 + 1. && r.y1 <= target.y1 + 1.
}

/// The target's faces that lie under (x, y) are all cut off before it. A face is drawn in pieces (an outline as four
/// strips), each with its own mask, so it's the box around them all that shows where the clip ends.
fn clipped(window: &Window, target: accesskit::Rect, x: f64, y: f64) -> bool {
    let at = accesskit::Point::new(x, y);
    let quads = window.painted_quads();
    let shown = (quads.iter())
        .filter(|q| within(edges(q.bounds), target) && edges(q.bounds).contains(at))
        .map(|q| edges(q.content_mask.bounds))
        .reduce(|a, b| a.union(b));
    shown.is_some_and(|m| !m.contains(at))
}

/// A face painted over the target after its own, reaching past it: an overlay with nothing in the tree there.
/// shortcut: a target that paints no face of its own is only checked against the tree.
fn painted_over(window: &Window, target: accesskit::Rect, x: f64, y: f64) -> bool {
    let quads = window.painted_quads();
    let own = quads.iter().filter(|q| {
        let r = edges(q.bounds);
        within(r, target) && r.width() >= target.width() - 2. && r.height() >= target.height() - 2.
    });
    let Some(own) = own.map(|q| q.order).max() else {
        return false;
    };
    quads.iter().any(|q| {
        let r = edges(q.bounds);
        q.order > own && !q.background.is_transparent() && r.contains(accesskit::Point::new(x, y)) && !within(r, target)
    })
}

fn pair(v: &Value) -> Option<Point<Pixels>> {
    #[allow(clippy::cast_possible_truncation)] // pixels
    let n = |i: usize| v.get(i).and_then(Value::as_f64).map(|n| px(n as f32));
    Some(point(n(0)?, n(1)?))
}

/// `cmd-shift` and the like.
fn modifiers(text: &str) -> Result<Modifiers, String> {
    let mut m = Modifiers::default();
    for word in text.split('-').filter(|w| !w.is_empty()) {
        match word {
            "cmd" => m.platform = true,
            "ctrl" => m.control = true,
            "alt" => m.alt = true,
            "shift" => m.shift = true,
            other => return Err(format!("unknown modifier {other}")),
        }
    }
    Ok(m)
}

fn mouse_move(position: Point<Pixels>, pressed_button: Option<MouseButton>, modifiers: Modifiers) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position,
        pressed_button,
        modifiers,
    })
}

fn mouse_down(position: Point<Pixels>, button: MouseButton, modifiers: Modifiers, count: usize) -> PlatformInput {
    PlatformInput::MouseDown(MouseDownEvent {
        button,
        position,
        modifiers,
        click_count: count,
        first_mouse: false,
    })
}

fn mouse_up(position: Point<Pixels>, button: MouseButton, modifiers: Modifiers, count: usize) -> PlatformInput {
    PlatformInput::MouseUp(MouseUpEvent {
        button,
        position,
        modifiers,
        click_count: count,
    })
}

/// One event into the window, then a draw, so the next one meets what it changed.
fn send(win: AnyWindowHandle, event: PlatformInput, cx: &mut AsyncApp) -> Result<(), String> {
    cx.update_window(win, |_, window, cx| {
        window.dispatch_event(event, cx);
        window.draw(cx).clear(cx);
    })
    .map_err(|e| e.to_string())
}

/// A key down and up, as a press: the text goes into the focused field. Whether anything took it.
fn keystroke(win: AnyWindowHandle, keystroke: Keystroke, cx: &mut AsyncApp) -> Result<bool, String> {
    cx.update_window(win, |_, window, cx| {
        window.draw(cx).clear(cx);
        let taken = window.dispatch_keystroke(keystroke.clone(), cx);
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        window.draw(cx).clear(cx);
        taken
    })
    .map_err(|e| e.to_string())
}
