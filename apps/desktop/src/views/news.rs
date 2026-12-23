//! What's new (#960): the pill over your row after an update, and the dialog of releases with their grouped notes
//! (today's `whats-new-pill`, `#whats-new`). The notes are `renderer/whats-new.json`, built in: offline too.
use std::collections::HashMap;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder as _, rgb, rgba,
};
use semver::Version;
use serde::Deserialize;

use super::{Shell, pal};
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::icon_btn;
use crate::widgets::motion::Motion as _;
use crate::widgets::tokens as t;

const NOTES: &str = include_str!("../../../../renderer/whats-new.json");
/// The order `scripts/changelog.js` writes a release's groups in; `""` is what has none.
const GROUPS: [&str; 4] = ["", "New", "Better", "Fixed"];

#[derive(Debug, Deserialize)]
struct Release {
    version: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    groups: HashMap<String, Vec<String>>,
}

/// Today's `notesSince`: none newer than this build (`mine`; `None` in a dev build: all), and from the pill only those
/// since the version you came from; the newest one if that leaves none. `all` is newest first.
fn since<'a>(all: &'a [Release], mine: Option<&Version>, from: Option<&Version>) -> Vec<&'a Release> {
    let v = |r: &Release| Version::parse(&r.version).ok();
    let newer = |r: &Release, than: Option<&Version>| than.is_some_and(|t| v(r).is_some_and(|v| v > *t));
    let have: Vec<_> = all.iter().filter(|r| !newer(r, mine)).collect();
    let new: Vec<_> = (have.iter().copied())
        .filter(|r| from.is_none_or(|_| newer(r, from)))
        .collect();
    if new.is_empty() {
        have.into_iter().take(1).collect()
    } else {
        new
    }
}

impl Shell {
    /// The pill in the sidebar's foot: "Updated to X · What's new" and ×.
    pub(super) fn whats_new_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = format!("Updated to {} · What's new", self.whats_new.as_ref()?.version);
        let p = pal();
        let open = focus_ring(div().id("whats-new-open").rounded_full())
            .role(Role::Button)
            .aria_label(text.clone())
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .flex_1()
            .min_w(gpui::px(0.))
            .truncate()
            .py(t::S_1)
            .pl(t::S_3)
            .pr(t::S_1)
            .text_size(t::FS_SM)
            .text_color(rgb(p.text_2))
            .child(text)
            .on_click(cx.listener(|s, _, w, cx| s.open_whats_new(w, cx)))
            .hover_ease(move |s| s.text_color(rgb(p.text)));
        let dismiss = icon_btn("whats-new-x", "x", "Dismiss what's new", None)
            .size(t::u(26.))
            .rounded_full()
            .on_click(cx.listener(|s, _, _, cx| s.whats_new_seen(cx)));
        Some(
            div()
                .flex()
                .items_center()
                .mb(t::u(6.))
                .border_1()
                .border_color(rgba(p.line_2))
                .rounded_full()
                .child(open)
                .child(dismiss)
                .into_any_element(),
        )
    }

    fn whats_new_seen(&mut self, cx: &mut Context<Self>) {
        if self.whats_new.take().is_some() {
            self.updater.mark_seen(&self.settings);
        }
        cx.notify();
    }

    /// From the pill, the releases since the version you came from; from User settings, all there are.
    pub(super) fn open_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.whats_new.as_ref().and_then(|n| Version::parse(&n.from).ok());
        self.whats_new_seen(cx);
        let mine = self.updater.version().and_then(|v| Version::parse(&v).ok());
        let all: Vec<Release> = serde_json::from_str(NOTES).unwrap_or_default();
        let body = move |s: &mut Shell, _: &mut Window, _: &mut Context<Shell>| {
            s.modal_wide = Some(520.);
            s.modal_light = true; // today's `closedby="any"`
            notes(&since(&all, mine.as_ref(), from.as_ref()))
        };
        self.open_modal("What's new", body, window, cx);
    }
}

fn notes(releases: &[&Release]) -> AnyElement {
    let p = pal();
    if releases.is_empty() {
        return div()
            .text_color(rgb(p.muted))
            .child("No release notes here yet.")
            .into_any_element();
    }
    let release = |(i, r): (usize, &&Release)| {
        let groups = GROUPS.iter().filter_map(|g| Some((g, r.groups.get(*g)?)));
        div()
            .flex()
            .flex_col()
            .when(i > 0, |d| {
                d.mt(t::S_4).pt(t::S_4).border_t_1().border_color(rgba(p.line))
            })
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(t::u(8.))
                    .child(
                        div()
                            .text_size(t::u(17.55)) // an h3's own 1.17em
                            .font_weight(FontWeight::BOLD)
                            .child(r.version.clone()),
                    )
                    .child(div().text_size(t::FS_SM).text_color(rgb(p.muted)).child(r.date.clone())),
            )
            .children(groups.map(|(g, items)| {
                let head = (!g.is_empty()).then(|| {
                    div()
                        .mt(t::S_3)
                        .mb(t::S_1)
                        .text_size(t::FS_SM)
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(p.text_2))
                        .child(*g)
                });
                let list = items.iter().enumerate().map(|(n, item)| {
                    div()
                        .flex()
                        .when(n > 0, |d| d.mt(t::S_1))
                        // a disc, in the list's 20 px indent
                        .child(
                            div()
                                .w(t::u(20.))
                                .flex_none()
                                .pt(t::u(8.))
                                .pl(t::u(2.))
                                .child(div().size(t::u(6.)).rounded_full().bg(rgb(p.text))),
                        )
                        .child(div().flex_1().min_w(gpui::px(0.)).child(item.clone()))
                });
                div()
                    .flex()
                    .flex_col()
                    .line_height(gpui::relative(1.45))
                    .children(head)
                    .children(list)
            }))
    };
    // a text node of its own per release, so a screen reader reads them in turn
    div()
        .id("whats-new-list")
        .flex()
        .flex_col()
        .children(releases.iter().enumerate().map(release))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(version: &str) -> Release {
        Release {
            version: version.into(),
            date: String::new(),
            groups: HashMap::new(),
        }
    }

    fn versions(r: &[&Release]) -> Vec<String> {
        r.iter().map(|r| r.version.clone()).collect()
    }

    #[test]
    fn the_dialog_shows_what_todays_does() {
        let all = [rel("0.11.0"), rel("0.10.0"), rel("0.9.0")];
        let v = |s: &str| Version::parse(s).unwrap();
        assert_eq!(versions(&since(&all, None, None)), ["0.11.0", "0.10.0", "0.9.0"]);
        // none newer than this build, and 0.10 is after 0.9
        assert_eq!(
            versions(&since(&all, Some(&v("0.10.0")), Some(&v("0.9.0")))),
            ["0.10.0"]
        );
        assert_eq!(
            versions(&since(&all, Some(&v("1.0.0")), Some(&v("0.11.0")))),
            ["0.11.0"]
        );
    }

    #[test]
    fn the_shipped_notes_parse() {
        let all: Vec<Release> = serde_json::from_str(NOTES).unwrap();
        assert!(!all.is_empty());
        for r in &all {
            assert!(r.groups.keys().all(|g| GROUPS.contains(&g.as_str())), "{:?}", r.version);
        }
    }
}
