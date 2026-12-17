//! Ping Floyd Next: the hello window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context as _, anyhow};
use gpui::{Bounds, Context, IntoElement, Render, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size};
use gpui_platform::application;
use pf_desktop::{APP_NAME, Args, prepare_settings, settings_base, write_bench_line};
use tracing_subscriber::fmt::writer::MakeWriterExt as _;

struct Hello {
    started: Instant,
    bench_log: Option<PathBuf>,
    exit_after_first_frame: bool,
}

impl Render for Hello {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(file) = self.bench_log.take() {
            // the first render is the first interactive frame
            if let Err(e) = write_bench_line(&file, self.started) {
                tracing::warn!("bench-log: {e}");
            }
        }
        if self.exit_after_first_frame {
            self.exit_after_first_frame = false;
            cx.defer(|cx| cx.quit());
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

/// Logs to stderr and to `<settings>/logs/` (ADR-053).
// shortcut: one plain file, no rotation (5 x 5 MB); add it with the first real logging.
fn init_logging(settings: &Path) -> anyhow::Result<()> {
    let logs = settings.join("logs");
    std::fs::create_dir_all(&logs)?;
    let file = std::fs::File::create(logs.join("pf-next.log"))?;
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr.and(Arc::new(file)))
        .with_ansi(false)
        .init();
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let started = Instant::now();
    // Velopack's install/update hooks run (and may exit) first: their arguments aren't ours to parse. No auto-apply:
    // a downloaded package installs only through Restart to update, after the updater's signature check.
    velopack::VelopackApp::build().set_auto_apply_on_startup(false).run();
    let args = Args::parse(std::env::args().skip(1)).map_err(|e| anyhow!(e))?;
    let base = settings_base().context("no settings folder")?;
    let settings = prepare_settings(&base).context("creating the settings folder")?;
    init_logging(&settings).context("starting the log")?;
    // shortcut: no audio exists yet, so --mute-audio only parses; the engine must honour it when it lands.
    let _ = args.mute_audio;
    let failed = Arc::new(AtomicBool::new(false));
    let failed_in = failed.clone();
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
        let view = Hello {
            started,
            bench_log: args.bench_log,
            exit_after_first_frame: args.exit_after_first_frame,
        };
        let opening = cx.open_window(opts, move |_, cx| cx.new(|_| view));
        // the window opens on a task: a failure must end the process, not leave it running without a window
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                tracing::error!("opening the window failed: {e:#}");
                failed_in.store(true, Ordering::SeqCst);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    if failed.load(Ordering::SeqCst) {
        return Err(anyhow!("could not open the window"));
    }
    Ok(())
}
