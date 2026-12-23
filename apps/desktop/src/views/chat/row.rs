//! One message's row in the channel: its head, body, poll and tools.
use super::select::{At, Part, recolor, seg, words};
use super::*;
use crate::widgets::motion::{Ease, T_1, T_2};
use crate::widgets::tokens::{self as t, u};
use crate::widgets::tooltip::tip;
use crate::widgets::{Enter, Motion as _};
use gpui::rgba;

/// CSS `ease-out`, the flash's curve.
const CSS_EASE_OUT: Ease = Ease::css(0., 0., 0.58, 1.);

/// A date line, or the red New one: `.messages li.divider` (the row's top margin is in the padding).
fn divider(id: impl Into<gpui::ElementId>, text: String, new: bool) -> AnyElement {
    let p = pal();
    let line = if new { rgb(p.red) } else { rgba(p.line_2) };
    let rule = || div().flex_1().h(px(1.)).bg(line);
    let label = if new {
        div()
            .px(u(6.))
            .rounded(t::R_XS)
            .bg(rgb(p.red))
            .text_color(rgb(p.on_accent))
            .text_size(t::FS_XS)
            .font_weight(gpui::FontWeight::BOLD)
            .child(crate::widgets::lettering::spaced(text.to_uppercase(), 0.02))
    } else {
        div().child(text.clone())
    };
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text)
        .w_full()
        .flex()
        .items_center()
        .gap(t::S_2)
        .px(t::S_4)
        .pt(if new { t::S_2 } else { t::S_4 })
        .text_size(t::FS_SM)
        .line_height(u(16.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(p.muted))
        .child(rule())
        .child(label)
        .when(!new, |d| d.child(rule()))
        .into_any_element()
}

/// The top of a channel or a direct message (chat.js `channelStart`): a 68 px disc, the welcome, what this is.
pub(in crate::views) fn channel_start(disc: impl IntoElement, title: String, line: String) -> gpui::Div {
    let p = pal();
    div()
        .flex()
        .flex_col()
        .child(div().mb(t::S_2).flex().child(disc))
        .child(
            div()
                .mb(t::S_1)
                .text_size(t::FS_2XL)
                .line_height(gpui::relative(t::LH_TIGHT))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(p.header()))
                .child(title),
        )
        .child(div().text_color(rgb(p.muted)).child(line))
}

fn hash_start(name: &str) -> AnyElement {
    let p = pal();
    let disc = div()
        .size(u(68.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(p.row))
        .child(crate::widgets::icon("hash", 40., rgb(p.text)));
    channel_start(
        disc,
        format!("Welcome to #{name}!"),
        format!("This is the start of the #{name} channel."),
    )
    .id("channel-start")
    .px(t::S_4)
    .pt(t::S_4)
    .pb(t::S_2)
    .into_any_element()
}

pub(super) fn render_row(ctx: &Rc<RowCtx>, i: usize, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(ch) = ctx.chat.channels.get(ctx.channel) else {
        return div().into_any_element();
    };
    match ctx.rows.get(i) {
        Some(Row::Start) => hash_start(&ch.name),
        Some(Row::Day(ts)) => divider(("day", i), time::long_date(ts), false),
        Some(Row::New) => divider("new-line", "New".into(), true),
        Some(Row::Message { index, cont }) => {
            let divided = i > 0 && matches!(ctx.rows.get(i - 1), Some(Row::Day(_) | Row::New));
            ch.messages.get(*index).map_or_else(
                || div().into_any_element(),
                |m| message_row(ctx, &ch.name, (*index, m), (*cont, divided), window, cx),
            )
        }
        None => div().into_any_element(),
    }
}

/// The line over a message: who, when, and whether it was pinned or edited. The song's chat draws it too.
pub(in crate::views) fn message_head(by: impl IntoElement, m: &MessageVm, at: Option<&At>) -> gpui::Div {
    let color = if m.mentions_me { pal().text_2 } else { pal().muted };
    let by = match at {
        Some(at) => at.boxed(seg::NAME, m.name.len(), by),
        None => by.into_any_element(),
    };
    div()
        .flex()
        .items_baseline()
        .gap(t::S_2)
        .child(by)
        .child(when(&m.key, &m.ts, at).text_size(t::FS_SM).text_color(rgb(color)))
        // `.edited, .pinned-mark { margin-left: 6px }`
        .children(marks(m, at).map(|d| d.ml(u(-2.))))
}

/// A message's time: the whole date on hover.
fn when(key: &str, ts: &pf_proto::Ms, at: Option<&At>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("time-{key}")))
        .font_features(crate::views::rich::tabular())
        .tooltip(tip(time::full(ts)))
        .child(words(at, seg::TIME, time::clock(ts)))
}

