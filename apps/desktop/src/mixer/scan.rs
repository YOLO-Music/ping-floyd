//! Looking for devices, plug-ins and apps.

use super::*;
use crate::palette::pal;
use crate::widgets::chip::menu_row;
use gpui::{Context, ParentElement, StatefulInteractiveElement, Styled, div, rgb};
use pf_core::MixerCommand;
use tokio::sync::mpsc;

impl MixerWindow {
    /// Add app's chooser: the apps with a window, by name, looked for off the UI thread (a test copy lists none).
    pub(super) fn find_apps(&mut self, cx: &mut Context<Self>) {
        self.apps = Some(Ok(Vec::new()));
        let mute = self.mute_audio;
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    if mute {
                        return Err("No apps in a test copy".to_owned());
                    }
                    let list = pf_capture::list_sources().map_err(|e| format!("Apps can't be listed ({e})"))?;
                    let mut apps: Vec<String> = (list.into_iter())
                        .filter(|s| s.kind == pf_capture::SourceKind::Window && !s.app.is_empty())
                        .map(|s| s.app)
                        .filter(|a| a != "Ping Floyd")
                        .collect();
                    apps.sort_by_key(|a| a.to_lowercase());
                    apps.dedup_by_key(|a| a.to_lowercase()); // the engine finds an app by name, case aside
                    if apps.is_empty() {
                        return Err("No app with a window is open: start one, then try again".to_owned());
                    }
                    Ok(apps)
                })
                .await;
            this.update(cx, |m, cx| {
                if m.apps.is_some() {
                    m.apps = Some(found);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Looks for a running DAW off the UI thread, for a DAW strip's steps.
    pub(super) fn find_daw(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async { daw::running() }).await;
            this.update(cx, |m, cx| {
                m.daw_app = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Rescan: the engine's devices again, and every plug-in bundle again (a plug-in installed since shows).
    pub(super) fn rescan(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        if !self.engine.list_devices() {
            self.send(MixerCommand::Devices(Vec::new()));
        }
        self.scan(true, cx);
    }

    /// The plug-in scan off the UI thread; `scanning` holds until its list is in.
    pub(super) fn scan(&mut self, again: bool, cx: &mut Context<Self>) {
        if !self.engine.can_scan() {
            return; // a test copy scans nothing
        }
        self.scanning = true;
        cx.notify();
        let engine = self.engine.clone();
        // a plain thread, as the first scan: it waits on child processes for up to 20 s a bundle
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(engine.scan(again));
        });
        cx.spawn(async move |this, cx| {
            let list = rx.await.unwrap_or_default();
            this.update(cx, |m, cx| {
                m.send(MixerCommand::Plugins(list));
                m.scanning = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Get free effects: downloads the pinned plug-ins off the UI thread, then rescans.
    pub(super) fn get_free_effects(&mut self, cx: &mut Context<Self>) {
        if self.fx_busy {
            return;
        }
        let Some(folders) = fx_install::Folders::user().filter(|_| !self.mute_audio) else {
            // a test copy downloads nothing, as it scans nothing
            self.fx_status = Some("Can't install here".into());
            cx.notify();
            return;
        };
        self.fx_busy = true;
        self.fx_status = Some("Starting…".into());
        cx.notify();
        let (tx, mut rx) = mpsc::unbounded_channel::<Result<String, fx_install::Outcome>>();
        std::thread::spawn(move || {
            let outcome = fx_install::install(&fx_install::pinned(), &folders, &fx_install::agent(), &mut |t| {
                let _ = tx.send(Ok(t));
            });
            let _ = tx.send(Err(outcome));
        });
        cx.spawn(async move |this, cx| {
            while let Some(m) = rx.recv().await {
                let done = m.is_err();
                this.update(cx, |w, cx| {
                    match m {
                        Ok(text) => w.fx_status = Some(text),
                        Err(o) => {
                            w.fx_busy = false;
                            w.fx_status = Some(fx_install::summary(&o));
                            w.rescan(cx);
                        }
                    }
                    cx.notify();
                })
                .ok();
                if done {
                    return;
                }
            }
            // the thread ended without a result (it panicked): don't leave the button dead
            this.update(cx, |w, cx| {
                w.fx_busy = false;
                w.fx_status = Some("Couldn't install".into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Add app's chooser: one chip per running app.
    pub(super) fn render_apps(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let apps = self.apps.as_ref()?;
        let list = div().flex().flex_col().gap_1().child("Which app?");
        Some(match apps {
            Ok(a) if a.is_empty() => list.child(div().text_color(rgb(pal().muted)).child("Looking for apps…")),
            Ok(a) => list.children(a.iter().enumerate().map(|(i, name)| {
                let pick = name.clone();
                menu_row(("app", i), format!("Add {name}'s sound"), name.clone()).on_click(cx.listener(
                    move |m, _, _, cx| {
                        m.send(MixerCommand::AddApp(pick.clone()));
                        m.adding = false;
                        m.apps = None;
                        cx.notify();
                    },
                ))
            })),
            Err(why) => list.child(div().text_color(rgb(pal().muted)).child(why.clone())),
        })
    }
}
