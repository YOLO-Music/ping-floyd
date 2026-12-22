//! Ping Floyd Next.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context as _, anyhow};
use gpui::{Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;
use pf_core::{TokioClock, UreqHttp, WsSocket};
use pf_desktop::call;
use pf_desktop::mixer::engine::Engine;
use pf_desktop::mixer::{FileStorage, MixerWiring};
use pf_desktop::rooms::DEFAULT_SERVER;
use pf_desktop::update::velopack::VelopackUpdater;
use pf_desktop::update::{FakeUpdater, Updater};
use pf_desktop::views::{Shell, Wiring};
use pf_desktop::widgets::{bind_editor_keys, bind_text_field_keys};
use pf_desktop::{APP_NAME, Args, prepare_settings, settings_base};
use tracing_subscriber::fmt::writer::MakeWriterExt as _;

/// Logs to stderr and to `<settings>/logs/` (ADR-053).
// shortcut: one plain file, no rotation (5 x 5 MB); add it with the first real logging.
fn init_logging(settings: &Path) -> anyhow::Result<()> {
    use tracing_subscriber::{
        filter::LevelFilter, filter::Targets, layer::SubscriberExt as _, util::SubscriberInitExt as _,
    };
    let logs = settings.join("logs");
    std::fs::create_dir_all(&logs)?;
    let file = new_log(&logs)?;
    // libwebrtc's ICE noise (failed sends on VPN candidates…) drowned our own lines: only its errors (#1069)
    let only = Targets::new()
        .with_default(LevelFilter::INFO)
        .with_target("libwebrtc", LevelFilter::ERROR);
    let out = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr.and(Arc::new(file)))
        .with_ansi(false);
    tracing_subscriber::registry().with(out).with(only).init();
    log_panics();
    Ok(())
}

/// The last run's log is kept beside the new one: what a crash wrote is still there after the restart.
fn new_log(logs: &Path) -> std::io::Result<std::fs::File> {
    let log = logs.join("pf-next.log");
    let _ = std::fs::rename(&log, logs.join("pf-next.log.old")); // none on the first run
    std::fs::File::create(log)
}

/// A panic goes to the log too (a windowed app's stderr goes nowhere): its place and message, nothing else.
fn log_panics() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map_or_default(ToString::to_string);
        let message = panic_words(info.payload_as_str().unwrap_or("no message"));
        tracing::error!("panic at {at}: {message}");
        before(info);
    }));
}

/// A panic's message without the text a string slicing one quotes at its end: it may be someone's words.
fn panic_words(message: &str) -> &str {
    message.split(" of `").next().unwrap_or(message)
}

/// The mixer (its own task, pf-core) and the calls, on the app's one engine: fed from the mixer on a plain thread (a
/// pipe write may block). `--mute-audio` (test copies): devices open on the null backend, so nothing plays out loud.
#[allow(clippy::too_many_arguments)] // main's wiring, one caller
fn start_audio(
    runtime: &tokio::runtime::Runtime,
    settings: &Path,
    mute_audio: bool,
    calls: tokio::sync::mpsc::UnboundedReceiver<pf_core::CallEvent>,
    commands: tokio::sync::mpsc::UnboundedSender<pf_core::Command>,
    media: pf_desktop::media::CallMedia,
    friends: pf_desktop::mixer::FriendsLink,
    mut saved: FileStorage,
) -> (MixerWiring, Option<call::CallView>) {
    if let Some(base) = pf_desktop::settings_base() {
        saved = saved.reading(pf_desktop::mixer::racks::today_dir(&base)); // today's racks, read-only (ADR-040)
    }
    let (mixer, mixer_task) = pf_core::spawn_mixer(saved.clone());
    let (engine, taps) = Engine::start(&settings.join("engine"), mute_audio, mixer.commands.clone());
    let engine = Arc::new(engine);
    if cfg!(target_os = "macos") && !mute_audio {
        pf_desktop::mixer::engine::watch_dropouts(engine.clone(), mixer.commands.clone());
    }
    runtime.spawn(mixer_task); // after the engine started: its first changes reach it
    let (feed, mut changes) = (engine.clone(), mixer.engine);
    std::thread::spawn(move || {
        while let Some(c) = changes.blocking_recv() {
            feed.apply(&c);
        }
    });
    runtime.spawn(pf_desktop::mixer::carry_mute(
        mixer.vm.clone(),
        friends.clone(),
        mixer.commands.clone(),
    ));
    let held = mixer.commands.clone();
    let call = engine.client().zip(taps).map(|engine| {
        let in_call = move |on| {
            let _ = held.send(pf_core::MixerCommand::InCall(on));
        };
        call::spawn(
            runtime.handle(),
            calls,
            commands,
            engine,
            in_call,
            pf_rtc::Mode::Voice,
            media,
            mixer.vm.clone(),
        )
    });
    let mut friends = friends;
    if let Some(c) = &call {
        friends.levels = c.levels.clone();
    }
    let wiring = MixerWiring {
        commands: mixer.commands,
        vm: mixer.vm,
        engine,
        mute_audio,
        saved,
        friends,
    };
    (wiring, call)
}

