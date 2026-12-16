//! Spike M0c, Mac half (#884). Throwaway. `m0c <ime|a11y|windows|drag|scroll>`:
//! each mode opens its window, drives itself, prints results and quits.
mod mac;
mod text_input;

use gpui::{
    AccessibleAction, App, AsyncApp, Bounds, Context, Entity, Focusable, Render, Role,
    SharedString, UniformListScrollHandle, Window, WindowBounds, WindowHandle, WindowOptions, div,
    point, prelude::*, px, rgb, size, uniform_list,
};
use gpui_platform::application;
use std::time::{Duration, Instant};
use text_input::TextInput;

const OUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/results");

fn opts(title: &str, x: f32, y: f32, w: f32, h: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(x), px(y)), size(px(w), px(h))))),
        titlebar: Some(gpui::TitlebarOptions { title: Some(SharedString::from(title.to_string())), ..Default::default() }),
        ..Default::default()
    }
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

fn shot(view: mac::Obj, name: &str) {
    mac::screenshot(view, &format!("{OUT}/{name}"));
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let mode = std::env::args().nth(1).unwrap_or_default();
    std::fs::create_dir_all(OUT).ok();
    application().run(move |cx: &mut App| {
        if std::env::var_os("M0C_NO_NAP").is_some() {
            // Real apps with live audio hold this too; leaked on purpose for the run.
            std::mem::forget(cx.background_executor().prevent_app_nap("m0c spike"));
        }
        text_input::bind_keys(cx);
        match mode.as_str() {
            "ime" => ime(cx),
            "a11y" => a11y(cx),
            "windows" => windows(cx),
            "drag" => drag(cx),
            "scroll" => scroll(cx, false),
            "scroll-auto" => scroll(cx, true),
            "idle" => {
                // Control: one window and a GPUI timer heartbeat, nothing else.
                cx.spawn(async move |cx| {
                    let _w = open(cx, opts("M0c idle", 40., 40., 300., 120.), |_, cx| cx.new(|_| Label("idle".into()))).await;
                    for s in 0..15 {
                        wait(cx, 1000).await;
                        eprintln!("idle heartbeat {s}s");
                    }
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
            _ => {
                eprintln!("usage: m0c <ime|a11y|windows|drag|scroll|scroll-auto>");
                cx.quit();
            }
        }
        cx.activate(true);
    });
}

/// Opens a window and hands back its handle and NSView once it has painted.
async fn open<V: Render + 'static>(
    cx: &mut AsyncApp,
    o: WindowOptions,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> (WindowHandle<V>, mac::Obj) {
    let h = cx.update(|cx| cx.open_window(o, build)).await.expect("open_window");
    wait(cx, 600).await;
    let view = h.update(cx, |_, w, _| mac::ns_view(w)).unwrap();
    (h, view)
}

// ---------- 1. IME ----------

struct ImeView {
    input: Entity<TextInput>,
}
impl Render for ImeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (content, marked) = self.input.read(cx).state();
        div()
            .size_full()
            .bg(rgb(0xaaaaaa))
            .flex()
            .flex_col()
            .child(self.input.clone())
            .child(div().p_2().text_size(px(14.)).child(format!("content={content:?} marked={marked:?}")))
    }
}

fn ime(cx: &mut App) {
    cx.spawn(async move |cx| {
        let (h, v) = open(cx, opts("M0c IME", 200., 200., 520., 160.), |_, cx| {
            cx.new(|cx| ImeView { input: cx.new(|cx| TextInput::new(cx)) })
        })
        .await;
        h.update(cx, |this, w, cx| w.focus(&this.input.focus_handle(cx), cx)).unwrap();
        wait(cx, 300).await;
        println!("0 {} gpui focused={}", mac::describe(v), h.update(cx, |this, w, cx| this.input.focus_handle(cx).is_focused(w)).unwrap());
        let state = |cx: &mut AsyncApp| h.update(cx, |this, _, cx| this.input.read(cx).state()).unwrap();

        // Kotoeri-style sequence for typing "nihongo", converting, committing.
        mac::set_marked(v, "にほんご", 4, 0);
        wait(cx, 300).await;
        println!("1 marked kana:   {}  | gpui {:?}", mac::ime_state(v), state(cx));
        shot(v, "ime-1-marked-kana.png");
        mac::set_marked(v, "日本語", 3, 0);
        wait(cx, 300).await;
        println!("2 converted:     {}  | gpui {:?}", mac::ime_state(v), state(cx));
        shot(v, "ime-2-marked-kanji.png");
        mac::insert(v, "日本語");
        wait(cx, 300).await;
        println!("3 committed:     {}  | gpui {:?}", mac::ime_state(v), state(cx));
        shot(v, "ime-3-committed.png");
        // The emoji & symbols picker commits with insertText:replacementRange: too.
        mac::insert(v, "😀");
        wait(cx, 300).await;
        println!("4 emoji insert:  {}  | gpui {:?}", mac::ime_state(v), state(cx));
        shot(v, "ime-4-emoji.png");

        // Ctrl+Cmd+Space through NSApp -> GPUI keybinding -> orderFrontCharacterPalette:
        mac::ctrl_cmd_space(v);
        wait(cx, 2000).await;
        let out = std::process::Command::new("swift")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/winlist.swift"))
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        println!("5 picker windows after ctrl-cmd-space: {:?}", out.trim());
        let (content, marked) = state(cx);
        let pass = content.as_ref() == "日本語😀" && marked.is_none();
        println!("IME RESULT: {}", if pass { "PASS" } else { "FAIL" });
        cx.update(|cx| cx.quit());
    })
    .detach();
}

// ---------- 2. Accessibility ----------

struct A11yView {
    muted: bool,
    volume: f64,
    selected: usize,
}
impl Render for A11yView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let this2 = this.clone();
        let this3 = this.clone();
        div()
            .size_full()
            .p_4()
            .gap_3()
            .flex()
            .flex_col()
            .bg(rgb(0x1e1e2e))
            .text_color(rgb(0xcdd6f4))
            .child(
                div()
                    .id("mute")
                    .focusable()
                    .tab_stop(true)
                    .role(Role::Button)
                    .aria_label(if self.muted { "Unmute" } else { "Mute" })
                    .px_3()
                    .py_1()
                    .w(px(120.))
                    .rounded_md()
                    .bg(rgb(0x89b4fa))
                    .text_color(rgb(0x1e1e2e))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.muted = !this.muted;
                        cx.notify();
                    }))
                    .child(if self.muted { "Unmute" } else { "Mute" }),
            )
            .child(
                div()
                    .id("volume")
                    .focusable()
                    .tab_stop(true)
                    .role(Role::Slider)
                    .aria_label("Volume")
                    .aria_numeric_value(self.volume)
                    .aria_min_numeric_value(0.)
                    .aria_max_numeric_value(100.)
                    .aria_numeric_value_step(5.)
                    .on_a11y_action(AccessibleAction::Increment, move |_, _, cx| {
                        this.update(cx, |t, cx| {
                            t.volume = (t.volume + 5.).min(100.);
                            cx.notify();
                        })
                        .ok();
                    })
                    .on_a11y_action(AccessibleAction::Decrement, move |_, _, cx| {
                        this2
                            .update(cx, |t, cx| {
                                t.volume = (t.volume - 5.).max(0.);
                                cx.notify();
                            })
                            .ok();
                    })
                    // Windows gap 1: SetValue. Registering it is what makes AXValue settable.
                    .on_a11y_action(AccessibleAction::SetValue, move |data, _, cx| {
                        if let Some(accesskit::ActionData::NumericValue(v)) = data {
                            let v = *v;
                            this3
                                .update(cx, |t, cx| {
                                    t.volume = v.clamp(0., 100.);
                                    cx.notify();
                                })
                                .ok();
                        }
                    })
                    .w(px(200.))
                    .h(px(12.))
                    .rounded_md()
                    .bg(rgb(0x585b70))
                    .child(div().h_full().rounded_md().bg(rgb(0xa6e3a1)).w(px(2. * self.volume as f32))),
            )
            .child(
                div()
                    .id("members")
                    .role(Role::List)
                    .aria_label("Members")
                    .aria_size_of_set(4)
                    .flex()
                    .flex_col()
                    .children(["Ana", "Ben", "Cleo", "Dev"].iter().enumerate().map(|(i, n)| {
                        let sel = self.selected;
                        div()
                            .id(("member", i))
                            .role(Role::ListItem)
                            .aria_label(SharedString::from(*n))
                            .aria_position_in_set(i + 1)
                            // Windows gap 2: selection. Selectable = has aria_selected + a click action.
                            .aria_selected(i == sel)
                            .on_click(cx.listener(move |t, _, _, cx| {
                                t.selected = i;
                                cx.notify();
                            }))
                            .child(*n)
                    })),
            )
            // Windows gap 3: a uniform_list with no roles at all.
            .child(
                uniform_list("plain-rows", 50, |range: std::ops::Range<usize>, _: &mut Window, _: &mut App| {
                    range.map(|ix| div().id(ix).h(px(16.)).child(format!("plain row {ix}"))).collect()
                })
                .h(px(48.)),
            )
    }
}

