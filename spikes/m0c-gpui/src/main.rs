//! Spike M0c (#884): GPUI on Windows. Throwaway. Modes: `all` (default), `list`, `windows`.
mod input;

use std::time::{Duration, Instant};

use gpui::{
    AccessibleAction, App, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, Render,
    Role, ScrollStrategy, SharedString, UniformListScrollHandle, Window, WindowBounds,
    WindowOptions, actions, div, prelude::*, px, rgb, size, uniform_list,
};
use gpui_platform::application;
use input::TextInput;

actions!(
    m0c,
    [Quit, SliderUp, SliderDown, Backspace, Delete, Left, Right, SelectLeft, SelectRight,
     SelectAll, Home, End, Paste, Cut, Copy, ShowCharacterPalette]
);

unsafe extern "system" {
    safe fn GetCurrentProcess() -> isize;
    fn GetProcessHandleCount(h: isize, n: *mut u32) -> i32;
}
fn handle_count() -> u32 {
    let mut n = 0;
    // SAFETY: kernel32 call with a valid out pointer; spike only.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut n) };
    n
}

fn win_opts(cx: &App, w: f32, h: f32, title: &str) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx))),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.to_string().into()), ..Default::default() }),
        ..Default::default()
    }
}

// ---------- main demo: button, slider, list, text field, two drag lists, pop-out ----------
#[derive(Clone)]
struct Dragged { from: usize, ix: usize, label: SharedString }
impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().bg(rgb(0xf9e2af)).text_color(rgb(0x1e1e2e)).child(self.label.clone())
    }
}

struct Demo {
    focus: FocusHandle,
    clicks: u32,
    slider: f64,
    lists: [Vec<SharedString>; 2],
    input: Entity<TextInput>,
}

impl Demo {
    fn bump(&mut self, d: f64, cx: &mut Context<Self>) {
        self.slider = (self.slider + d).clamp(0.0, 100.0);
        eprintln!("SLIDER value={}", self.slider);
        cx.notify();
    }
    fn drop_on(&mut self, to: usize, d: &Dragged, cx: &mut Context<Self>) {
        if d.from == to { return; }
        let item = self.lists[d.from].remove(d.ix);
        eprintln!("DROP '{}' list{} -> list{}", item, d.from, to);
        self.lists[to].push(item);
        cx.notify();
    }
}

impl Render for Demo {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let slider = div()
            .id("slider").focusable().tab_stop(true)
            .role(Role::Slider).aria_label("Volume")
            .aria_numeric_value(self.slider).aria_min_numeric_value(0.0)
            .aria_max_numeric_value(100.0).aria_numeric_value_step(5.0)
            .on_a11y_action(AccessibleAction::Increment, { let t = this.clone(); move |_, _, cx| { t.update(cx, |s, cx| s.bump(5.0, cx)).ok(); } })
            .on_a11y_action(AccessibleAction::Decrement, { let t = this.clone(); move |_, _, cx| { t.update(cx, |s, cx| s.bump(-5.0, cx)).ok(); } })
            .on_action(cx.listener(|s, _: &SliderUp, _, cx| s.bump(5.0, cx)))
            .on_action(cx.listener(|s, _: &SliderDown, _, cx| s.bump(-5.0, cx)))
            .key_context("Slider")
            .on_click(cx.listener(|s, _, _, cx| s.bump(5.0, cx)))
            .w(px(200.)).h(px(24.)).bg(rgb(0x585b70))
            .child(div().h_full().w(px(2.0 * self.slider as f32)).bg(rgb(0x89b4fa)));

