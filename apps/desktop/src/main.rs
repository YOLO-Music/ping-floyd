//! Ping Floyd Next: the hello window.
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context as _, anyhow};
use gpui::{Bounds, Context, IntoElement, Render, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size};
use gpui_platform::application;
use pf_desktop::{APP_NAME, Args, prepare_settings, settings_base, write_bench_line};

struct Hello {
    started: Instant,
    bench_log: Option<PathBuf>,
}

impl Render for Hello {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if let Some(file) = self.bench_log.take() {
            // the first render is the first interactive frame
            if let Err(e) = write_bench_line(&file, self.started) {
                eprintln!("bench-log: {e}");
            }
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x001e_1e2e))
            .text_color(rgb(0x00cd_d6f4))
            .child(APP_NAME)
    }
}

fn main() -> anyhow::Result<()> {
    let started = Instant::now();
    // Velopack's install/update hooks run (and may exit) first: their arguments aren't ours to parse.
    velopack::VelopackApp::build().run();
    let args = Args::parse(std::env::args().skip(1)).map_err(|e| anyhow!(e))?;
    let base = settings_base().context("no settings folder")?;
    prepare_settings(&base).context("creating the settings folder")?;
    // shortcut: no audio exists yet, so --mute-audio only parses; the engine must honour it when it lands.
    let _ = args.mute_audio;
    application().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(640.), px(400.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(APP_NAME.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(opts, move |_, cx| {
            cx.new(|_| Hello {
                started,
                bench_log: args.bench_log,
            })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