fn a11y(cx: &mut App) {
    cx.spawn(async move |cx| {
        let (h, v) = open(cx, opts("M0c Accessibility", 200., 200., 360., 340.), |_, cx| {
            cx.new(|_| A11yView { muted: false, volume: 50., selected: 0 })
        })
        .await;
        let mut t = Vec::new();
        println!("--- first AX read (activates AccessKit) ---");
        mac::ax_dump(mac::content_view(v), 0, &mut t);
        wait(cx, 500).await;
        println!("--- AX tree ---");
        t.clear();
        mac::ax_dump(mac::content_view(v), 0, &mut t);
        shot(v, "a11y.png");
        let find = |t: &[(String, mac::Obj)], needle: &str| t.iter().find(|(l, _)| l.contains(needle)).map(|x| x.1);
        let button = find(&t, "AXButton");
        let slider = find(&t, "AXSlider");
        let list = find(&t, "AXList");
        let items = t.iter().filter(|(l, _)| ["Ana", "Ben", "Cleo", "Dev"].iter().any(|n| l.contains(&format!("label={n}")) || l.contains(&format!("title={n}")))).count();
        println!("found button={} slider={} list={} list items with names={items}/4", button.is_some(), slider.is_some(), list.is_some());
        if let Some(b) = button {
            println!("AXPress on button -> {}", mac::ax_press(b));
        }
        if let Some(s) = slider {
            println!("slider value before: {}", mac::ax_value(s));
            println!("AXIncrement on slider -> {}", mac::ax_increment(s));
        }
        wait(cx, 500).await;
        let (muted, vol) = h.update(cx, |t, _, _| (t.muted, t.volume)).unwrap();
        println!("app state after AX actions: muted={muted} volume={vol}");
        println!("--- AX tree after actions ---");
        t.clear();
        mac::ax_dump(mac::content_view(v), 0, &mut t);
        let slider_after = find(&t, "AXSlider").map(mac::ax_value).unwrap_or_default();
        // The three gaps found on Windows, checked through the same AX entry points.
        if let Some(s) = find(&t, "AXSlider") {
            println!("GAP1 slider setAccessibilityValue: allowed={}", mac::ax_allows(s, c"setAccessibilityValue:"));
            mac::ax_set_value(s, 80.);
            wait(cx, 300).await;
            println!("GAP1 after setAccessibilityValue(80): app volume={}", h.update(cx, |t, _, _| t.volume).unwrap());
        }
        for (l, e) in t.iter().filter(|(l, _)| l.contains("title=Ana") || l.contains("title=Ben")) {
            println!("GAP2 {}: selected={} setAccessibilitySelected allowed={}", l.trim(), mac::ax_selected(*e), mac::ax_allows(*e, c"setAccessibilitySelected:"));
        }
        if let Some((_, ben)) = t.iter().find(|(l, _)| l.contains("title=Ben")) {
            mac::ax_set_selected(*ben);
            wait(cx, 300).await;
            println!("GAP2 after setAccessibilitySelected(Ben): app selected index={}", h.update(cx, |t, _, _| t.selected).unwrap());
        }
        if let Some(list) = find(&t, "AXList") {
            println!("GAP2 list setAccessibilitySelectedChildren allowed={}", mac::ax_allows(list, c"setAccessibilitySelectedChildren:"));
        }
        let plain = t.iter().filter(|(l, _)| l.contains("plain row")).count();
        println!("GAP3 role-less uniform_list: AX elements mentioning 'plain row' = {plain}");
        let pass = button.is_some() && slider.is_some() && list.is_some() && items == 4 && muted && vol == 55.;
        println!("slider value after: {slider_after}");
        println!("A11Y RESULT: {}", if pass { "PASS" } else { "FAIL/PARTIAL" });
        cx.update(|cx| cx.quit());
    })
    .detach();
}

