//! One message's row in the channel: its head, body, poll and tools.
use super::*;

pub(super) fn divider(id: impl Into<gpui::ElementId>, text: String, color: u32) -> AnyElement {
    let line = if color == pal().error {
        color
    } else {
        crate::views::pal().row
    }; // the New line is red throughout
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .py_1()
        .text_size(gpui::rems(12. / 16.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(div().flex_1().h(gpui::rems(1. / 16.)).bg(rgb(line)))
        .child(text)
        .child(div().flex_1().h(gpui::rems(1. / 16.)).bg(rgb(line)))
        .into_any_element()
}

pub(super) fn render_row(ctx: &Rc<RowCtx>, i: usize, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(ch) = ctx.chat.channels.get(ctx.channel) else {
        return div().into_any_element();
    };
    match ctx.rows.get(i) {
        Some(Row::Start) => div()
            .id("channel-start")
            .p_4()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .size(gpui::rems(68. / 16.))
                    .mb_2()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(crate::views::pal().row))
                    .child(crate::widgets::icon("hash", 40., rgb(crate::views::pal().text))),
            )
            .child(
                div()
                    .text_size(gpui::rems(28. / 16.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(format!("Welcome to #{}!", ch.name)),
            )
            .child(
                div()
                    .text_color(rgb(pal().muted))
                    .child(format!("This is the start of the #{} channel.", ch.name)),
            )
            .into_any_element(),
        Some(Row::Day(ts)) => divider(("day", i), time::long_date(ts), pal().muted),
        Some(Row::New) => divider("new-line", "New".into(), pal().error),
        Some(Row::Message { index, cont }) => ch.messages.get(*index).map_or_else(
            || div().into_any_element(),
            |m| message_row(ctx, &ch.name, m, *cont, window, cx),
        ),
        None => div().into_any_element(),
    }
}

/// The line over a message: who, when, and whether it was edited or pinned. The song's chat draws it too.
pub(in crate::views) fn message_head(by: impl IntoElement, m: &MessageVm) -> gpui::Div {
    let small = |text: String| {
        div()
            .text_size(gpui::rems(12. / 16.))
            .text_color(rgb(pal().muted))
            .child(text)
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(by)
        .child(small(time::clock(&m.ts)))
        .when(m.edited, |d| d.child(small("(edited)".into())))
        .when(m.pinned, |d| {
            d.child(crate::widgets::icon("pin", 14., rgb(pal().muted)))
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

#[allow(clippy::too_many_lines)] // one row's parts in reading order; splitting it only moves the lines
pub(super) fn message_row(
    ctx: &Rc<RowCtx>,
    channel: &str,
    m: &MessageVm,
    cont: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let key = m.key.clone();
    let lit = ctx.selected.as_deref() == Some(&key);
    let hovered = ctx.hovered.as_deref() == Some(&key);
    let this = ctx.this.clone();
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
        .pl(gpui::rems(72. / 16.))
        .pr_4()
        .pt(px(if cont { 1. } else { 16. }))
        .pb(gpui::rems(1. / 16.))
        .flex()
        .flex_col()
        .when(lit || hovered, |d| d.bg(rgb(pal().hover)))
        // the message that set off the party
        .children(m.id.as_ref().filter(|id| ctx.rainbows.contains(id)).map(|_| rainbow()))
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
        let (t, id) = (this.clone(), r.id.clone());
        row = row.child(
            div()
                .id(SharedString::from(format!("quote-{key}")))
                .role(Role::Button)
                .aria_label("Show the message this replies to")
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(pal().muted))
                .flex()
                .gap_1()
                .child(crate::widgets::icon("reply", 12., rgb(pal().muted)))
                .child(div().min_w(px(0.)).child(format!("{}: {}", r.name, r.text)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    t.update(cx, |s, cx| s.jump_to(&id, cx)).ok();
                }),
        );
    }
    if !cont {
        let by = crate::views::people::byline(&ctx.people.members, m.from.as_ref(), &m.name, &key, this.clone());
        row = row.child(message_head(by, m));
    }
    if let Some(f) = &m.fwd {
        row = row.child(
            div()
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(pal().muted))
                .child(format!("Forwarded from {} in #{}", f.name, f.channel)),
        );
    }
    if ctx.editing.as_deref() == Some(&key) {
        row = row.child(
            div()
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
                .child(crate::views::composer::format_bar(
                    "edit-format-bar",
                    &ctx.edit,
                    ctx.edit_marks,
                ))
                .child(
                    div()
                        .rounded(gpui::rems(8. / 16.))
                        .bg(rgb(crate::views::pal().input))
                        .child(ctx.edit.clone()),
                )
                .child(
                    div()
                        .text_size(gpui::rems(12. / 16.))
                        .text_color(rgb(pal().muted))
                        .child("Enter saves, Esc cancels"),
                ),
        );
    } else {
        row = row.child(body(ctx, m, cx));
    }
    if let Some(p) = &m.poll {
        let t = this.clone();
        let send = move |c, cx: &mut App| {
            t.update(cx, |s, _| s.send_command(c)).ok();
        };
        row = row.child(poll_card(send, channel, m, p));
    }
    if let Some(r) = &m.riff {
        row = row.child(crate::views::player::riff_card(r, &ctx.riff, &key, &this));
    }
    if let Some(f) = &m.file {
        row = row.child(crate::views::files::file_card(m, f, &ctx.files, &this, window, cx));
    }
    if !m.reactions.is_empty() {
        let mut chips = div().flex().flex_wrap().gap_1();
        for (j, r) in m.reactions.iter().enumerate() {
            let (t, k, e) = (this.clone(), key.clone(), r.emoji.clone());
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("react-{key}-{j}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{} {}", r.emoji, r.who.join(", "))))
                    .aria_toggled(r.mine.into())
                    .focusable()
                    .px_2()
                    .rounded(gpui::rems(8. / 16.))
                    .border_1()
                    .border_color(rgb(if r.mine { pal().link } else { pal().row }))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        crate::views::rich::emoji_picture(&ctx.rich, &r.emoji, &ctx.chat.emoji, 16., cx)
                            .unwrap_or_else(|| div().child(r.emoji.clone()).into_any_element()),
                    )
                    .child(r.who.len().to_string())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        t.update(cx, |s, _| s.react(&k, &e)).ok();
                    }),
            );
        }
        row = row.child(chips);
    }
    if m.delivery == Delivery::Failed {
        let (t, k, c) = (this.clone(), key.clone(), channel.to_owned());
        row = row.child(
            div()
                .flex()
                .gap_2()
                .text_color(rgb(pal().error))
                .child("Not sent")
                .child(crate::views::button("retry", "Retry").on_click(move |_, _, cx| {
                    t.update(cx, |s, _| {
                        s.send_command(Command::Retry {
                            channel: c.clone(),
                            key: k.clone(),
                        });
                    })
                    .ok();
                })),
        );
    }
    if (hovered || lit) && m.id.is_some() {
        row = row.child(tools_bar(ctx, m, cx));
    }
    row.into_any_element()
}

