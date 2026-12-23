//! The header's search and the composer's GIF picker (#1144): each a dialog with a box that asks the room on Enter and
//! shows what comes back (`ChatVm.search`, `ChatVm.gifs`).
use std::fmt::Write as _;

use gpui::{
    AppContext as _, Context, Focusable as _, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, rgb,
};
use pf_core::Command;
use pf_proto::{Search, SearchHit};

use super::stickers::{PICK, SendInto, link_picture, pick_grid, picker_tabs, send_tile};
use super::{Shell, pal};
use crate::widgets::TextInput;
use crate::widgets::a11y::focus_ring;
use crate::widgets::motion::Motion as _;
use crate::widgets::tokens as t;
use gpui::prelude::FluentBuilder as _;

/// `s` as a URL query value.
fn encode(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

/// A KLIPY sticker's message: its link marked so it shows as one (pf-core `chat/sticker.rs`).
fn as_sticker(link: &str) -> String {
    format!("{link}{}st=1", if link.contains('?') { '&' } else { '?' })
}

fn ask_gifs(s: &mut Shell, q: String) {
    s.send_command(Command::Gifs {
        q,
        pos: None,
        stickers: false,
    });
}

fn ask_stickers(s: &mut Shell, q: String) {
    s.send_command(Command::Gifs {
        q,
        pos: None,
        stickers: true,
    });
}

/// A GIF's message: its link with the size and the search it came from, as today's picker sends it.
fn gif_text(url: &str, w: Option<u32>, h: Option<u32>, q: &str) -> String {
    let mut out = url.to_string();
    let mut add = |k: &str, v: String| {
        out.push(if out.contains('?') { '&' } else { '?' });
        let _ = write!(out, "{k}={v}");
    };
    if let (Some(w), Some(h)) = (w, h) {
        add("ww", w.to_string());
        add("hh", h.to_string());
    }
    if !q.is_empty() {
        add("gq", encode(q));
    }
    out
}

impl Shell {
    /// A box that runs `ask` with its text on Enter; focused once the dialog is open.
    fn ask_box(
        label: &'static str,
        placeholder: &'static str,
        ask: fn(&mut Shell, String),
        cx: &mut Context<Self>,
    ) -> gpui::Entity<TextInput> {
        let this = cx.weak_entity();
        cx.new(|cx| {
            TextInput::new(label, placeholder, cx)
                .search()
                .on_submit(move |q, _, cx| {
                    let q = q.to_string();
                    this.update(cx, |s, cx| {
                        ask(s, q);
                        cx.notify();
                    })
                    .ok();
                })
        })
    }

    /// The header's search: messages in this room's channels; a hit opens its channel.
    pub(super) fn search_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = Self::ask_box(
            "Search messages",
            "Search messages",
            |s, q| {
                if !q.trim().is_empty() {
                    s.asked = Some(q.clone());
                    s.send_command(Command::Search(Search {
                        q,
                        from: None,
                        in_: None,
                        has: None,
                        before: None,
                        after: None,
                    }));
                }
            },
            cx,
        );
        let field = input.clone();
        self.asked = None;
        self.open_modal(
            "Search messages",
            move |s, _, cx| {
                s.modal_wide = Some(600.); // `.search-dialog`
                let col = div().flex().flex_col().gap_2().child(field.clone());
                let Some(found) = s.chat.search.clone().filter(|f| Some(&f.q) == s.asked.as_ref()) else {
                    return col.into_any_element();
                };
                if found.loading {
                    return col.child("Searching…").into_any_element();
                }
                if let Some(e) = found.error {
                    return col
                        .child(
                            div()
                                .id("find-error")
                                .role(Role::Alert)
                                .aria_label(e.clone())
                                .text_color(rgb(pal().error))
                                .child(e),
                        )
                        .into_any_element();
                }
                if found.hits.is_empty() {
                    return col
                        .child(div().text_color(rgb(pal().muted)).child("Nothing found."))
                        .into_any_element();
                }
                let said: Vec<_> = (found.hits.iter())
                    .map(|h| s.formatted(&h.text, &hit_key("hit", h), cx))
                    .collect();
                let rows = found.hits.iter().zip(said).enumerate().map(|(i, (h, text))| {
                    let label = format!("{} in #{}: {}", h.name, h.channel, h.text);
                    let channel = h.channel.clone();
                    hit_row(("hit", i), label, h, text, false).on_click(cx.listener(move |s, _, w, cx| {
                        s.close_modal(w, cx);
                        if let Some(c) = s.chat.channels.iter().position(|c| c.name == channel) {
                            s.show_channel(c, cx);
                        }
                    }))
                });
                col.children(rows).into_any_element()
            },
            window,
            cx,
        );
        window.focus(&input.focus_handle(cx), cx);
    }

    #[allow(clippy::too_many_lines)] // one dialog, top to bottom
    /// The composer's GIF button: trending first, then what's typed; a pick sends its link to the open direct message
    /// or channel. Its Stickers tab (#623) lists the room's stickers over KLIPY's.
    pub(super) fn gif_dialog(&mut self, stickers: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dm = self.dm_open().map(|k| SendInto::Dm(k.to_owned()));
        let channel = self
            .chat
            .channels
            .get(self.channel)
            .map(|c| SendInto::Channel(c.name.clone()));
        let Some(into) = dm.or(channel) else {
            return;
        };
        self.send_command(Command::Gifs {
            q: String::new(),
            pos: None,
            stickers,
        });
        let what = if stickers { "Search stickers" } else { "Search GIFs" };
        let input = Self::ask_box(what, what, if stickers { ask_stickers } else { ask_gifs }, cx);
        let field = input.clone();
        self.open_modal(
            if stickers { "Send a sticker" } else { "Send a GIF" },
            move |s, _, cx| {
                s.modal_wide = Some(560.);
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(picker_tabs(stickers, cx))
                    .child(field.clone());
                let g = s.chat.gifs.clone().filter(|g| g.stickers == stickers);
                let mut own = false;
                if stickers {
                    let typed = g.as_ref().map_or("", |g| g.q.as_str());
                    let tiles = s.room_sticker_tiles(&into, typed, cx);
                    own = tiles.is_some();
                    col = col.children(tiles);
                }
                let Some(g) = g else {
                    return col.into_any_element();
                };
                // "GIF search isn't set up" says nothing about the room's own stickers
                let failed = g.error.clone().filter(|_| !stickers);
                if let Some(e) = &failed {
                    col = col.child(
                        div()
                            .id("find-error")
                            .role(Role::Alert)
                            .aria_label(e.clone())
                            // today's sits right under the box
                            .mt(-t::S_2)
                            .text_color(rgb(pal().error))
                            .child(e.clone()),
                    );
                }
                // KLIPY's terms: its name under its results (`.powered`)
                let by = div()
                    .flex()
                    .justify_end()
                    .text_size(t::FS_SM)
                    .text_color(rgb(pal().muted))
                    .child("Powered by KLIPY");
                if g.results.is_empty() {
                    // today's empty `.gif-results` keeps its height; a failed More GIFs keeps what was shown, and a
                    // failed search has nothing else to say
                    let say = (failed.is_none() && (g.loading || !own)).then_some(match (g.loading, stickers) {
                        (true, _) => "Looking…",
                        (false, true) => "No stickers found.",
                        (false, false) => "No GIFs found.",
                    });
                    return col
                        .child(div().min_h(t::u(120.)).text_color(rgb(pal().muted)).children(say))
                        .child(by)
                        .into_any_element();
                }
                let rich = s.compose.rich.clone();
                let mut grid = pick_grid();
                for (i, r) in g.results.iter().enumerate() {
                    let (text, to) = (gif_text(&r.url, r.w, r.h, &g.q), into.clone());
                    if stickers {
                        let label = format!("Send sticker: {}", r.title);
                        let picture = link_picture(&rich, &r.preview, cx);
                        grid = grid.child(send_tile(("gif", i), label, picture, to, as_sticker(&text), cx));
                        continue;
                    }
                    let thumb = rich.update(cx, |rich, cx| rich.thumb(&r.preview, PICK, PICK, cx));
                    grid = grid.child(
                        focus_ring(
                            div()
                                .id(("gif", i))
                                .role(Role::Button)
                                .aria_label(SharedString::from(format!("Send GIF: {}", r.title)))
                                .focusable()
                                .tab_stop(true),
                        )
                        .size(t::u(PICK))
                        .rounded(t::R_MD)
                        .bg(rgb(pal().raised))
                        .overflow_hidden()
                        .children(thumb)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.post(&to, &text, cx);
                            s.close_modal(w, cx);
                        }))
                        .hover_ease(|s| s.shadow(t::elev_2()))
                        .lift(-1.),
                    );
                }
                // a button, not endless scrolling: each page is a KLIPY search, and those are rationed (`.gif-more`)
                let more = (g.loading || g.next.is_some()).then(|| {
                    let label = match (g.loading, stickers) {
                        (true, _) => "Loading…",
                        (false, true) => "More stickers",
                        (false, false) => "More GIFs",
                    };
                    let (q, pos) = (g.q.clone(), g.next.clone());
                    crate::widgets::button::quiet("gif-more", label)
                        .py(t::u(10.))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if pos.is_some() {
                                s.focus_modal(w, cx);
                                s.send_command(Command::Gifs {
                                    q: q.clone(),
                                    pos: pos.clone(),
                                    stickers,
                                });
                                cx.notify();
                            }
                        }))
                });
                col.child(grid).children(more).child(by).into_any_element()
            },
            window,
            cx,
        );
        window.focus(&input.focus_handle(cx), cx);
    }
}