// ---------- 3. Many windows ----------

struct Label(SharedString);
impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_2().bg(rgb(0x313244)).text_color(rgb(0xcdd6f4)).child(self.0.clone())
    }
}

fn rss_kb() -> u64 {
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0)
}

fn windows(cx: &mut App) {
    cx.spawn(async move |cx| {
        for s in 0.. {
            wait(cx, 1000).await;
            eprintln!("heartbeat {s}s");
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let (_main, _) = open(cx, opts("M0c main", 40., 40., 300., 120.), |_, cx| cx.new(|_| Label("main".into()))).await;
        const N: usize = 12;
        const CYCLES: usize = 30;
        let mut ok = true;
        let rss0 = rss_kb();
        println!("start: app active={} gpui windows={} ns(all,visible)={:?} rss={}KB", mac::app_active(), cx.update(|cx| cx.windows().len()), mac::app_window_count(), rss0);
        for c in 0..CYCLES {
            let t = Instant::now();
            let mut hs = Vec::new();
            for i in 0..N {
                let o = opts(&format!("Pop-out {i}"), 360. + (i % 4) as f32 * 210., 60. + (i / 4) as f32 * 160., 200., 120.);
                let task = cx.update(|cx| cx.open_window(o, move |w, cx| {
                    if std::env::var_os("M0C_NOANIM").is_some() {
                        mac::no_window_animation(mac::ns_view(w));
                    }
                    cx.new(|_| Label(format!("Pop-out {i} (cycle {c})").into()))
                }));
                hs.push(task.await.expect("open"));
            }
            let open_ms = t.elapsed().as_secs_f64() * 1e3;
            eprintln!("c{c} opened, waiting");
            wait(cx, 300).await;
            eprintln!("c{c} closing");
            let opened = (cx.update(|cx| cx.windows().len()), mac::app_window_count());
            let t = Instant::now();
            for h in hs {
                h.update(cx, |_, w, _| w.remove_window()).unwrap();
            }
            let close_ms = t.elapsed().as_secs_f64() * 1e3;
            wait(cx, 300).await;
            let closed = (cx.update(|cx| cx.windows().len()), mac::app_window_count());
            ok &= opened.0 == N + 1 && opened.1.1 == N + 1 && closed.0 == 1 && closed.1.1 == 1;
            println!(
                "cycle {c}: open {N} in {open_ms:.0}ms -> gpui={} ns(all,visible)={:?}; close in {close_ms:.1}ms -> gpui={} ns(all,visible)={:?}; rss={}KB",
                opened.0, opened.1, closed.0, closed.1, rss_kb()
            );
        }
        println!("rss growth over {CYCLES} cycles: {}KB", rss_kb() as i64 - rss0 as i64);
        println!("WINDOWS RESULT: {}", if ok { "PASS" } else { "FAIL" });
        cx.update(|cx| cx.quit());
    })
    .detach();
}

// ---------- 4. Drag between two lists ----------

#[derive(Clone)]
struct Dragged {
    from: usize,
    ix: usize,
    name: SharedString,
}
impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(200.)).h(px(40.)).bg(rgb(0xf9e2af)).text_color(rgb(0x1e1e2e)).p_2().child(self.name.clone())
    }
}