#[allow(clippy::too_many_lines)]
fn main() -> anyhow::Result<()> {
    let started = Instant::now();
    // Velopack's install/update hooks run (and may exit) first: their arguments aren't ours to parse. No auto-apply:
    // a downloaded package installs only through Restart to update, after the updater's signature check.
    let app = velopack::VelopackApp::build().set_auto_apply_on_startup(false);
    // Velopack has the uninstall hook on Windows only (the Mac's login item goes with the app)
    #[cfg(windows)]
    let app = app
        .on_after_install_fast_callback(|_| pf_desktop::app_link::register()) // pingfloyd:// opens this exe
        .on_after_update_fast_callback(|_| pf_desktop::app_link::register())
        .on_before_uninstall_fast_callback(|_| {
            pf_desktop::autostart::remove();
            pf_desktop::app_link::unregister();
        });
    let mut app = app;
    app.run();
    // the plug-in scan's child: load one bundle, list what it offers, exit (pf_plugins::scan_bundle runs it)
    let mut raw = std::env::args_os().skip(1);
    if raw.next().is_some_and(|a| a == pf_desktop::mixer::engine::SCAN_ARG) {
        let bundle = raw.next().context("no bundle to scan")?;
        return pf_plugins::scan_child(Path::new(&bundle), &mut std::io::stdout().lock()).map_err(|e| anyhow!(e));
    }
    let args = Args::parse(std::env::args().skip(1)).map_err(|e| anyhow!(e))?;
    // the app opens once per computer; test copies (--mute-audio) skip the lock, and only they may take a --profile
    if args.profile.is_some() && !args.mute_audio {
        return Err(anyhow!("--profile is for test copies: add --mute-audio"));
    }
    if (args.smoke.is_some() || args.open_settings.is_some() || args.open_jam.is_some() || args.jam_mode.is_some())
        && !args.mute_audio
    {
        return Err(anyhow!(
            "--open-settings, --open-jam, --jam-mode and --smoke are for test copies: add --mute-audio"
        ));
    }
    let base = settings_base().context("no settings folder")?;
    let settings = prepare_settings(&base).context("creating the settings folder")?;
    // a pingfloyd:// link (the Discord sign-in's way back) reaches the join screen from the launch itself, a later launch
    // (the first copy hears it over single_instance) or, on the Mac, the system
    let (links, link_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let mut single = if args.mute_audio {
        None
    } else {
        match pf_desktop::single_instance::acquire(&settings, args.link.as_deref(), links.clone()) {
            Some(g) => Some(g),
            None => return Ok(()), // the first copy's window is shown
        }
    };
    pf_desktop::platform::mark_test_copy(args.mute_audio);
    if !args.mute_audio {
        std::thread::spawn(pf_desktop::autostart::refresh); // a Run value from an older install path
    }
    if let Some(l) = &args.link {
        let _ = links.send(l.clone());
    }
    let shows = single.as_mut().and_then(|g| g.shows.take());
    let settings =
        pf_desktop::profile_dir(&settings, args.profile.as_deref()).context("creating the profile folder")?;
    init_logging(&settings).context("starting the log")?;
    // the first launch brings today's settings over (read-only), before anything reads Next's own
    pf_desktop::import::run(&base, &settings);
    // ADR-025: the core owns a tokio runtime of 2 workers; the UI thread only sends commands and reads view models
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("starting the core runtime")?;
    // a build for trying Next out opens on the test site (packaging/win/build.sh)
    let home = option_env!("PF_NEXT_SERVER").unwrap_or(DEFAULT_SERVER);
    let server = args.server.clone().unwrap_or_else(|| home.to_string());
    // accounts (optional): the Store asks it for a room's signed identity on each connect; a guest's answer is none
    let device = if cfg!(target_os = "macos") {
        "Mac app"
    } else {
        "Windows app"
    };
    let entered = runtime.enter(); // its first timer is made here
    let account_store = pf_desktop::account_store::SyncStorage::open(settings.clone());
    let (account, identity, account_task) =
        pf_core::spawn_account(&server, device, UreqHttp::default(), account_store.clone(), TokioClock);
    drop(entered);
    runtime.spawn(account_task);
    let people = pf_core::KeepPeople(account_store.clone());
    let stores = runtime.handle().clone();
    let make = move || {
        let _in = stores.enter();
        let (core, store) = pf_core::spawn_with_reads(WsSocket, TokioClock, identity.clone(), people.clone());
        stores.spawn(store);
        core
    };
    let lite: Box<dyn Fn() -> pf_core::Core> = Box::new(make.clone());
    // the room on screen, and the call's beside it while you look elsewhere (#484)
    let (core, rooms) = pf_core::spawn_rooms(make);
    runtime.spawn(rooms);
    let media = pf_desktop::media::CallMedia::new(core.commands.clone());
    let (mixer, call) = start_audio(
        &runtime,
        &settings,
        args.mute_audio,
        core.calls,
        core.commands.clone(),
        media.clone(),
        pf_desktop::mixer::FriendsLink {
            commands: core.commands.clone(),
            people: core.voice_people,
            room: core.room.clone(),
            levels: tokio::sync::watch::channel(pf_desktop::call::FriendLevels::new()).1,
        },
        account_store.mixer_store(),
    );
    // files in chat: test copies (--mute-audio) stay on loopback, as their calls do
    let files = pf_desktop::files::spawn(
        runtime.handle(),
        core.files,
        core.commands.clone(),
        core.room.clone(),
        args.mute_audio,
    );
    let host = pf_desktop::host::Host::new(runtime.handle().clone(), settings.join("host"), args.mute_audio);
    let (capture, previews) = pf_desktop::capture::desktop_capture(args.fake_capture, media);
    let (share, share_task) = pf_core::spawn_share(capture);
    runtime.spawn(share_task);
    let failed = Arc::new(AtomicBool::new(false));
    let failed_in = failed.clone();
    let app = application().with_assets(pf_desktop::widgets::icons::Assets);
    let from_system = links.clone();
    app.on_open_urls(move |urls| {
        for u in urls {
            let _ = from_system.send(u);
        }
    });
    app.run(move |cx| {
        pf_desktop::rooms::mark_ui_thread(); // from here its saves flush to disk on a thread of their own
        bind_text_field_keys(cx);
        bind_editor_keys(cx);
        pf_desktop::views::bind_keys(cx);
        pf_desktop::views::bind_shortcut_keys(cx);
        pf_desktop::platform::set_app_menu(cx);
        pf_desktop::widgets::a11y::apply_reduced_motion(cx);
        // the Mac: started as a login item, the app starts hidden (the menu bar icon or the Dock brings it back)
        let hidden = pf_desktop::platform::launched_at_login();
        // macOS keeps an app alive with no window, and the Store would stay in the room: once the main window really
        // closes (Close button quits, or no tray yet on Windows), the app quits
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx); // today's first size
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(pf_desktop::widgets::title_bar::options(APP_NAME)),
            ..Default::default()
        };
        let updater: Box<dyn Updater> = if let Some(state) = args.fake_update.as_deref().and_then(FakeUpdater::parse) {
            Box::new(FakeUpdater::starting_in(state))
        } else {
            let updater = VelopackUpdater::start();
            let on_quit = updater.clone();
            // a downloaded update installs as the app quits (today's install on quit)
            cx.on_app_quit(move |_| {
                on_quit.install_on_quit();
                async {}
            })
            .detach();
            Box::new(updater)
        };
        if args.open_mixer {
            pf_desktop::mixer::open(mixer.clone(), cx).detach();
        }
        pf_desktop::views::hang_up_on_quit(core.commands.clone(), cx);
        pf_desktop::mixer::save_on_quit(cx);
        let wiring = Wiring {
            updater,
            commands: core.commands,
            room: core.room,
            chat: core.chat,
            people: core.people,
            jam: core.jam,
            mixer,
            events: core.events,
            apart: core.apart,
            call,
            files: Some(files),
            share,
            previews,
            account,
            account_store,
            lite,
            server,
            host,
            settings,
            started,
            bench_log: args.bench_log,
            demo: pf_desktop::views::Demo {
                settings: args.open_settings,
                jam: args.open_jam,
                mode: args.jam_mode,
                smoke: args.smoke,
            },
            exit_after_first_frame: args.exit_after_first_frame,
        };
        let opening = cx.open_window(opts, move |window, cx| {
            let shell = cx.new(|cx| Shell::new(wiring, cx));
            Shell::attach_window(&shell, window, cx); // the close button and the tray (#1082)
            Shell::attach_keys(&shell, window, cx); // global hotkeys, push-to-talk, the overlay (#999)
            shell
        });
        // the window opens on a task: a failure must end the process, not leave it running without a window
        cx.spawn(async move |cx| {
            let window = match opening.await {
                Ok(w) => w,
                Err(e) => {
                    tracing::error!("opening the window failed: {e:#}");
                    failed_in.store(true, Ordering::SeqCst);
                    cx.update(|cx| cx.quit());
                    return;
                }
            };
            if hidden {
                cx.update(pf_desktop::platform::hide_app);
                // a login start can beat Explorer: with no tray icon after a few seconds, nothing could bring the window back
                let mut waited = 0;
                while !pf_desktop::platform::tray_icon_added() && waited < 20 {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    waited += 1;
                }
                if !pf_desktop::platform::tray_icon_added() {
                    let _ = window.update(cx, |_, w, cx| pf_desktop::platform::show_window(w, cx));
                }
            }
            // a pingfloyd:// link: the join screen finishes a waiting Discord sign-in with it
            let mut link_rx = link_rx;
            let linked = window;
            cx.spawn(async move |cx| {
                while let Some(url) = link_rx.recv().await {
                    let _ = linked.update(cx, |s, w, cx| {
                        pf_desktop::platform::show_window(w, cx);
                        s.open_link(&url, cx);
                    });
                }
            })
            .detach();
            // the Mac: a second launch asks this copy to show itself
            let Some(mut shows) = shows else { return };
            while shows.recv().await.is_some() {
                let _ = window.update(cx, |_, w, cx| pf_desktop::platform::show_window(w, cx));
            }
        })
        .detach();
        if !hidden {
            cx.activate(true);
        }
    });
    if failed.load(Ordering::SeqCst) {
        return Err(anyhow!("could not open the window"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    #[test]
    fn the_last_log_is_kept_and_a_panic_quotes_no_text() {
        let dir = std::env::temp_dir().join(format!("pf-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pf-next.log"), "crashed here").unwrap();
        super::new_log(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("pf-next.log.old")).unwrap(),
            "crashed here"
        );
        assert_eq!(std::fs::read_to_string(dir.join("pf-next.log")).unwrap(), "");
        let cut = "byte index 1 is not a char boundary; it is inside 'é' (bytes 0..2) of `é a secret`";
        assert!(!super::panic_words(cut).contains("secret"));
        assert_eq!(super::panic_words("index out of bounds"), "index out of bounds");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
