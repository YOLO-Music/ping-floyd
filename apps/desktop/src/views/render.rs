//! The window: which page is on, and what floats over it.
use super::*;

impl Render for Shell {
    #[allow(clippy::too_many_lines)] // the window's element tree
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.baby_frame();
        self.clip_frame();
        self.riff_only_on_screen(cx);
        if let Some(said) = self.announcer.take_unsaid() {
            crate::platform::announce(window, &said);
        }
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
        if let Some(f) = self.focus.take() {
            let field = match f {
                Focus::Message => self.message.focus_handle(cx),
                Focus::Join if self.name.read(cx).text().is_empty() => self.name.focus_handle(cx),
                Focus::Join => self.address.focus_handle(cx),
                Focus::Code => self.acct.code_focus(cx),
            };
            window.focus(&field, cx);
        }
        self.notify_frame(window, cx);
        self.settle_dialog_focus(window, cx);
        let dark = !matches!(window.appearance(), gpui::WindowAppearance::Light);
        if dark != self.os_dark || self.prefs.theme() == crate::palette::Theme::System {
            self.os_dark = dark;
            crate::palette::apply(self.prefs.theme(), self.prefs.accent_rgb(), dark);
        }
        // zoom: spacing and inherited text sizes follow the rem size
        window.set_rem_size(px(16. * self.prefs.zoom_pct() as f32 / 100.));
        let (title, bar) = match (&self.current, self.entered) {
            (Some(room), true) => {
                let name = self.saved.title(room);
                (format!("{name} - {APP_NAME}"), name)
            }
            _ => (APP_NAME.to_string(), APP_NAME.to_string()),
        };
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let dialog = self.render_dialog(cx);
        let in_room = screen(&self.room.phase, self.entered) == Screen::Room;
        if in_room {
            self.phone_frame(window);
        }
        let page = if in_room && !self.adding {
            self.render_room(window, cx).into_any_element()
        } else {
            self.render_join(cx).into_any_element()
        };
        let body = if in_room {
            div()
                .size_full()
                .flex()
                // the phone layout keeps the rail in its drawer
                .children((!self.phone.narrow).then(|| self.render_rail(cx)))
                .child(div().flex_1().min_w(px(0.)).h_full().child(page))
                .into_any_element()
        } else {
            page
        };
        let pill = self.switching.as_ref().map(|to| {
            div()
                .id("switching")
                .role(Role::Status)
                .absolute()
                .top(gpui::rems(40. / 16.))
                .left(gpui::rems(72. / 16.))
                .px_3()
                .py_1()
                .rounded_full()
                .bg(rgb(pal().accent))
                .text_color(rgb(pal().on_accent))
                .aria_label(format!("Connecting to {to}…"))
                .child(format!("Connecting to {to}…"))
        });
        let before = window.focused(cx);
        match &mut self.settings_ui {
            Some(ui) => {
                if ui.take_focus(window, cx) {
                    self.settings_back = before;
                }
            }
            None => {
                if let Some(back) = self.settings_back.take() {
                    window.focus(&back, cx);
                }
            }
        }
        let settings = match self.settings_ui {
            Some(_) => Some(self.render_settings(false, cx)),
            None => self.render_left_settings(cx),
        };
        let confirm = (!self.confirm_in_song())
            .then(|| self.render_confirm(window, cx))
            .flatten();
        // GIFs under a dialog stand still (the dialog's own, painted after the second marker, play)
        let covered = self.settings_ui.is_some()
            || self.modal.is_some()
            || self.confirm.is_some()
            || self.dialog_open()
            || self.compose.rich.read(cx).viewer.is_some();
        let overlays = self.render_overlays(window, cx);
        let viewer = rich::viewer_overlay(&self.compose.rich, window, cx);
        let root = div()
            .size_full()
            .relative()
            .bg(rgb(pal().bg))
            .text_color(rgb(pal().text))
            .text_size(crate::widgets::tokens::FS_BASE)
            .line_height(gpui::relative(crate::widgets::tokens::LH))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(Some(true), cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(Some(false), cx)))
            .on_action(cx.listener(|s, _: &ZoomReset, _, cx| s.zoom(None, cx)))
            .on_action(cx.listener(|_, _: &FocusNext, w, cx| crate::widgets::a11y::tab(false, w, cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, w, cx| crate::widgets::a11y::tab(true, w, cx)))
            // any input ends auto idle
            .capture_key_down(cx.listener(|s, e, w, cx| {
                s.people_input();
                let typing = s.typing(w, cx);
                s.ptt_down(e, typing);
            }))
            .capture_key_up(cx.listener(|s, e, _, cx| s.ptt_up(e, cx)))
            .capture_any_mouse_down(cx.listener(|s, _, _, _| s.people_input()))
            .flex()
            .flex_col()
            .child(super::anim::cover(covered))
            .child(crate::widgets::title_bar::title_bar(bar, window))
            .child(div().flex_1().min_h(px(0.)).child(body));
        let share = (in_room && !self.adding)
            .then(|| self.render_share_dialogs(window, cx))
            .flatten();
        // over everything, as today's (its dialogs and pictures shown large included)
        let effects = self.render_effects(window, cx);
        // the person card dims everything, its ⋯ menu (an overlay) over it
        let card = (in_room && !self.adding)
            .then(|| self.render_people_overlays(window, cx))
            .flatten();
        let (dx, dy) = self.notify_ui.fx.shaken();
        let root = Self::on_shortcut_actions(root, cx)
            .children(card)
            .children(share)
            .children(pill)
            .child(super::anim::cover(false))
            .children(settings)
            .children(self.render_signin_hint(cx))
            .children(self.render_whats_new(cx))
            .children(self.render_invited(cx))
            .child(self.announcer.element())
            .children(dialog)
            .children(overlays)
            .children(confirm)
            .children(viewer)
            .children(self.render_notice(cx))
            .children(effects)
            // the screen shake: everything moves together, on the window's own colour
            .relative()
            .left(px(dx))
            .top(px(dy));
        div().size_full().overflow_hidden().bg(rgb(pal().bg)).child(root)
    }
}