impl Shell {
    /// A found message's words as the chat draws them (chat.ts `formatText`): markdown, spoilers hidden, no file tag.
    pub(super) fn formatted(&self, text: &str, key: &str, cx: &mut gpui::App) -> gpui::AnyElement {
        let names: Vec<&str> = self.people.members.iter().map(|p| p.name.as_str()).collect();
        let me = (self.people.members.iter().find(|p| p.is_me)).map_or("", |p| p.name.as_str());
        let bc = super::rich::BodyCtx {
            at: None,
            chat: &self.chat,
            names: pf_core::chat::Names { me, members: &names },
        };
        super::rich::words(pf_core::chat::tools::untagged(text), key, &bc, &self.compose.rich, cx)
    }
}

/// What a hit's words keep their uncovered spoilers under: the message, not its place in the list, or the next
/// search's hit there would show uncovered.
pub(super) fn hit_key(list: &str, h: &SearchHit) -> String {
    // a hit carries no id; who said what when, and where, is the message
    format!("{list}-{}-{}-{}", h.channel, h.ts.0, h.name)
}

/// Today's `.search-results li`, for search and the mentions inbox; a mention you hadn't seen is tinted.
pub(super) fn hit_row(
    id: impl Into<gpui::ElementId>,
    label: String,
    h: &SearchHit,
    text: gpui::AnyElement,
    new: bool,
) -> gpui::Stateful<gpui::Div> {
    focus_ring(super::chat::card_row(id, label))
        .border_1()
        .border_color(gpui::transparent_black())
        .when(new, |d| d.border_color(rgb(pal().accent)).bg(rgb(pal().raised)))
        .child(div().text_size(t::FS_SM).text_color(rgb(pal().muted)).child(format!(
            "# {} · {} · {}",
            h.channel,
            h.name,
            super::time::dated(&h.ts, false)
        )))
        .child(div().mt(t::S_1).min_w_0().child(text))
}

#[cfg(test)]
mod tests {
    use super::{SearchHit, gif_text, hit_key};
    use pf_proto::Ms;

    #[test]
    fn a_hit_keeps_its_own_key_in_any_search() {
        let hit = |channel: &str, ts| SearchHit {
            channel: channel.into(),
            name: "Jo".into(),
            text: "||x||".into(),
            ts: Ms(ts),
        };
        assert_eq!(hit_key("hit", &hit("general", 1)), hit_key("hit", &hit("general", 1)));
        assert_ne!(hit_key("hit", &hit("general", 1)), hit_key("hit", &hit("general", 2)));
        assert_ne!(hit_key("hit", &hit("general", 1)), hit_key("hit", &hit("random", 1)));
    }

    #[test]
    fn a_gif_link_carries_its_size_and_search() {
        assert_eq!(
            gif_text("https://static.klipy.com/ii/a.gif", Some(200), Some(100), "cat dance"),
            "https://static.klipy.com/ii/a.gif?ww=200&hh=100&gq=cat%20dance"
        );
        assert_eq!(gif_text("https://x/a.gif?k=1", None, None, ""), "https://x/a.gif?k=1");
    }
}
