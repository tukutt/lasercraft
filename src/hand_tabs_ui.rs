//! Placing Cut tabs and start points by hand on the canvas: a click on an
//! outline of the object adds one, a click on one removes it. Each click is one
//! `set_hand_tabs` or `set_start_points` edit; the geometry lives in
//! `lasercraft::hand_tabs`.
use super::pen_ui::{near, to_mm, to_px};
use super::*;
use lasercraft::hand_tabs;
use lasercraft::model::Point;

/// Pointer reach of a tab or an outline, in pixels.
const REACH_PX: f32 = 8.;

/// What clicks on an outline place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placing {
    Tabs,
    /// Where the cut starts, one on each outline.
    Start,
}
impl Placing {
    fn command(self) -> &'static str {
        match self {
            Self::Tabs => "set_hand_tabs",
            Self::Start => "set_start_points",
        }
    }
}

impl Studio {
    /// The one selected object, when it is cut, and with tabs to place those.
    fn placeable_shape(&self, kind: Placing) -> Option<u64> {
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
            && (kind == Placing::Start || assignment.cut.settings.cut_options.tabs_enabled))
            .then_some(*id)
    }

    /// The object tabs or start points are being placed on; selecting something
    /// else, or turning its tabs off, ends it.
    pub(crate) fn placing_tabs(&self) -> Option<(u64, Placing)> {
        self.tab_placing
            .filter(|&(id, kind)| self.placeable_shape(kind) == Some(id))
    }

    /// The placed tabs or start points of object `id`, on its outline.
    fn placed_tabs(&self, id: u64, kind: Placing) -> Vec<Point> {
        let shape = self.document.shapes.iter().find(|s| s.id() == id);
        let assignment = self.document.vector_assignment(id).ok();
        shape.zip(assignment).map_or_else(Vec::new, |(shape, a)| {
            let placed = match kind {
                Placing::Tabs => &a.hand_tabs,
                Placing::Start => &a.start_points,
            };
            hand_tabs::positions(shape, placed)
                .into_iter()
                .map(|p| hand_tabs::nearest_point(shape, p).map_or(p, |(p, _)| p))
                .collect()
        })
    }

    fn set_placed_tabs(&mut self, id: u64, kind: Placing, points: Vec<Point>) {
        self.pen_command(kind.command(), json!({"id": id, "points": points}), |_| {});
    }

    fn toggle_tab_placing(&mut self, kind: Placing) {
        if self
            .placing_tabs()
            .is_some_and(|(_, placing)| placing == kind)
        {
            self.finish_tab_placing();
            return;
        }
        let Some(id) = self.placeable_shape(kind) else {
            self.message = Notice::info(match kind {
                Placing::Tabs => "Select one object that is cut with tabs",
                Placing::Start => "Select one object that is cut",
            });
            return;
        };
        self.change_draw_tool(Tool::Select);
        self.tab_placing = Some((id, kind));
        self.message = Notice::progress(match kind {
            Placing::Tabs => {
                "Click an outline to add a tab, or a tab to remove it · Escape to finish"
            }
            Placing::Start => {
                "Click an outline where its cut should start, or a start point to remove it · Escape to finish"
            }
        });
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
        let Some((id, kind)) = self.placing_tabs() else {
            self.tab_placing = None;
            return false;
        };
        let mut tabs = self.placed_tabs(id, kind);
        if let Some(hit) = tabs
            .iter()
            .position(|&tab| near(to_px(layout, tab), position, REACH_PX))
        {
            tabs.remove(hit);
            self.set_placed_tabs(id, kind, tabs);
            return true;
        }
        let shape = self.document.shapes.iter().find(|s| s.id() == id);
        let on_outline = shape
            .and_then(|shape| hand_tabs::nearest_point(shape, to_mm(layout, position)))
            .filter(|&(point, _)| near(to_px(layout, point), position, REACH_PX));
        match on_outline {
            Some((point, _)) => {
                tabs.push(point);
                self.set_placed_tabs(id, kind, tabs);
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
        let (id, kind) = self.placing_tabs()?;
        let layout = current_layout(&self.drawing_layout)?;
        let tabs = self.placed_tabs(id, kind);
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
                                .corner_radii(px(match kind {
                                    Placing::Tabs => 5.,
                                    Placing::Start => 1.,
                                }))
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

    /// Place and remove buttons for the tabs or the start points of one object.
    pub(crate) fn placed_tabs_rows(&self, kind: Placing, cx: &mut Context<Self>) -> Div {
        let Some(id) = self.placeable_shape(kind) else {
            return div();
        };
        let count = self.placed_tabs(id, kind).len();
        let placing = self.placing_tabs().is_some_and(|(_, k)| k == kind);
        let (place, clear, label, remove) = match kind {
            Placing::Tabs => (
                "cut-option-tabs-place",
                "cut-option-tabs-clear",
                "Place tabs by hand",
                t!("Remove placed ({count})", count = count),
            ),
            Placing::Start => (
                "cut-option-start-place",
                "cut-option-start-clear",
                "Pick start point",
                "Default start".to_owned(),
            ),
        };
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
                .child(tr(label))
        };
        div()
            .mt(px(6.))
            .pl(px(30.))
            .pr(px(18.))
            .flex()
            .gap(px(4.))
            .text_size(px(11.))
            .child(
                button(place, if placing { "Done" } else { label }.into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.toggle_tab_placing(kind);
                        // The canvas takes Escape while placing.
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.notify();
                    },
                )),
            )
            .when(count > 0, |row| {
                row.child(
                    button(clear, remove).on_click(cx.listener(move |this, _, _, cx| {
                        this.set_placed_tabs(id, kind, Vec::new());
                        cx.notify();
                    })),
                )
            })
    }
}