struct DragView {
    lists: [Vec<SharedString>; 2],
}
const ROW_H: f32 = 40.;
const GAP: f32 = 4.;
impl Render for DragView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let col = |li: usize, items: &Vec<SharedString>, cx: &mut Context<Self>| {
            div()
                .id(("list", li))
                .w(px(220.))
                .h(px(300.))
                .flex()
                .flex_col()
                .gap(px(GAP))
                .bg(rgb(0x313244))
                .drag_over::<Dragged>(|s, _, _, _| s.bg(rgb(0x45475a)))
                .on_drop(cx.listener(move |this, d: &Dragged, _, cx| {
                    let item = this.lists[d.from].remove(d.ix);
                    println!("drop: {:?} from list {} to list {li}", item, d.from);
                    this.lists[li].push(item);
                    cx.notify();
                }))
                .child(div().h(px(30.)).px_2().child(if li == 0 { "Inputs" } else { "Mix bus" }))
                .children(items.iter().enumerate().map(move |(ix, name)| {
                    let d = Dragged { from: li, ix, name: name.clone() };
                    div()
                        .id(("item", li * 100 + ix))
                        .h(px(ROW_H))
                        .mx_2()
                        .p_2()
                        .bg(rgb(0x89b4fa))
                        .text_color(rgb(0x1e1e2e))
                        .child(name.clone())
                        .on_drag(d, |d, _, _, cx| cx.new(|_| d.clone()))
                }))
        };
        let (a, b) = (self.lists[0].clone(), self.lists[1].clone());
        div().size_full().p(px(20.)).flex().gap(px(40.)).bg(rgb(0x1e1e2e)).text_color(rgb(0xcdd6f4)).child(col(0, &a, cx)).child(col(1, &b, cx))
    }
}