/// The pin mark and "(edited)", in today's order, or neither.
fn marks(m: &MessageVm, at: Option<&At>) -> Option<gpui::Div> {
    let muted = rgb(pal().muted);
    (m.edited || m.pinned).then(|| {
        div()
            .flex()
            .items_center()
            .gap(u(6.))
            .text_size(t::FS_XS)
            .text_color(muted)
            .when(m.pinned, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("pinned-{}", m.key)))
                        .role(Role::Image)
                        .aria_label("Pinned")
                        .tooltip(tip("Pinned"))
                        .child(crate::widgets::icon("pin", 13., muted)),
                )
            })
            .when(m.edited, |d| d.child(words(at, seg::EDITED, "(edited)")))
    })
}

/// The rainbow behind the party's message (`.messages li.beth`: six colours at a fifth, left to right), as five
/// two-colour parts.
pub(in crate::views) fn rainbow() -> gpui::Div {
    let colors = [0xe4_0303, 0xff_8c00, 0xff_ed00, 0x00_8026, 0x00_4dff, 0x75_0787];
    div()
        .debug_selector(|| "party-rainbow".into())
        .absolute()
        .inset_0()
        .flex()
        .children(colors.windows(2).map(|pair| {
            let stop = |c: u32, at| gpui::linear_color_stop(gpui::rgba((c << 8) | 0x33), at);
            div()
                .flex_1()
                .h_full()
                .bg(gpui::linear_gradient(90.0, stop(pair[0], 0.0), stop(pair[1], 1.0)))
        }))
}

/// The line over a reply: a hook, who was answered, and one line of what they said.
/// What a reply's quote says: the original as it is now while it's loaded, else what was sent with the reply.
fn quoted(chat: &ChatVm, key: &str, r: &pf_proto::Reply) -> String {
    let ch = chat.channels.iter().find(|c| c.messages.iter().any(|m| m.key == key));
    let loaded = ch.map_or(&[][..], |c| &c.messages);
    let text = match loaded.iter().find(|m| m.id.as_ref() == Some(&r.id)) {
        Some(now) => pf_core::chat::tools::quote_text(&now.text),
        // newer than the oldest loaded, so it would be here
        None if loaded
            .iter()
            .find_map(|m| m.id.as_ref())
            .is_some_and(|first| r.id.0 > first.0) =>
        {
            "Original message was deleted".to_owned()
        }
        None => r.text.clone(),
    };
    text.replace('\n', " ")
}

