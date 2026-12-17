//! One window with every accessible widget, for `tests/uia.rs` and `src/widgets/uia-check.ps1` (Windows),
//! `tests/ax.rs` and `src/widgets/ax-check.swift` (Mac): they find the widgets by these names.
#![allow(missing_docs)]
use gpui::{
    Bounds, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString, Styled, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use pf_desktop::widgets::{Slider, TextInput, bind_text_field_keys, list, slider, virtual_list};

struct Demo {
    volume: f64,
    preset: Option<usize>,
    row: Option<usize>,
    scroll: gpui::UniformListScrollHandle,
    name: Entity<TextInput>,
}

impl Render for Demo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let t = this.clone();
        let vol = slider(
            "volume",
            "Volume",
            self.volume,
            Slider {
                min: 0.0,
                max: 100.0,
                step: 5.0,
            },
            move |v, _, cx| {
                t.update(cx, |s, cx| {
                    s.volume = v;
                    cx.notify();
                })
                .ok();
            },
            window,
            cx,
        );
        let t = this.clone();
        let presets: Vec<SharedString> = ["Clean", "Crunch", "Lead"].map(Into::into).into();
        let presets = list("presets", "Presets", &presets, self.preset, move |i, _, cx| {
            t.update(cx, |s, cx| {
                s.preset = Some(i);
                cx.notify();
            })
            .ok();
        });
        let t = this;
        let rows = virtual_list(
            "rows",
            "Rows",
            5000,
            &self.scroll,
            self.row,
            |i| format!("Row {i}").into(),
            move |i, _, cx| {
                t.update(cx, |s, cx| {
                    s.row = Some(i);
                    cx.notify();
                })
                .ok();
            },
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(rgb(0x001e_1e2e))
            .text_color(rgb(0x00cd_d6f4))
            .child(vol)
            .child(div().w(px(200.)).child(presets))
            .child(div().w(px(300.)).child(self.name.clone()))
            .child(div().w(px(200.)).h(px(200.)).child(rows))
    }
}

fn main() {
    application().run(|cx| {
        bind_text_field_keys(cx);
        let bounds = Bounds::centered(None, size(px(420.), px(560.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("Widgets demo".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(opts, |window, cx| {
            let name = cx.new(|cx| TextInput::new("Name", "Type here", cx));
            window.focus(&name.focus_handle(cx), cx);
            cx.new(|_| Demo {
                volume: 50.0,
                preset: None,
                row: None,
                scroll: gpui::UniformListScrollHandle::default(),
                name,
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