fn drag(cx: &mut App) {
    cx.spawn(async move |cx| {
        let (h, v) = open(cx, opts("M0c Drag", 200., 200., 540., 360.), |_, cx| {
            cx.new(|_| DragView { lists: [vec!["Guitar".into(), "Bass".into(), "Drums".into(), "Keys".into()], vec!["Vox".into()]] })
        })
        .await;
        shot(v, "drag-0-before.png");
        // Centre of "Bass" (list 0, row 1) and of list 1.
        let (x0, y0) = (20. + 110., 20. + 30. + GAP as f64 + (ROW_H + GAP) as f64 + ROW_H as f64 / 2.);
        let (x1, y1) = (20. + 220. + 40. + 110., 200.);
        mac::mouse(v, 5, x0, y0);
        wait(cx, 50).await;
        mac::mouse(v, 1, x0, y0);
        wait(cx, 50).await;
        for i in 1..=20 {
            let f = i as f64 / 20.;
            mac::mouse(v, 6, x0 + (x1 - x0) * f, y0 + (y1 - y0) * f);
            wait(cx, 16).await;
            if i == 15 {
                shot(v, "drag-1-mid.png");
            }
        }
        mac::mouse(v, 2, x1, y1);
        wait(cx, 400).await;
        shot(v, "drag-2-after.png");
        let lists = h.update(cx, |t, _, _| t.lists.clone()).unwrap();
        println!("lists after: {lists:?}");
        let pass = lists[0].iter().all(|s| s.as_ref() != "Bass") && lists[1].last().map(|s| s.as_ref()) == Some("Bass");
        println!("DRAG RESULT: {}", if pass { "PASS" } else { "FAIL" });
        cx.update(|cx| cx.quit());
    })
    .detach();
}

// ---------- 5. 5,000-row list ----------

const ROWS: usize = 5000;
const FRAMES: usize = 1500;
const WARMUP: usize = 30;
const SPEED: f32 = 80.; // px per frame: a fast, steady fling

struct ScrollView {
    handle: UniformListScrollHandle,
    y: f32,
    build_ms: Vec<f64>,
    done: Option<std::rc::Rc<std::cell::Cell<bool>>>, // the driver polls this flag
    frames: std::rc::Rc<std::cell::RefCell<(Option<Instant>, Vec<f64>)>>,
    auto: bool, // true: set the offset every frame; false: real scroll-wheel events drive it
}

