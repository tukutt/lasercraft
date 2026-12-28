//! Placing Cut tabs by hand on the canvas: a click on an outline of the
//! object adds a tab, a click on a tab removes it. Each click is one
//! `set_hand_tabs` edit; the geometry lives in `lasercraft::hand_tabs`.
use super::pen_ui::{near, to_mm, to_px};
use super::*;
use lasercraft::hand_tabs;
use lasercraft::model::Point;

/// Pointer reach of a tab or an outline, in pixels.
const REACH_PX: f32 = 8.;

impl Studio {
    /// The one selected object, when it is cut with tabs.
    fn tabbed_shape(&self) -> Option<u64> {
        if self.scene != Scene::Editor {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let [id] = ids.as_slice() else { return None };
        let assignment = self.document.vector_assignment(*id).ok()?;
        (assignment.active_operation == VectorOperation::Cut
            && assignment.cut.settings.cut_options.tabs_enabled)
            .then_some(*id)
    }

    /// The object tabs are being placed on; selecting something else, or
    /// turning its tabs off, ends it.
    pub(crate) fn placing_tabs(&self) -> Option<u64> {
        self.tab_placing
            .filter(|id| self.tabbed_shape() == Some(*id))
    }

    /// The placed tabs of object `id`, on its outline.
    fn placed_tabs(&self, id: u64) -> Vec<Point> {
        let shape = self.document.shapes.iter().find(|s| s.id() == id);
        let assignment = self.document.vector_assignment(id).ok();
        shape.zip(assignment).map_or_else(Vec::new, |(shape, a)| {
            hand_tabs::positions(shape, &a.hand_tabs)
                .into_iter()
                .map(|p| hand_tabs::nearest_point(shape, p).map_or(p, |(p, _)| p))
                .collect()
        })
    }

    fn set_placed_tabs(&mut self, id: u64, points: Vec<Point>) {
        self.pen_command("set_hand_tabs", json!({"id": id, "points": points}), |_| {});
    }

    fn toggle_tab_placing(&mut self) {
        if self.placing_tabs().is_some() {
            self.finish_tab_placing();
            return;
        }
        let Some(id) = self.tabbed_shape() else {
            self.message = Notice::info("Select one object that is cut with tabs");
            return;
        };
        self.change_draw_tool(Tool::Select);
        self.tab_placing = Some(id);
        self.message = Notice::progress(
            "Click an outline to add a tab, or a tab to remove it · Escape to finish",
        );
    }

    fn finish_tab_placing(&mut self) {
        if self.tab_placing.take().is_some() {
            self.message.clear();
        }
    }

    /// A pointer press on the bed; true while tabs are being placed.
    pub(crate) fn tab_mouse_down(
        &mut self,
        position: (f32, f32),
        layout: drawing_ui::Layout,
    ) -> bool {
        let Some(id) = self.placing_tabs() else {
            self.tab_placing = None;
            return false;
        };
        let mut tabs = self.placed_tabs(id);
        if let Some(hit) = tabs
            .iter()
            .position(|&tab| near(to_px(layout, tab), position, REACH_PX))
        {
            tabs.remove(hit);
            self.set_placed_tabs(id, tabs);
            return true;
        }
        let shape = self.document.shapes.iter().find(|s| s.id() == id);
        let on_outline = shape
            .and_then(|shape| hand_tabs::nearest_point(shape, to_mm(layout, position)))
            .filter(|&(point, _)| near(to_px(layout, point), position, REACH_PX));
        match on_outline {
            Some((point, _)) => {
                tabs.push(point);
                self.set_placed_tabs(id, tabs);
            }
            None => {
                self.message = Notice::info("Click on a closed outline of the selected object");
            }
        }
        true
    }

    /// Enter and Escape finish placing tabs.
    pub(crate) fn tab_key(&mut self, event: &KeyDownEvent) -> bool {
        let ends = matches!(event.keystroke.key.as_str(), "enter" | "escape")
            && !event.keystroke.modifiers.modified();
        if !ends || self.placing_tabs().is_none() {
            return false;
        }
        self.finish_tab_placing();
        true
    }

    /// The tabs of the object they are being placed on.
    pub(crate) fn tab_overlay(&self) -> Option<impl IntoElement + use<>> {
        let id = self.placing_tabs()?;
        let layout = current_layout(&self.drawing_layout)?;
        let tabs = self.placed_tabs(id);
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    for &tab in &tabs {
                        let (x, y) = to_px(layout, tab);
                        let dot =
                            Bounds::new(point(px(x - 5.), px(y - 5.)), size(px(10.), px(10.)));
                        window.paint_quad(
                            fill(dot, rgb(palette().accent))
                                .corner_radii(px(5.))
                                .border_widths(px(2.))
                                .border_color(rgb(palette().panel)),
                        );
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }

    /// Place and remove buttons under the Tabs option, for one object.
    pub(crate) fn placed_tabs_rows(&self, cx: &mut Context<Self>) -> Div {
        let Some(id) = self.tabbed_shape() else {
            return div();
        };
        let count = self
            .document
            .vector_assignment(id)
            .map_or(0, |a| a.hand_tabs.len());
        let placing = self.placing_tabs().is_some();
        let button = |id: &'static str, label: String| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_1()
                .py(px(4.))
                .flex()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(palette().window)))
                .child(label)
        };
        div()
            .mt(px(6.))
            .pl(px(30.))
            .pr(px(18.))
            .flex()
            .gap(px(4.))
            .text_size(px(11.))
            .child(
                button(
                    "cut-option-tabs-place",
                    if placing {
                        "Done"
                    } else {
                        "Place tabs by hand"
                    }
                    .into(),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_tab_placing();
                    // The canvas takes Escape while placing.
                    if let Some(focus) = this.drawing_focus.as_ref() {
                        focus.focus(window, cx);
                    }
                    cx.notify();
                })),
            )
            .when(count > 0, |row| {
                row.child(
                    button("cut-option-tabs-clear", format!("Remove placed ({count})")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_placed_tabs(id, Vec::new());
                            cx.notify();
                        }),
                    ),
                )
            })
    }
}
