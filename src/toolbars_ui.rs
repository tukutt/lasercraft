//! Where the tools sit: in the strip along the top of the window, down the
//! left or right edge, or floating over the canvas; dragging their grip moves
//! them.
//! The left rail always keeps the activity bar at its foot.
use super::*;
use lasercraft::panels::{Toolbar, ToolbarPlace};
use std::{collections::HashMap, rc::Rc};

/// Height of the top strip while it holds a toolbar on one row.
pub(super) const TOP_STRIP_HEIGHT: f32 = 44.;
/// Width of each drop band along an edge while a toolbar is dragged.
const EDGE_ZONE: f32 = 64.;

/// What the drag under way, if any, is moving.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DragKind {
    #[default]
    Other,
    Panel,
    Toolbar,
}

/// A toolbar being dragged by its grip.
pub(super) struct ToolbarDrag(Toolbar);

impl Render for ToolbarDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .h(px(28.))
            .flex()
            .items_center()
            .bg(rgb(palette().raised))
            .border_1()
            .border_color(rgb(palette().accent))
            .rounded(px(4.))
            .text_size(px(12.))
            .text_color(rgb(palette().text))
            .child(tr(self.0.title()))
    }
}

/// Screen bounds of the rail buttons that open a menu, from the last paint,
/// so the menu opens beside its button wherever the tools sit.
#[derive(Clone, Default)]
pub(super) struct ToolBounds(Rc<std::cell::RefCell<HashMap<usize, Bounds<Pixels>>>>);

impl Studio {
    fn place(&self, toolbar: Toolbar) -> ToolbarPlace {
        self.panels.toolbars.get(toolbar)
    }

    /// The drag under way moves a toolbar.
    fn dragging_toolbar(&self, cx: &App) -> bool {
        self.drag_kind.get() == DragKind::Toolbar && cx.has_active_drag()
    }