        let list = |ix: usize, name: &'static str, items: &Vec<SharedString>, cx: &mut Context<Self>| {
            div().id(name).role(Role::List).aria_label(name).aria_size_of_set(items.len())
                .w(px(200.)).min_h(px(140.)).p_1().bg(rgb(0x313244)).flex().flex_col().gap_1()
                .on_drop(cx.listener(move |s, d: &Dragged, _, cx| s.drop_on(ix, d, cx)))
                .children(items.iter().enumerate().map(|(i, l)| {
                    let d = Dragged { from: ix, ix: i, label: l.clone() };
                    div().id((name, i)).role(Role::ListItem).aria_label(l.clone())
                        .aria_position_in_set(i + 1).px_2().bg(rgb(0x45475a)).cursor_move()
                        .on_drag(d, |d: &Dragged, _, _, cx| cx.new(|_| d.clone()))
                        .child(l.clone())
                }))
        };
        let l0 = list(0, "List A", &self.lists[0], cx);
        let l1 = list(1, "List B", &self.lists[1], cx);

        div().id("root").role(Role::Application).aria_label("M0c spike")
            .track_focus(&self.focus)
            .size_full().flex().flex_col().gap_3().p_3().bg(rgb(0x1e1e2e)).text_color(rgb(0xcdd6f4))
            .child(div().flex().gap_3().items_center()
                .child(div().id("btn").focusable().tab_stop(true).role(Role::Button)
                    .aria_label(SharedString::from(format!("Click me ({})", self.clicks)))
                    .px_3().py_1().bg(rgb(0x89b4fa)).text_color(rgb(0x1e1e2e)).cursor_pointer()
                    .on_click(cx.listener(|s, _, _, cx| { s.clicks += 1; eprintln!("BUTTON clicks={}", s.clicks); cx.notify(); }))
                    .child(format!("Click me ({})", self.clicks)))
                .child(slider)
                .child(div().id("popout").role(Role::Button).aria_label("Open pop-out").px_3().py_1().bg(rgb(0xa6e3a1)).text_color(rgb(0x1e1e2e))
                    .on_click(|_, _, cx| { cx.open_window(win_opts(cx, 240., 160., "Pop-out"), |_, cx| cx.new(|_| Tiny(0))).detach_and_log_err(cx); })
                    .child("Open pop-out")))
            .child(self.input.clone())
            .child(div().flex().gap_3().child(l0).child(l1))
    }
}
impl Focusable for Demo { fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() } }

struct Tiny(u32);
impl Render for Tiny {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgb(0x313244)).text_color(rgb(0xcdd6f4)).p_2().child(format!("pop-out {}", self.0))
    }
}

// ---------- 5,000-row list with frame times ----------
struct BigList { scroll: UniformListScrollHandle, last: Option<Instant>, frames: Vec<f64>, render_us: Vec<f64>, row: usize, up: bool }
impl Render for BigList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t0 = Instant::now();
        if let Some(l) = self.last { self.frames.push(t0.duration_since(l).as_secs_f64() * 1000.0); }
        self.last = Some(t0);
        if self.frames.len() < 1200 {
            // 1/frame bounce top..bottom so ~every frame scrolls by 6 rows
            if self.up { self.row = self.row.saturating_sub(6); if self.row == 0 { self.up = false } }
            else { self.row = (self.row + 6).min(4999); if self.row == 4999 { self.up = true } }
            self.scroll.scroll_to_item(self.row, ScrollStrategy::Top);
            window.request_animation_frame();
        } else if self.frames.len() == 1200 { report("5000-row uniform_list auto-scroll", &self.frames, &self.render_us); self.frames.push(0.0); cx.quit(); }
        let el = div().size_full().bg(rgb(0x1e1e2e)).text_color(rgb(0xcdd6f4)).child(
            uniform_list("rows", 5000, cx.processor(|_, range: std::ops::Range<usize>, _, _| {
                range.map(|i| div().id(i).px_2().h(px(24.)).flex().items_center().gap_2()
                    .child(format!("Row {i}")).child(format!("a longer label for row {i} \u{65e5}\u{672c}\u{8a9e} \u{1f3b8}"))).collect::<Vec<_>>()
            })).track_scroll(&self.scroll).h_full());
        self.render_us.push(t0.elapsed().as_secs_f64() * 1e6);
        el
    }
}

