//! The Move head section of the machine's settings: a direction pad, Home and
//! the step size. Jogging itself is the guarded head action beside Distance.
use super::*;

const PAD: f32 = 132.;
/// The section's place among the children `machine_settings` gives.
const HEAD_SECTION: usize = 1;

impl Studio {
    /// Brings the Move head section into view, wherever the machine's settings
    /// are, and puts the keyboard on it. It never moves the head.
    pub(super) fn show_head_section(&mut self, cx: &mut Context<Self>) {
        let run = self.panels.is_visible(Panel::Run)
            || (self.workspace == lasercraft::panels::Workspace::Run
                && !self.panels.is_visible(Panel::Machine));
        let (panel, scroll) = if run {
            (Panel::Run, &self.run_scroll)
        } else {
            (Panel::Machine, self.inspector_scroll(Panel::Machine))
        };
        scroll.scroll_to_item(HEAD_SECTION);
        self.set_panel_open(panel, true, cx);
        if let Some(Some(window)) = self.panel_windows.get(&panel).copied() {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.activate_window());
            });
        }
        self.head_section_wanted = true;
        cx.notify();
    }

    /// Focuses a section just asked for: the next Tab reaches its arrows. The
    /// section itself does nothing on Enter, so a held key can't move the head.
    pub(super) fn focus_head_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self
            .head_section_focus
            .get_or_insert_with(|| cx.focus_handle());
        if std::mem::take(&mut self.head_section_wanted) {
            focus.focus(window, cx);
        }
    }

    /// The control bar's Move head button: one click away instead of the
    /// Device menu.
    pub(super) fn jog_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        icon_button(Icon::MoveHead, palette().text)
            .id("jog-button")
            .debug_selector(|| "jog-button".into())
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
            .cursor_pointer()
            .on_hover(Studio::hint(
                "Show the arrows that move the laser head, and Home",
                cx,
            ))
            .on_click(cx.listener(|this, _, _, cx| this.show_head_section(cx)))
    }

    pub(super) fn head_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        // Clicks during a jog queue up and are sent as one move after it.
        let jogging = self.jog_running();
        let blocker = self.head_move_blocker();
        // Beside the marking window, over the shade that blocks the rest.
        let marking = self.marking.modal != MarkingModal::Closed;
        // A real failure in red, else why the arrows are off in grey; nothing
        // while jogging. The line keeps its height so nothing below it shifts.
        let (note, colour) = match self.automatic_distance.head_failure() {
            _ if jogging => (None, p.text_muted),
            Some(failure) => (Some(failure), p.danger),
            None => (blocker, p.text_muted),
        };
        let section = div()
            .id("head-section")
            .debug_selector(|| "head-section".into())
            .when_some(self.head_section_focus.as_ref(), |section, focus| {
                section.track_focus(focus)
            })
            .px(px(16.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_b_1()
            .border_color(rgb(p.divider))
            .text_size(px(11.))
            .child(div().text_color(rgb(p.text_muted)).child(tr("Move head")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_around()
                    .child(self.jog_pad(jogging || blocker.is_none(), cx))
                    .child(self.jog_steps(cx)),
            )
            .child(
                div()
                    .debug_selector(|| "jog-note".into())
                    .min_h(px(28.))
                    .text_color(rgb(colour))
                    .children(note.map(tr)),
            );
        if !marking {
            return section.into_any_element();
        }
        Raised::new(
            section
                .bg(rgb(p.panel))
                .occlude()
                .on_key_down(cx.listener(Self::tab_in_raised_head_section)),
        )
        .into_any_element()
    }

    /// While an area is being marked, Tab goes round the arrows and then back
    /// to the marking window, never to what it blocks.
    fn tab_in_raised_head_section(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "tab" {
            return;
        }
        if event.keystroke.modifiers.shift {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        if !self.head_section_focused(window, cx)
            && let Some(first) = self.marking_modal_focus().first()
        {
            first.focus(window, cx);
        }
        cx.stop_propagation();
    }

    pub(super) fn head_section_focused(&self, window: &Window, cx: &App) -> bool {
        self.head_section_focus
            .as_ref()
            .is_some_and(|focus| focus.contains_focused(window, cx))
    }

    /// A round pad: arrows at the four edges, Home in the middle. Y grows
    /// towards the front of the bed, down on the canvas.
    fn jog_pad(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let p = palette();
        // Home waits for a running jog; only the arrows queue.
        let home_enabled = self.head_move_blocker().is_none();
        let button = |id: &'static str,
                      kind: Icon,
                      hint: &'static str,
                      enabled: bool,
                      cx: &mut Context<Self>| {
            let ink = if enabled { p.text } else { p.text_faint };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .absolute()
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .focusable()
                .tab_stop(enabled)
                .focus_visible(|s| s.border_1().border_color(rgb(p.accent)))
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)).shadow_sm())
                })
                .child(icon(kind, ink))
                .on_hover(Studio::hint(hint, cx))
        };
        let mut pad = div()
            .relative()
            .size(px(PAD))
            .rounded_full()
            .bg(rgb(p.raised))
            .border_1()
            .border_color(rgb(p.border));
        let edge = (PAD - 36.) / 2.;
        for (id, kind, hint, dx, dy, left, top) in [
            (
                "jog-up",
                Icon::ArrowUp,
                "Move towards the back",
                0.0,
                -1.0,
                edge,
                4.,
            ),
            (
                "jog-down",
                Icon::ArrowDown,
                "Move towards the front",
                0.0,
                1.0,
                edge,
                PAD - 42.,
            ),
            (
                "jog-left",
                Icon::ArrowLeft,
                "Move left",
                -1.0,
                0.0,
                4.,
                edge,
            ),
            (
                "jog-right",
                Icon::ArrowRight,
                "Move right",
                1.0,
                0.0,
                PAD - 42.,
                edge,
            ),
        ] {
            pad = pad.child(
                button(id, kind, hint, enabled, cx)
                    .left(px(left))
                    .top(px(top))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let step = this.jog_step_mm;
                        this.begin_head_action(HeadAction::Jog(dx * step, dy * step), cx);
                        cx.notify();
                    })),
            );
        }
        pad.child(
            button(
                "home-device",
                Icon::Home,
                "Home the laser head",
                home_enabled,
                cx,
            )
            .left(px(edge))
            .top(px(edge))
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.border))
            .on_click(cx.listener(|this, _, _, cx| {
                this.begin_head_action(HeadAction::Home, cx);
                cx.notify();
            })),
        )
    }

    /// The step each arrow moves, as a segmented column.
    fn jog_steps(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let mut row = div()
            .flex()
            .flex_col()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(rgb(p.raised))
            .text_size(px(11.));
        for (step, id, label) in JOG_STEPS {
            let active = self.jog_step_mm == step;
            row = row.child(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .w(px(64.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .focusable()
                    .tab_stop(true)
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .focus_visible(|s| s.border_color(rgb(p.accent)))
                    .cursor_pointer()
                    .text_color(rgb(if active { p.text } else { p.text_muted }))
                    .when(active, |el| el.bg(rgb(p.panel)).shadow_sm())
                    .when(!active, |el| el.hover(|s| s.text_color(rgb(p.text))))
                    .child(tr(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jog_step_mm = step;
                        cx.notify();
                    })),
            );
        }
        row
    }
}