    /// The handle a toolbar is dragged by.
    pub(super) fn toolbar_grip(
        &self,
        toolbar: Toolbar,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let kind = self.drag_kind.clone();
        let id = match toolbar {
            Toolbar::Tools => "grip-tools",
        };
        let hint = match toolbar {
            Toolbar::Tools => "Drag to move the tools",
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_shrink_0()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_grab()
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .child(icon(Icon::Grip, palette().text_muted))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.hover_hint = Some(hint);
                } else if this.hover_hint == Some(hint) {
                    this.hover_hint = None;
                }
                cx.notify();
            }))
            .on_drag(ToolbarDrag(toolbar), move |drag, _, _, cx| {
                kind.set(DragKind::Toolbar);
                let toolbar = drag.0;
                cx.new(|_| ToolbarDrag(toolbar))
            })
    }

    /// The left rail: the tools when they sit there, then the activity bar.
    pub(super) fn left_rail(&self, cx: &mut Context<Self>) -> Div {
        div()
            .w(px(editor_chrome::TOOL_RAIL_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(rgb(palette().panel))
            .border_r_1()
            .border_color(rgb(palette().border))
            .when(self.place(Toolbar::Tools) == ToolbarPlace::Left, |rail| {
                rail.child(self.toolbar_grip(Toolbar::Tools, cx))
                    .child(self.tool_buttons(true, cx))
            })
            .child(div().flex_1())
            .child(self.activity_bar(cx))
    }

    /// The strip along the top of the window, when the tools are there.
    pub(super) fn top_strip(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.place(Toolbar::Tools) != ToolbarPlace::Top {
            return None;
        }
        let (measured, studio) = (self.top_strip_measured.clone(), cx.entity().downgrade());
        Some(
            div()
                .id("top-strip")
                .debug_selector(|| "top-strip".into())
                .relative()
                .min_h(px(TOP_STRIP_HEIGHT))
                .flex_shrink_0()
                .px(px(6.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .bg(rgb(palette().panel))
                .border_b_1()
                .border_color(rgb(palette().border))
                .text_size(px(11.))
                .text_color(rgb(palette().text))
                .occlude()
                // Narrow windows wrap the controls onto more rows; the canvas
                // below is sized from the height drawn last.
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            let height = f32::from(bounds.size.height);
                            if measured.replace(height) != height {
                                // Too late to change this frame: draw again.
                                let studio = studio.clone();
                                cx.defer(move |cx| {
                                    _ = studio.update(cx, |_, cx| cx.notify());
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(self.toolbar_grip(Toolbar::Tools, cx))
                .child(self.tool_buttons(false, cx)),
        )
    }

    /// The tools down the right edge of the canvas; those on the left are in
    /// the rail.
    pub(super) fn side_tools(&self, cx: &mut Context<Self>) -> Option<Div> {
        (self.place(Toolbar::Tools) == ToolbarPlace::Right).then(|| {
            div()
                .w(px(editor_chrome::TOOL_RAIL_WIDTH))
                .h_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .bg(rgb(palette().panel))
                .border_l_1()
                .border_color(rgb(palette().border))
                .child(self.toolbar_grip(Toolbar::Tools, cx))
                .child(self.tool_buttons(true, cx))
        })
    }

    /// Width the tools down the right edge take from the canvas.
    pub(super) fn side_toolbar_width(&self) -> f32 {
        if self.place(Toolbar::Tools) == ToolbarPlace::Right {
            editor_chrome::TOOL_RAIL_WIDTH
        } else {
            0.
        }
    }

    /// Height the top strip takes.
    pub(super) fn top_strip_height(&self) -> f32 {
        if self.place(Toolbar::Tools) == ToolbarPlace::Top {
            self.top_strip_measured.get().max(TOP_STRIP_HEIGHT)
        } else {
            0.
        }
    }

    /// The tools floating over the top left of the canvas.
    pub(super) fn floating_tools(&self, cx: &mut Context<Self>) -> Option<Div> {
        (self.place(Toolbar::Tools) == ToolbarPlace::Float).then(|| {
            div()
                .absolute()
                .top(px(SHEET_TABS_HEIGHT + CANVAS_RULER + 8.))
                .left(px(CANVAS_RULER_LEFT + 8.))
                .flex()
                .flex_col()
                .items_center()
                .py(px(4.))
                .bg(rgb(palette().panel))
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette().border))
                .shadow_md()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(self.toolbar_grip(Toolbar::Tools, cx))
                .child(self.tool_buttons(true, cx))
        })
    }

    /// While a toolbar is dragged: bands along the top, left and right edges
    /// dock it there, anywhere else floats it.
    pub(super) fn toolbar_drop_zones(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.dragging_toolbar(cx) {
            return None;
        }
        let zone = |name: &'static str, place: ToolbarPlace, cx: &mut Context<Self>| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .absolute()
                .bg(rgba(palette().accent << 8 | 0x18))
                .drag_over::<ToolbarDrag>(|style, _, _, _| {
                    style.bg(rgba(palette().accent << 8 | 0x50))
                })
                .on_drop(cx.listener(move |this, drag: &ToolbarDrag, _, cx| {
                    this.move_toolbar(drag.0, place, cx);
                }))
        };
        Some(
            div()
                .id("toolbar-drop")
                .debug_selector(|| "toolbar-drop-float".into())
                .absolute()
                .inset_0()
                .on_drop(cx.listener(|this, drag: &ToolbarDrag, _, cx| {
                    this.move_toolbar(drag.0, ToolbarPlace::Float, cx);
                }))
                .child(
                    zone("toolbar-drop-top", ToolbarPlace::Top, cx)
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(EDGE_ZONE)),
                )
                .child(
                    zone("toolbar-drop-left", ToolbarPlace::Left, cx)
                        .top(px(EDGE_ZONE))
                        .bottom_0()
                        .left_0()
                        .w(px(EDGE_ZONE)),
                )
                .child(
                    zone("toolbar-drop-right", ToolbarPlace::Right, cx)
                        .top(px(EDGE_ZONE))
                        .bottom_0()
                        .right_0()
                        .w(px(EDGE_ZONE)),
                ),
        )
    }

    pub(super) fn move_toolbar(
        &mut self,
        toolbar: Toolbar,
        place: ToolbarPlace,
        cx: &mut Context<Self>,
    ) {
        self.drag_kind.set(DragKind::Other);
        let mut next = self.panels.clone();
        next.toolbars.set(toolbar, place);
        self.set_panel_layout(next, cx);
        cx.notify();
    }

    /// Records where a menu-opening tool button is drawn.
    pub(super) fn record_tool_bounds(&self, slot: usize) -> impl IntoElement {
        let bounds = self.tool_bounds.0.clone();
        canvas(
            move |b, _, _| {
                bounds.borrow_mut().insert(slot, b);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// The top of a tool's button, once drawn.
    pub(super) fn tool_top(&self, slot: usize) -> Option<Pixels> {
        self.tool_bounds.0.borrow().get(&slot).map(|b| b.top())
    }

    /// Puts a tool's menu `width` wide beside its button: to the right of a
    /// column of tools on the left or floating, to the left of tools on the
    /// right, below tools in the top strip.
    pub(super) fn place_tool_menu(&self, menu: Div, slot: usize, width: f32) -> Div {
        let Some(button) = self.tool_bounds.0.borrow().get(&slot).copied() else {
            return menu.left(px(53.)).top(px(self.topbar_height()));
        };
        match self.place(Toolbar::Tools) {
            ToolbarPlace::Top => menu.left(button.left()).top(button.bottom() + px(1.)),
            ToolbarPlace::Right => menu.left(button.left() - px(width + 1.)).top(button.top()),
            ToolbarPlace::Left | ToolbarPlace::Float => {
                menu.left(button.right() + px(1.)).top(button.top())
            }
        }
    }
}