/// The message's markdown, pictures and card (rich.rs): dimmed while pending.
pub(super) fn body(ctx: &RowCtx, m: &MessageVm, cx: &mut App) -> AnyElement {
    let names: Vec<&str> = ctx.people.members.iter().map(|p| p.name.as_str()).collect();
    let me = ctx
        .people
        .members
        .iter()
        .find(|p| p.is_me)
        .map_or("", |p| p.name.as_str());
    let bc = crate::views::rich::BodyCtx {
        chat: &ctx.chat,
        names: pf_core::chat::Names { me, members: &names },
    };
    let b = crate::views::rich::message_body(m, &bc, &ctx.rich, cx);
    if m.delivery == Delivery::Pending {
        return div().text_color(rgb(pal().muted)).child(b).into_any_element();
    }
    b
}

/// A poll and its votes; `send` takes the vote. The song's chat draws it too.
pub(in crate::views) fn poll_card(
    send: impl Fn(Command, &mut App) + Clone + 'static,
    channel: &str,
    m: &MessageVm,
    p: &PollVm,
) -> AnyElement {
    let total: usize = p.options.iter().map(|o| o.who.len()).sum();
    let mut card = div()
        .p_2()
        .rounded(gpui::rems(6. / 16.))
        .bg(rgb(pal().panel))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .font_weight(gpui::FontWeight::BOLD)
                .child(format!("📊 {}", p.question)),
        );
    for (i, o) in p.options.iter().enumerate() {
        let n = o.who.len();
        let pct = if total == 0 { 0. } else { n as f32 / total as f32 };
        let i32_ = u32::try_from(i).unwrap_or(0);
        let mine = p.my_vote == Some(i32_);
        let (send, channel, id) = (send.clone(), channel.to_owned(), m.id.clone());
        let selector = format!("poll-{}-{i}", m.key);
        let mut opt = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{} {n}", o.text)))
            .aria_toggled(mine.into())
            .focusable()
            .relative()
            .px_2()
            .py_1()
            .rounded(gpui::rems(4. / 16.))
            .border_1()
            .border_color(rgb(if mine { pal().link } else { pal().row }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(gpui::relative(pct))
                    .bg(rgb(pal().row)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .child(div().flex_1().min_w(px(0.)).child(o.text.clone()))
                    .child(n.to_string()),
            );
        if !p.closed {
            opt = opt.on_click(move |_, _, cx| {
                cx.stop_propagation();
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
    let foot = if p.closed {
        "Poll closed".to_string()
    } else if let Some(e) = &p.ends {
        format!("Closes {}", time::full(e))
    } else {
        format!("{total} vote{}", if total == 1 { "" } else { "s" })
    };
    card.child(
        div()
            .text_size(gpui::rems(12. / 16.))
            .text_color(rgb(pal().muted))
            .child(foot),
    )
    .into_any_element()
}

/// The bar over a hovered or selected message: your three reactions, add one, Reply, Edit (else Forward), ⋯ More.
pub(super) fn tools_bar(ctx: &Rc<RowCtx>, m: &MessageVm, _cx: &mut App) -> AnyElement {
    let key = m.key.clone();
    let theme = crate::views::pal();
    let glyph = |n: &'static str| crate::widgets::icon(n, 18., rgb(theme.muted)).into_any_element();
    let tool = |id: String, label: String, face: AnyElement, a: Option<Action>, emoji: Option<String>| {
        let (t, k) = (ctx.this.clone(), key.clone());
        div()
            .id(SharedString::from(id))
            .role(Role::Button)
            .aria_label(SharedString::from(label))
            .focusable()
            .size(gpui::rems(32. / 16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(gpui::rems(4. / 16.))
            .hover(move |s| s.bg(rgb(theme.row)))
            .child(face)
            .on_click(move |e, w, cx| {
                cx.stop_propagation();
                let at = e.position();
                t.update(cx, |s, cx| match (&emoji, a) {
                    (Some(em), _) => s.react(&k, em),
                    (None, Some(a)) => s.act(a, &k, at, w, cx),
                    (None, None) => s.message_menu(&k, at, w, cx),
                })
                .ok();
            })
    };
    let mut bar = div()
        .absolute()
        .top(gpui::rems(-16. / 16.))
        .right(gpui::rems(1.))
        .flex()
        .p(gpui::rems(2. / 16.))
        .rounded(gpui::rems(8. / 16.))
        .bg(rgb(theme.bg))
        .border_1()
        .border_color(rgb(theme.row));
    for (j, e) in ctx.top.iter().enumerate() {
        bar = bar.child(tool(
            format!("t-{key}-{j}"),
            format!("React {e}"),
            e.clone().into_any_element(),
            None,
            Some(e.clone()),
        ));
    }
    bar = bar
        .child(tool(
            format!("t-{key}-add"),
            "Add reaction (+)".into(),
            glyph("smile-plus"),
            Some(Action::React),
            None,
        ))
        .child(tool(
            format!("t-{key}-reply"),
            "Reply (R)".into(),
            glyph("reply"),
            Some(Action::Reply),
            None,
        ));
    if tools::editable(m) {
        bar = bar.child(tool(
            format!("t-{key}-edit"),
            "Edit (E)".into(),
            glyph("pencil"),
            Some(Action::Edit),
            None,
        ));
    } else if m.file.is_none() {
        bar = bar.child(tool(
            format!("t-{key}-fwd"),
            "Forward".into(),
            glyph("forward"),
            Some(Action::Forward),
            None,
        ));
    }
    bar.child(tool(
        format!("t-{key}-more"),
        "More".into(),
        glyph("ellipsis"),
        None,
        None,
    ))
    .into_any_element()
}
