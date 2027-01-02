//! The actions at the top of the Object tab: order, align, reflect, offset and
//! the rest, each shown only when it fits the selection. The Offset, Bolden and
//! Stencil bridges settings open below them. Also keeps the controls of an edit
//! under way, such as a text or a path's nodes, in sight.
use super::*;
use crate::editor_chrome::small_icon;

impl Studio {
    /// Every selected object is vector artwork.
    fn selected_vectors(&self) -> bool {
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .is_ok_and(|ids| {
            !ids.is_empty()
                && !(self.document.shapes.iter())
                    .any(|shape| matches!(shape, Shape::Bitmap { .. }) && ids.contains(&shape.id()))
        })
    }

    /// One row of icons, named on hover. Nothing while a text or a path's
    /// nodes are edited, which have their own controls.
    pub(super) fn object_actions(&self, cx: &mut Context<Self>) -> Option<Div> {
        let targets = self.selection.observed.targets.len();
        if targets == 0 || self.text_creation.active || self.pen.edit.is_some() {
            return None;
        }
        let order = (
            "object-Arrange",
            Icon::Arrange,
            EditorMenu::Arrange,
            "Arrange · bring forward or send back",
        );
        let align = (
            "object-Align",
            Icon::Align,
            EditorMenu::Align,
            "Align and distribute",
        );
        let menus = if targets > 1 {
            [align, order]
        } else {
            [order, align]
        };
        let reflect = (
            "object-Reflect",
            Icon::Reflect,
            EditorMenu::Reflect,
            "Reflect artwork horizontally or vertically · Shift+H / Shift+V",
        );
        let combine = (
            "object-Combine",
            Icon::Shapes,
            EditorMenu::Combine,
            "Combine the shapes: unite, subtract, intersect",
        );
        let vectors = self.selected_vectors();
        let menu_button = |(id, kind, menu, hint), cx: &mut Context<Self>| {
            action_button(id, kind, self.editor_menu == Some(menu))
                .child(small_icon(Icon::Chevron, palette().text_muted))
                .on_hover(Studio::hint(hint, cx))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.open_editor_menu(menu, event.position(), window, cx)
                }))
        };
        let mut row = div()
            .debug_selector(|| "object-actions".into())
            .px(px(12.))
            .pt(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(1.));
        for menu in menus.into_iter().chain([reflect]) {
            row = row.child(menu_button(menu, cx));
        }
        if vectors && self.offset_enabled() {
            row = row.child(self.offset_button(cx));
        }
        if self.combine_enabled() {
            row = row.child(menu_button(combine, cx));
        }
        if vectors {
            row = row.children(self.compound_button(cx));
        }
        Some(row.children(self.group_button(cx)))
    }

    /// Group, or Ungroup for a group.
    fn group_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (action, kind, hint) = if self.selection.can_group() {
            (CompositionAction::Group, Icon::Group, "Group · Ctrl+G")
        } else if self.selection.can_ungroup() {
            (
                CompositionAction::Ungroup,
                Icon::Ungroup,
                "Ungroup · Ctrl+Shift+G",
            )
        } else {
            return None;
        };
        self.composition_enabled(action).then(|| {
            action_button("composition-primary", kind, false)
                .on_hover(Studio::hint(hint, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.composition_action(action);
                    cx.notify();
                }))
        })
    }

    /// The settings of an action being set up: Offset, Bolden or Stencil
    /// bridges.
    pub(super) fn action_settings(&self, cx: &mut Context<Self>) -> Option<Div> {
        let offset =
            (self.offset_dialog).map(|settings| self.offset_panel(settings, cx).into_any_element());
        let outline = self.outline_panel(cx);
        (offset.is_some() || outline.is_some()).then(|| {
            div()
                .debug_selector(|| "action-settings".into())
                .mx(px(12.))
                .mt(px(6.))
                .p(px(8.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(5.))
                .children(offset)
                .children(outline)
        })
    }

    /// The text being edited, with Done, Cancel and what is wrong with it. It
    /// stays above every tab, since leaving it there would leave it unfinished.
    pub(super) fn text_edit_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.text_creation.active.then(|| {
            div()
                .flex_shrink_0()
                .px(px(16.))
                .py(px(8.))
                .border_b_1()
                .border_color(rgb(palette().divider))
                .child(self.text_content_toolbar(cx))
                .child(
                    div()
                        .id("text-draft-feedback")
                        .debug_selector(|| "text-draft-feedback".into())
                        .min_h(px(16.))
                        .text_size(px(10.))
                        .text_color(rgb(palette().text_muted))
                        .children(self.text_draft_feedback().map(tr)),
                )
        })
    }

    /// Typing on the canvas goes to the text's field. While that field is not
    /// drawn in this window, such as with the panels in windows of their own,
    /// an unseen one takes the keys.
    pub(super) fn text_keyboard(&self, cx: &mut Context<Self>) -> Option<Div> {
        let drawn = self
            .lead_panel()
            .is_some_and(|panel| !self.panel_in_window(panel));
        (self.text_creation.active && !drawn).then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size(px(1.))
                .overflow_hidden()
                .opacity(0.)
                .child(self.text_creation_input(0, cx))
        })
    }

    /// Brings a panel of the right row to the front without touching the canvas
    /// or saving. Run order stays in front when it is: it is read while objects
    /// are selected.
    pub(super) fn bring_forward(&mut self, panel: Panel) {
        self.panels.bring_forward(panel, |shown| {
            matches!(shown, Panel::Object | Panel::Layer | Panel::Machine)
        });
    }

    /// The first of Object, Layer and Machine in view, in the main window if
    /// there is one. It has what belongs to all three: the text being edited,
    /// messages, and Preview, Framing and Process.
    pub(super) fn lead_panel(&self) -> Option<Panel> {
        let shown = [Panel::Object, Panel::Layer, Panel::Machine]
            .into_iter()
            .filter(|panel| self.panels.is_visible(*panel));
        (shown.clone())
            .find(|panel| !self.panel_in_window(*panel))
            .or_else(|| shown.clone().next())
    }

    /// Shows the Object tab when an edit with controls there begins, wherever
    /// it was started from.
    pub(super) fn reveal_edit(&mut self, cx: &mut Context<Self>) {
        if self.selection.observed.targets.is_empty() {
            self.offset_dialog = None;
            self.outline_panel = None;
        }
        let editing = self.text_creation.active
            || self.pen.edit.is_some()
            || self.offset_dialog.is_some()
            || self.outline_panel.is_some();
        if editing && !self.edit_revealed {
            self.inspector_scroll(Panel::Object)
                .set_offset(point(px(0.), px(0.)));
            self.panels.bring_forward(Panel::Object, |_| true);
            if !self.panels.is_visible(Panel::Object) {
                // Panel windows can't open while this one draws.
                let studio = cx.entity().downgrade();
                cx.defer(move |cx| {
                    let _ = studio.update(cx, |studio, cx| {
                        studio.set_panel_open(Panel::Object, true, cx);
                        cx.notify();
                    });
                });
            }
        }
        self.edit_revealed = editing;
    }
}

/// An icon in the row of actions. Its name is the hint its caller gives.
pub(super) fn action_button(id: &'static str, kind: Icon, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(px(28.))
        .px(px(4.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded(px(4.))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
        .hover(|style| style.bg(rgb(palette().window)))
        .when(on, |button| button.bg(rgb(palette().accent_soft)))
        .child(icon(kind, palette().text))
}