fn pct(v: &[f64], p: f64) -> f64 { let mut s = v.to_vec(); s.sort_by(|a, b| a.total_cmp(b)); s[((s.len() - 1) as f64 * p) as usize] }
fn report(name: &str, f: &[f64], r: &[f64]) {
    let f = &f[5.min(f.len() - 1)..]; // drop warm-up
    let avg = f.iter().sum::<f64>() / f.len() as f64;
    eprintln!("FRAMES {name}: n={} avg={avg:.2}ms p50={:.2} p95={:.2} p99={:.2} max={:.2} >16.7ms={} >33.4ms={} | build(render fn) avg={:.0}us p99={:.0}us",
        f.len(), pct(f, 0.5), pct(f, 0.95), pct(f, 0.99), pct(f, 1.0),
        f.iter().filter(|x| **x > 16.7).count(), f.iter().filter(|x| **x > 33.4).count(),
        r.iter().sum::<f64>() / r.len() as f64, pct(r, 0.99));
}

// ---------- many windows ----------
fn windows_stress(cx: &mut App) {
    cx.spawn(async move |cx| {
        let base = cx.update(|cx| (cx.windows().len(), handle_count()));
        eprintln!("WINDOWS start windows={} handles={}", base.0, base.1);
        for cycle in 1..=5 {
            let mut hs = vec![];
            for i in 0..30u32 {
                let h = cx.update(|cx| cx.open_window(win_opts(cx, 200., 120., "tiny"), move |_, cx| cx.new(move |_| Tiny(i)))).await.map(|h| h.into());
                match h { Ok(h) => { let h: gpui::AnyWindowHandle = h; hs.push(h) }, Err(e) => eprintln!("open failed: {e:#}") }
            }
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let open = cx.update(|cx| (cx.windows().len(), handle_count()));
            for h in hs { cx.update(|cx| { h.update(cx, |_, w, _| w.remove_window()).ok(); }); }
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let closed = cx.update(|cx| (cx.windows().len(), handle_count()));
            eprintln!("WINDOWS cycle {cycle}: open -> windows={} handles={}; after close -> windows={} handles={}", open.0, open.1, closed.0, closed.1);
        }
        cx.update(|cx| cx.quit());
    }).detach();
}

fn main() {
    env_logger::builder().filter_level(log::LevelFilter::Warn).init();
    let mode = std::env::args().nth(1).unwrap_or_else(|| "all".into());
    application().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("backspace", Backspace, None), KeyBinding::new("delete", Delete, None),
            KeyBinding::new("left", Left, Some("TextInput")), KeyBinding::new("right", Right, Some("TextInput")),
            KeyBinding::new("shift-left", SelectLeft, None), KeyBinding::new("shift-right", SelectRight, None),
            KeyBinding::new("ctrl-a", SelectAll, None), KeyBinding::new("ctrl-v", Paste, None),
            KeyBinding::new("ctrl-c", Copy, None), KeyBinding::new("ctrl-x", Cut, None),
            KeyBinding::new("home", Home, None), KeyBinding::new("end", End, None),
            KeyBinding::new("right", SliderUp, Some("Slider")), KeyBinding::new("left", SliderDown, Some("Slider")),
        ]);
        match mode.as_str() {
            "list" => { cx.open_window(win_opts(cx, 600., 700., "M0c list"), |_, cx| cx.new(|_| BigList { scroll: UniformListScrollHandle::new(), last: None, frames: vec![], render_us: vec![], row: 0, up: false })).detach_and_log_err(cx); }
            "windows" => { cx.open_window(win_opts(cx, 300., 100., "M0c control"), |_, cx| cx.new(|_| Tiny(0))).detach_and_log_err(cx); windows_stress(cx); }
            _ => {
                let w = cx.open_window(win_opts(cx, 760., 520., "M0c spike"), |window, cx| {
                    let input = cx.new(TextInput::new);
                    let focus = input.focus_handle(cx);
                    window.focus(&focus, cx);
                    cx.new(|cx| Demo { focus: cx.focus_handle(), clicks: 0, slider: 50.0, input,
                        lists: [(0..5).map(|i| format!("A{i}").into()).collect(), (0..3).map(|i| format!("B{i}").into()).collect()] })
                }); w.detach_and_log_err(cx); eprintln!("READY");
                eprintln!("READY");
            }
        }
        cx.activate(true);
    });
}