impl Render for ScrollView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.auto {
        } else if self.frames.borrow().1.len() < FRAMES + WARMUP {
            self.y += SPEED;
            self.handle.0.borrow().base_handle.set_offset(point(px(0.), px(-self.y)));
            window.request_animation_frame();
        } else if let Some(d) = self.done.take() {
            d.set(true);
        }
        let frames = self.frames.clone();
        div().size_full().bg(rgb(0x1e1e2e)).text_color(rgb(0xcdd6f4))
        // Paint runs once per drawn frame: the frame clock.
        .child(gpui::canvas(|_, _, _| (), move |_, _, _, _| {
            let mut f = frames.borrow_mut();
            let now = Instant::now();
            if let Some(l) = f.0 {
                f.1.push((now - l).as_secs_f64() * 1e3);
            }
            f.0 = Some(now);
        }).absolute().size_0())
        .child(
            uniform_list(
                "rows",
                ROWS,
                cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                    let t = Instant::now();
                    let rows: Vec<_> = range
                        .map(|ix| {
                            let level = ((ix * 37) % 100) as f32;
                            div()
                                .id(ix)
                                .h(px(28.))
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().w(px(60.)).child(format!("#{ix}")))
                                .child(div().w(px(160.)).child(format!("Member {}", ix % 97)))
                                .child(div().w(px(200.)).h(px(8.)).bg(rgb(0x45475a)).child(div().h_full().w(px(2. * level)).bg(rgb(0xa6e3a1))))
                                .child(div().text_size(px(12.)).child(if ix % 3 == 0 { "talking" } else { "idle" }))
                        })
                        .collect();
                    this.build_ms.push(t.elapsed().as_secs_f64() * 1e3);
                    rows
                }),
            )
            .track_scroll(&self.handle)
            .h_full(),
        )
    }
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn scroll(cx: &mut App, auto: bool) {
    cx.spawn(async move |cx| {
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let d2 = done.clone();
        let (h, v) = open(cx, opts("M0c 5000 rows", 200., 100., 640., 800.), move |_, cx| {
            cx.new(|_| ScrollView { handle: UniformListScrollHandle::new(), y: 0., build_ms: vec![], done: Some(d2), frames: Default::default(), auto })
        })
        .await;
        let fps = mac::screen_max_fps(v);
        println!("start: {} gpui window active={}", mac::describe(v), h.update(cx, |_, w, _| w.is_window_active()).unwrap());
        if !auto {
            shot(v, "scroll-start.png"); // not in auto mode: the blocking capture would land mid-run
        }
        if auto {
            while !done.get() {
                wait(cx, 100).await;
            }
        } else {
            // ~120 wheel events/s, like a steady trackpad scroll; GPUI treats >=60/s as high-rate input.
            h.update(cx, |t, _, _| *t.frames.borrow_mut() = Default::default()).unwrap();
            let start = Instant::now();
            let th = mac::wheel_stream(v, FRAMES + WARMUP, 120.);
            while !th.is_finished() {
                wait(cx, 50).await;
            }
            wait(cx, 100).await;
            println!("sent {} wheel events in {:.1}s", FRAMES + WARMUP, start.elapsed().as_secs_f64());
        }
        shot(v, "scroll-end.png");
        let (mut iv, mut b, y) = h.update(cx, |t, _, _| ({ let f = t.frames.borrow(); f.1[WARMUP.min(f.1.len())..].to_vec() }, t.build_ms.clone(), -f32::from(t.handle.0.borrow().base_handle.offset().y))).unwrap();
        println!("end:   {} gpui window active={}", mac::describe(v), h.update(cx, |_, w, _| w.is_window_active()).unwrap());
        let budget = 1000. / fps as f64;
        let mean = iv.iter().sum::<f64>() / iv.len() as f64;
        let late = iv.iter().filter(|&&x| x > budget * 1.5).count();
        let (p50, p95, p99, max) = (pct(&mut iv, 0.5), pct(&mut iv, 0.95), pct(&mut iv, 0.99), pct(&mut iv, 1.0));
        let (b50, b99) = (pct(&mut b, 0.5), pct(&mut b, 0.99));
        println!("mode={}; display max fps={fps} (budget {budget:.2}ms); rows={ROWS}; final offset {y:.0}px; {} frames measured", if auto { "auto offset" } else { "wheel events" }, iv.len());
        println!("frame interval ms: mean={mean:.2} p50={p50:.2} p95={p95:.2} p99={p99:.2} max={max:.2}; frames over 1.5x budget: {late} ({:.2}%)", 100. * late as f64 / iv.len() as f64);
        println!("effective fps={:.1}; row build per frame ms: p50={b50:.3} p99={b99:.3}", 1000. / mean);
        // #884 asks for 60 fps: every frame within ~one 60 Hz interval at p99.
        let pass = 1000. / mean >= 59. && p99 <= 17.5;
        println!("SCROLL RESULT: {}", if pass { "PASS" } else { "FAIL" });
        cx.update(|cx| cx.quit());
    })
    .detach();
}
