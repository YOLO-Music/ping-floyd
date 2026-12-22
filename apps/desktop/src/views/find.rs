//! The header's search and the composer's GIF picker (#1144): each a dialog with a box that asks the room on Enter and
//! shows what comes back (`ChatVm.search`, `ChatVm.gifs`).
use std::fmt::Write as _;

use gpui::{
    AppContext as _, Context, Focusable as _, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, rgb,
};
use pf_core::Command;
use pf_proto::Search;

use super::{Shell, pal};
use crate::widgets::TextInput;
use crate::widgets::a11y::focus_ring;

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
            TextInput::new(label, placeholder, cx).on_submit(move |q, _, cx| {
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
            "Search",
            move |s, _, cx| {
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
                let rows = found.hits.iter().enumerate().map(|(i, h)| {
                    let label = format!("{} in #{}: {}", h.name, h.channel, h.text);
                    let channel = h.channel.clone();
                    focus_ring(
                        div()
                            .id(("hit", i))
                            .role(Role::Button)
                            .aria_label(SharedString::from(label.clone()))
                            .focusable()
                            .tab_stop(true),
                    )
                    .p_1()
                    .rounded(gpui::rems(6. / 16.))
                    .hover(|d| d.bg(rgb(pal().row)))
                    .child(label)
                    .on_click(cx.listener(move |s, _, w, cx| {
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

    /// The composer's GIF button: trending first, then what's typed; a pick sends its link to the open channel.
    pub(super) fn gif_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // into the open direct message, else the open channel
        let dm = self.dm_open().map(str::to_owned);
        let channel = self.chat.channels.get(self.channel).map(|c| c.name.clone());
        if dm.is_none() && channel.is_none() {
            return;
        }
        self.send_command(Command::Gifs {
            q: String::new(),
            pos: None,
        });
        let input = Self::ask_box(
            "Search GIFs",
            "Search GIFs",
            |s, q| s.send_command(Command::Gifs { q, pos: None }),
            cx,
        );
        let field = input.clone();
        self.open_modal(
            "GIFs",
            move |s, _, cx| {
                let col = div().flex().flex_col().gap_2().child(field.clone());
                let Some(g) = s.chat.gifs.clone() else {
                    return col.into_any_element();
                };
                if let Some(e) = g.error {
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
                if g.results.is_empty() {
                    let say = if g.loading { "Looking…" } else { "No GIFs found." };
                    return col
                        .child(div().text_color(rgb(pal().muted)).child(say))
                        .into_any_element();
                }
                let rich = s.compose.rich.clone();
                let mut grid = div().flex().flex_wrap().gap_2();
                for (i, r) in g.results.iter().enumerate() {
                    let (text, ch, dm) = (gif_text(&r.url, r.w, r.h, &g.q), channel.clone(), dm.clone());
                    let thumb = rich.update(cx, |rich, cx| rich.thumb(&r.preview, 128., 96., cx));
                    grid = grid.child(
                        focus_ring(
                            div()
                                .id(("gif", i))
                                .role(Role::Button)
                                .aria_label(SharedString::from(format!("Send GIF: {}", r.title)))
                                .focusable()
                                .tab_stop(true),
                        )
                        .w(gpui::rems(128. / 16.))
                        .h(gpui::rems(96. / 16.))
                        .rounded(gpui::rems(6. / 16.))
                        .bg(rgb(pal().row))
                        .overflow_hidden()
                        .children(thumb)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(k) = &dm {
                                s.send_dm(k, &text, cx);
                            } else if let Some(channel) = ch.clone() {
                                s.send_command(Command::SendChat {
                                    channel,
                                    text: text.clone(),
                                    reply: None,
                                });
                            }
                            s.close_modal(w, cx);
                        })),
                    );
                }
                col.child(grid).into_any_element()
            },
            window,
            cx,
        );
        window.focus(&input.focus_handle(cx), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::gif_text;

    #[test]
    fn a_gif_link_carries_its_size_and_search() {
        assert_eq!(
            gif_text("https://static.klipy.com/ii/a.gif", Some(200), Some(100), "cat dance"),
            "https://static.klipy.com/ii/a.gif?ww=200&hh=100&gq=cat%20dance"
        );
        assert_eq!(gif_text("https://x/a.gif?k=1", None, None, ""), "https://x/a.gif?k=1");
    }
}