fn reply_quote(key: &str, r: &pf_proto::Reply, text: String, at: At, this: WeakEntity<Shell>) -> impl IntoElement {
    let p = pal();
    let id = r.id.clone();
    div()
        .id(SharedString::from(format!("quote-{key}")))
        .role(Role::Button)
        .aria_label("Show the message this replies to")
        .tooltip(tip("Show the message this replies to"))
        .cursor_pointer()
        .relative()
        .w_full()
        .flex()
        .mb(u(2.))
        .pl(t::S_4)
        .text_size(t::FS_MD)
        .text_color(rgb(p.muted))
        .child(
            div()
                .absolute()
                .left(u(3.))
                .top(u(10.))
                .w(u(11.)) // 9 x 7 and its borders: a ::before has no border-box
                .h(u(9.))
                .border_t_2()
                .border_l_2()
                .rounded_tl(t::R_XS)
                .border_color(rgb(p.secondary)),
        )
        .child(
            div()
                .flex_none()
                .mr(u(6.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(words(Some(&at), seg::REPLY, r.name.clone())),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(words(Some(&at), seg::REPLY + 1, text)),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            if !at.dragged() {
                this.update(cx, |s, cx| s.jump_to(&id, cx)).ok();
            }
        })
}

/// A band over the whole row, behind its text.
fn band(color: impl Into<gpui::Hsla>) -> gpui::Div {
    div().absolute().inset_0().bg(color.into())
}

/// The 2 px bar down a row's left edge (a mention, a recalled message).
fn bar(color: u32) -> gpui::Div {
    div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(rgb(color))
}

#[allow(clippy::too_many_lines)] // one row's parts in reading order; splitting it only moves the lines
#[allow(clippy::many_single_char_names)] // m, p, t, k, c: message, palette, shell, key, channel
pub(super) fn message_row(
    ctx: &Rc<RowCtx>,
    channel: &str,
    (index, m): (usize, &MessageVm),
    (cont, divided): (bool, bool),
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = pal();
    let key = m.key.clone();
    let lit = ctx.selected.as_deref() == Some(&key);
    let hovered = ctx.hovered.as_deref() == Some(&key);
    let recalled = ctx.recalled.as_deref() == Some(&key);
    let this = ctx.this.clone();
    let at = ctx.select.row(index, &key);
    // the mention's amber (8%, 12% under the pointer), else the hover band
    let bg = if m.mentions_me {
        Some(rgba(p.mention << 8 | if lit || hovered { 0x1f } else { 0x14 }))
    } else {
        (lit || hovered || recalled).then(|| rgb(p.hover))
    };
    let mut row = div()
        .id(SharedString::from(format!("msg-{key}")))
        .role(Role::ListItem)
        .aria_label(SharedString::from(format!(
            "{}: {}",
            m.name,
            pf_core::chat::tools::untagged(&m.text)
        )))
        .relative()
        // the whole width: the hover band and its toolbar don't depend on how long the text is
        .w_full()
        .pl(u(72.))
        .pr(t::S_4)
        .pt(u(if cont { 2. } else { 4. }))
        .pb(u(2.))
        .flex()
        .flex_col()
        .when_some(bg, gpui::Styled::bg)
        // the message that set off the party
        .children(m.id.as_ref().filter(|id| ctx.rainbows.contains(id)).map(|_| rainbow()))
        .children((m.mentions_me || recalled).then(|| bar(if recalled { p.accent } else { p.mention })))
        .children(flash(ctx, &key, window, cx))
        .on_hover({
            let (t, k) = (this.clone(), key.clone());
            move |on, _, cx| {
                t.update(cx, |s, cx| {
                    if *on {
                        s.hovered = Some(k.clone());
                    } else if s.hovered.as_deref() == Some(&k) {
                        s.hovered = None;
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .on_mouse_down(MouseButton::Right, {
            let (t, k) = (this.clone(), key.clone());
            move |e, w, cx| {
                t.update(cx, |s, cx| s.message_menu(&k, e.position, w, cx)).ok();
            }
        })
        .on_click({
            let (t, k, channel, id) = (this.clone(), key.clone(), channel.to_owned(), m.id.clone());
            move |e, w, cx| {
                t.update(cx, |s, cx| {
                    // Alt + click marks the channel unread from here, as today
                    if e.modifiers().alt
                        && let Some(id) = id.clone()
                    {
                        s.mark_unread(channel.clone(), id);
                    }
                    s.selected_key = Some(k.clone());
                    w.focus(&s.messages_focus, cx);
                    cx.notify();
                })
                .ok();
            }
        });
    if let Some(r) = &m.reply {
        let text = quoted(&ctx.chat, &key, r);
        row = row.child(reply_quote(&key, r, text, at.clone(), this.clone()));
    }
    if !cont {
        // the picture stays at the row's top, over the reply's line too
        let top = if m.reply.is_some() { 2. - 13. * t::LH - 2. } else { 2. };
        let ink = at.ink(seg::NAME, &m.name);
        let who = (m.from.as_ref(), m.name.as_str(), ink);
        let by = crate::views::people::byline(&ctx.people.members, who, &key, this.clone(), top);
        row = row.child(message_head(by, m, Some(&at)));
    } else if hovered || lit {
        // a message under the one before: its time in the gutter
        row = row.child(
            when(&key, &m.ts, None)
                .absolute()
                .left_0()
                .top(u(5.))
                .w(u(72.))
                .flex()
                .justify_center()
                .text_size(t::FS_XS)
                .text_color(rgb(if m.mentions_me { p.text_2 } else { p.muted })),
        );
    }
    // a follow-on line's marks have no head to sit in: a line of their own over the words
    if cont {
        row = row.children(marks(m, Some(&at)).map(|d| d.ml(u(6.)).h(u(20.))));
    }
    if let Some(f) = &m.fwd {
        let name = gpui::HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            ..gpui::HighlightStyle::default()
        };
        let said = format!("Forwarded from {} in #{}", f.name, f.channel);
        let from = "Forwarded from ".len();
        row = row.child(
            div()
                .id(SharedString::from(format!("fwd-{key}")))
                .tooltip(tip(time::exact(&f.ts)))
                .flex()
                .items_center()
                .gap(t::S_1)
                .text_size(t::FS_SM)
                .text_color(rgb(p.muted))
                .child(crate::widgets::icon("forward", 14., rgb(p.muted)))
                .child({
                    let mut runs = vec![(from..from + f.name.len(), name)];
                    if let Some(sel) = at.selected(seg::FWD, &said)
                        && let Some(color) = crate::palette::selection().1
                    {
                        runs = recolor(runs, &sel, color);
                    }
                    let styled = gpui::StyledText::new(said).with_highlights(runs);
                    let layout = styled.layout().clone();
                    at.mark(seg::FWD, 0, layout, styled.into_any_element())
                }),
        );
    }
    if ctx.editing.as_deref() == Some(&key) {
        row = row.child(
            div()
                .mt(t::S_1)
                // its own text is what a drag in it selects
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_action({
                    let t = this.clone();
                    move |_: &editor::Escape, _, cx| {
                        t.update(cx, |s, cx| {
                            s.editing = None;
                            s.focus = Some(crate::views::Focus::Message);
                            cx.notify();
                        })
                        .ok();
                    }
                })
                .child(div().rounded(t::R_MD).bg(rgb(p.input)).child(ctx.edit.clone()))
                .child(crate::views::composer::format_bar(
                    "edit-format-bar",
                    &ctx.edit,
                    ctx.edit_marks,
                    ctx.edit.read(cx).block_lang(),
                    &ctx.this,
                    true,
                )),
        );
    } else {
        // a picture-only or card message has no text: its margin goes with it
        // a poll's text is for older apps, a file's and a riff's lines are their cards: today's page draws no line
        if m.poll.is_none() && m.file.is_none() && (m.riff.is_none() || !m.text.is_empty()) {
            row = row.child(div().when(!cont, |d| d.mt(u(2.))).child(body(ctx, m, at.clone(), cx)));
        }
    }
    if let Some(poll) = &m.poll {
        let t = this.clone();
        let send = move |c, cx: &mut App| {
            t.update(cx, |s, _| s.send_command(c)).ok();
        };
        row = row.child(div().mt(t::S_1).child(poll_card(send, channel, m, poll, Some(&at))));
    }
    if let Some(r) = &m.riff {
        // a drag on a player seeks, it doesn't select
        let card = crate::views::player::riff_card(r, &ctx.riff, &key, &this);
        row = row.child(
            // `.riff { width: fit-content }`
            div()
                .flex()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card),
        );
    }
    if let Some(f) = &m.file {
        row = row.child(crate::views::files::file_card(
            m,
            f,
            &ctx.files,
            &this,
            hovered || lit,
            window,
            cx,
        ));
    }
    if !m.reactions.is_empty() {
        row = row.child(reactions(ctx, m, &at, cx));
    }
    if m.delivery == Delivery::Failed {
        let (t, k, c) = (this.clone(), key.clone(), channel.to_owned());
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(u(6.))
                .text_size(t::FS_MD)
                .text_color(rgb(p.error))
                .child("Not sent")
                .child(
                    crate::widgets::a11y::focus_ring(div().id("retry"))
                        .role(Role::Button)
                        .aria_label("Retry")
                        .focusable()
                        .tab_stop(true)
                        .px(u(6.))
                        .rounded(t::R_XS)
                        .cursor_pointer()
                        .text_color(rgb(p.link))
                        .child("Retry")
                        .on_click(move |_, _, cx| {
                            t.update(cx, |s, _| {
                                s.send_command(Command::Retry {
                                    channel: c.clone(),
                                    key: k.clone(),
                                });
                            })
                            .ok();
                        }),
                ),
        );
    }
    if (hovered || lit) && m.id.is_some() && ctx.editing.as_deref() != Some(&key) {
        row = row.child(tools_bar(ctx, m, divided));
    }
    // a new group stands 16 px off the one before (8 under a date line); outside the hover band
    let gap = match (cont, divided) {
        (_, true) => 8.,
        (false, false) => 16.,
        (true, false) => 0.,
    };
    let row = if ctx.arrived.contains(&key) {
        row.enter(Enter::Settle, T_2).into_any_element()
    } else {
        row.into_any_element()
    };
    div().w_full().pt(u(gap)).child(row).into_any_element()
}

/// A jumped-to message's blue, fading over 2 s (`.messages li.flash`; still with reduced motion).
fn flash(ctx: &RowCtx, key: &str, window: &mut Window, cx: &App) -> Option<gpui::Div> {
    let (at_key, at) = ctx.flash.as_ref()?;
    let x = crate::widgets::motion::now(cx).duration_since(*at).as_secs_f32() / FLASH.as_secs_f32();
    if at_key != key || x >= 1. {
        return None;
    }
    let left = if cx.reduce_motion() {
        0.3
    } else {
        window.request_animation_frame();
        0.35 * (1. - CSS_EASE_OUT.at(x))
    };
    let mut c: gpui::Hsla = rgb(0x0058_65f2).into();
    c.a = left;
    Some(band(c))
}

#[allow(clippy::many_single_char_names)] // m, p, t, k, c: message, palette, shell, key, channel
/// The chips under a message; your own click's chip pops as it comes back.
fn reactions(ctx: &RowCtx, m: &MessageVm, at: &At, cx: &mut App) -> gpui::Div {
    let p = pal();
    let mut chips = div().flex().flex_wrap().gap(t::S_1).mt(t::S_1);
    for (i, r) in (0..).zip(&m.reactions) {
        let dragged = at.clone();
        let (t, k, e) = (ctx.this.clone(), m.key.clone(), r.emoji.clone());
        let pop = r.mine
            && ctx
                .popped
                .as_ref()
                .is_some_and(|(key, emoji)| *key == m.key && *emoji == r.emoji);
        let count = r.who.len().to_string();
        let mut chip =
            crate::widgets::a11y::focus_ring(div().id(SharedString::from(format!("react-{}-{}", m.key, r.emoji))))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("{} {}", r.emoji, r.who.join(", "))))
                .tooltip(tip(r.who.join(", ")))
                .aria_toggled(r.mine.into())
                .focusable()
                .cursor_pointer()
                .h(u(24.))
                .px(t::S_2)
                .rounded(t::R_MD)
                .border_1()
                .border_color(if r.mine {
                    rgb(p.accent).into()
                } else {
                    gpui::transparent_black()
                })
                .bg(if r.mine {
                    rgba(p.accent << 8 | 0x26)
                } else {
                    rgb(p.raised)
                })
                .flex()
                .items_center()
                .justify_center()
                .text_size(t::FS_MD)
                .font_features(crate::views::rich::tabular())
                // selected as its words are, over the chip's own ground
                .child(
                    at.boxed(
                        seg::REACT + i,
                        reaction_text(r).len(),
                        div()
                            .when_some(at.ink(seg::REACT + i, &reaction_text(r)), Styled::text_color)
                            .flex()
                            .items_center()
                            .child(
                                crate::views::rich::emoji_picture(&ctx.rich, &r.emoji, &ctx.chat.emoji, 16., cx)
                                    .unwrap_or_else(|| {
                                        crate::widgets::lettering::emoji(r.emoji.clone(), 13.).into_any_element()
                                    }),
                            )
                            // today's chip is one line of text: a space between, no gap
                            .child(format!(" {count}")),
                    ),
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if dragged.dragged() {
                        return;
                    }
                    t.update(cx, |s, cx| s.react(&k, &e, cx)).ok();
                });
        if pop {
            // pf-pop needs a set width: padding, emoji, gap and tabular digits
            chip = chip.w(u(38. + 8. * count.len() as f32));
        }
        let chip = if r.mine {
            chip.hover_ease(|s| s)
        } else {
            chip.hover_ease(move |s| s.border_color(rgba(p.line_2)))
        };
        chips = chips.child(if pop { chip.enter(Enter::Pop, T_2) } else { chip });
    }
    chips
}

/// The members' names and yours, for the mentions in a body.
fn mention_names(people: &pf_core::PeopleVm) -> (Vec<&str>, &str) {
    let names = people.members.iter().map(|p| p.name.as_str()).collect();
    let me = people.members.iter().find(|p| p.is_me).map_or("", |p| p.name.as_str());
    (names, me)
}

/// The message's markdown, pictures and card (rich.rs): dimmed while pending.
pub(super) fn body(ctx: &RowCtx, m: &MessageVm, at: At, cx: &mut App) -> AnyElement {
    let (names, me) = mention_names(&ctx.people);
    let bc = crate::views::rich::BodyCtx {
        at: Some(at),
        chat: &ctx.chat,
        names: pf_core::chat::Names { me, members: &names },
    };
    let b = crate::views::rich::message_body(m, &bc, &ctx.rich, cx);
    if m.delivery == Delivery::Pending {
        return div().text_color(rgb(pal().text_2)).child(b).into_any_element();
    }
    b
}

/// A message as it's copied: what its row draws, in that order.
pub(super) fn parts(
    m: &MessageVm,
    cont: bool,
    chat: &ChatVm,
    people: &pf_core::PeopleVm,
    rich: &crate::views::rich::Rich,
) -> Vec<Part> {
    let (names, me) = mention_names(people);
    let bc = crate::views::rich::BodyCtx {
        at: None,
        chat,
        names: pf_core::chat::Names { me, members: &names },
    };
    let mut out = Vec::new();
    if let Some(r) = &m.reply {
        out.push(Part::new(seg::REPLY, r.name.clone()));
        out.push(Part::new(seg::REPLY + 1, quoted(chat, &m.key, r)).glued(""));
    }
    // today's copy runs the name and the time together
    if !cont {
        out.push(Part::new(seg::NAME, m.name.clone()));
        out.push(Part::new(seg::TIME, time::clock(&m.ts)).glued(""));
    }
    if m.edited {
        let edited = Part::new(seg::EDITED, "(edited)");
        out.push(if cont { edited } else { edited.glued("") });
    }
    if let Some(f) = &m.fwd {
        out.push(Part::new(
            seg::FWD,
            format!("Forwarded from {} in #{}", f.name, f.channel),
        ));
    }
    out.extend(rich.parts(m, &bc));
    card_parts(m, &mut out);
    out
}

/// The poll's and the reactions' words, under a channel's message or the song chat's.
pub(in crate::views) fn card_parts(m: &MessageVm, out: &mut Vec<Part>) {
    if let Some(p) = &m.poll {
        out.push(Part::new(seg::POLL, p.question.clone()));
        for (i, o) in (0..).zip(&p.options) {
            out.push(Part::new(seg::POLL + 1 + 2 * i, o.text.clone()));
            out.push(Part::new(seg::POLL + 2 + 2 * i, o.who.len().to_string()));
        }
        out.push(Part::new(seg::POLL_FOOT, poll_foot(p)));
    }
    for (i, r) in (0..).zip(&m.reactions) {
        out.push(Part::new(seg::REACT + i, reaction_text(r)));
    }
}

fn reaction_text(r: &pf_core::ReactionVm) -> String {
    format!("{} {}", r.emoji, r.who.len())
}

fn poll_foot(p: &PollVm) -> String {
    let total: usize = p.options.iter().map(|o| o.who.len()).sum();
    let foot = format!("{total} vote{}", if total == 1 { "" } else { "s" });
    match &p.ends {
        _ if p.closed => foot + " · closed",
        Some(e) => format!("{foot} · closes {}", time::short(e)),
        None => foot,
    }
}

/// A poll and its votes; `send` takes the vote. The song's chat draws it too.
#[allow(clippy::too_many_lines)] // one card, top to bottom
pub(in crate::views) fn poll_card(
    send: impl Fn(Command, &mut App) + Clone + 'static,
    channel: &str,
    m: &MessageVm,
    p: &PollVm,
    at: Option<&At>,
) -> AnyElement {
    let p_ = pal();
    let total: usize = p.options.iter().map(|o| o.who.len()).sum();
    let mut card = div()
        .max_w(u(420.))
        .px(t::S_3)
        .py(u(10.))
        .rounded(t::R_MD)
        .border_1()
        .border_color(rgba(p_.line))
        .bg(rgb(p_.raised))
        .flex()
        .flex_col()
        // `.messages p`'s margin wins over the poll's own: 2 px over the question and the count, none under
        .child(
            div()
                .mt(u(2.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(words(at, seg::POLL, p.question.clone())),
        );
    for (i, o) in p.options.iter().enumerate() {
        let n = o.who.len();
        let pct = if total == 0 { 0. } else { n as f32 / total as f32 };
        let i32_ = u32::try_from(i).unwrap_or(0);
        let mine = p.my_vote == Some(i32_);
        let (send, channel, id) = (send.clone(), channel.to_owned(), m.id.clone());
        let selector = format!("poll-{}-{i}", m.key);
        let mut opt = crate::widgets::a11y::focus_ring(div().id(SharedString::from(selector.clone())))
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{} {n}", o.text)))
            .aria_toggled(mine.into())
            .tooltip(tip(if o.who.is_empty() {
                "No votes yet".to_owned()
            } else {
                o.who.join(", ")
            }))
            .focusable()
            .relative()
            .overflow_hidden()
            .mt(t::S_1)
            .px(u(10.))
            .py(u(6.))
            .rounded(t::R_SM)
            .border_1()
            .border_color(if mine {
                rgb(p_.accent).into()
            } else {
                gpui::transparent_black()
            })
            .bg(rgb(p_.well))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(gpui::relative(pct))
                    .bg(rgba(p_.accent << 8 | 0x40)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .justify_between()
                    .gap(t::S_2)
                    .child(
                        div()
                            .min_w(px(0.))
                            .child(words(at, seg::POLL + 1 + 2 * i32_, o.text.clone())),
                    )
                    .child(words(at, seg::POLL + 2 + 2 * i32_, n.to_string())),
            )
            .hover_ease(move |s| {
                if p.closed || mine {
                    s
                } else {
                    s.border_color(rgba(p_.line_2))
                }
            });
        if !p.closed {
            let at = at.cloned();
            opt = opt.cursor_pointer().on_click(move |_, _, cx| {
                cx.stop_propagation();
                // a drag across it selects, it doesn't vote
                if at.as_ref().is_some_and(At::dragged) {
                    return;
                }
                if let Some(id) = id.clone() {
                    let vote = Command::Vote {
                        channel: channel.clone(),
                        id,
                        option: if mine { None } else { Some(i32_) },
                    };
                    send(vote, cx);
                }
            });
        }
        card = card.child(opt);
    }
    card.child(
        div()
            .mt(u(2.))
            .text_size(t::FS_SM)
            .text_color(rgb(p_.muted))
            .child(words(at, seg::POLL_FOOT, poll_foot(p))),
    )
    .into_any_element()
}

/// The bar over a hovered or selected message: your three reactions, add one, Reply, Edit (else Forward), ⋯ More.
/// `low`: under a date line, not over it.
fn tools_bar(ctx: &Rc<RowCtx>, m: &MessageVm, low: bool) -> impl IntoElement {
    let key = m.key.clone();
    let theme = pal();
    let tool = |id: String, label: String, icon: Option<&'static str>, text: Option<String>, a: Option<Action>| {
        let (t, k) = (ctx.this.clone(), key.clone());
        let group = SharedString::from(id.clone());
        let emoji = text.clone();
        crate::widgets::a11y::focus_ring(div().id(SharedString::from(id)))
            .group(group.clone())
            .role(Role::Button)
            .tooltip(tip(label.clone()))
            .aria_label(SharedString::from(label))
            .focusable()
            .cursor_pointer()
            .size(t::CTL_MD)
            .flex()
            .items_center()
            .justify_center()
            .rounded(t::R_SM)
            .text_size(t::FS_BASE)
            .children(icon.map(|n| {
                crate::widgets::icon(n, 18., rgb(theme.muted))
                    .group_hover(group, move |s| s.text_color(rgb(theme.text)))
            }))
            .children(text.map(|e| crate::widgets::lettering::emoji(e, 15.)))
            .hover_ease(move |s| s.bg(rgb(theme.row)))
            .on_click(move |e, w, cx| {
                cx.stop_propagation();
                let at = e.position();
                t.update(cx, |s, cx| match (&emoji, a) {
                    (Some(em), _) => s.react(&k, em, cx),
                    (None, Some(a)) => s.act(a, &k, at, w, cx),
                    (None, None) => s.message_menu(&k, at, w, cx),
                })
                .ok();
            })
    };
    let mut bar = div()
        .id(SharedString::from(format!("tools-{key}")))
        .absolute()
        .top(u(if low { -4. } else { -16. }))
        .right(t::S_4)
        .flex()
        .items_center()
        .p(u(2.))
        .rounded(t::R_MD)
        .bg(rgb(theme.raised))
        .border_1()
        .border_color(rgba(theme.line_2))
        .shadow(t::elev_2());
    for (j, e) in ctx.top.iter().enumerate() {
        bar = bar.child(tool(
            format!("t-{key}-{j}"),
            format!("React {e}"),
            None,
            Some(e.clone()),
            None,
        ));
    }
    let act = |id: &str, label: &str, icon, a| tool(format!("t-{key}-{id}"), label.into(), Some(icon), None, a);
    bar = bar
        .child(act("add", "Add reaction (+)", "smile-plus", Some(Action::React)))
        .child(div().w(px(1.)).h(u(20.)).mx(u(2.)).bg(rgba(theme.line_2)))
        .child(act("reply", "Reply (R)", "reply", Some(Action::Reply)));
    if tools::editable(m) {
        bar = bar.child(act("edit", "Edit (E)", "pencil", Some(Action::Edit)));
    } else if m.file.is_none() {
        bar = bar.child(act("fwd", "Forward", "forward", Some(Action::Forward)));
    }
    bar.child(act("more", "More", "ellipsis", None)).enter(Enter::FADE, T_1)
}
