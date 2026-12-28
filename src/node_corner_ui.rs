//! Rounding and bevelling corners in the node editor: the toolbar's Round and
//! Bevel, their size, and the preview on the canvas until Apply.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::model::MAX_CANVAS_MM;
use lasercraft::node_edit::{self, CornerCut, NodeContour, PathEdit};

pub(super) struct NodeCorner {
    style: CornerCut,
    /// The size typed, in mm; none while the text is not a length.
    size_mm: Option<f64>,
    pub field: LengthField,
    _enter: Subscription,
}

impl Studio {
    /// Start rounding or bevelling the selected corners, or stop when the
    /// style is already chosen.
    fn toggle_node_corner(
        &mut self,
        style: CornerCut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.node_corner.as_mut() {
            Some(corner) if corner.style == style => self.node_corner = None,
            Some(corner) => corner.style = style,
            None => {
                let field = LengthField::new(true, Self::set_node_corner_size, window, cx);
                let enter = cx.subscribe_in(&field.input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.apply_node_corner();
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.notify();
                    }
                });
                self.node_corner = Some(NodeCorner {
                    style,
                    size_mm: Some(2.),
                    field,
                    _enter: enter,
                });
            }
        }
    }

    fn set_node_corner_size(&mut self, mm: Option<f64>, _: &str) {
        let units = self.display_units;
        if let Some(corner) = self.node_corner.as_mut() {
            corner.size_mm = mm;
            if let Some(mm) = mm {
                corner.field.typed(mm, units);
            }
        }
    }

    pub(super) fn ensure_node_corner_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pen.edit.is_none() {
            self.node_corner = None;
        }
        let units = self.display_units;
        if let Some(corner) = self.node_corner.as_mut()
            && corner.size_mm.is_some()
        {
            corner.field.show(corner.size_mm, units, window, cx);
        }
    }

    /// The edit that cuts the selected corners, once there is something to cut.
    fn node_corner_edit(&self) -> Option<PathEdit> {
        let corner = self.node_corner.as_ref()?;
        let nodes = self.node_selected();
        (!nodes.is_empty()).then_some(PathEdit::CutCorners {
            nodes,
            size_mm: corner.size_mm?,
            style: corner.style,
        })
    }

    /// The path with its corners cut, or why they can't be.
    pub(super) fn node_corner_preview(&self) -> Option<Result<Vec<NodeContour>, String>> {
        let edit = self.node_corner_edit()?;
        let mut contours = self.node_contours()?;
        Some(
            node_edit::apply(&mut contours, &edit)
                .map(|()| contours)
                .map_err(|error| error.to_string()),
        )
    }

    /// Cut the selected corners; the tool stays open for the next ones.
    pub(super) fn apply_node_corner(&mut self) {
        match self.node_corner_edit() {
            Some(edit) => self.node_command_clearing(edit),
            None => {
                self.message = Notice::info("Select one or more corners and enter a size");
            }
        }
    }

    /// The toolbar's Round and Bevel, with the size, Apply and what stands in
    /// the way while one is chosen.
    pub(super) fn node_corner_tools(
        &self,
        button: impl Fn(SharedString, SharedString, bool, bool) -> Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.node_corner.as_ref();
        let mut row = div().flex().flex_wrap().items_center().gap(px(2.));
        for (style, id, label, tip) in [
            (
                CornerCut::Round,
                "node-round",
                "Round",
                "Round the selected corners",
            ),
            (
                CornerCut::Bevel,
                "node-bevel",
                "Bevel",
                "Cut the selected corners off straight",
            ),
        ] {
            let on = open.is_some_and(|corner| corner.style == style);
            row = row.child(
                button(id.into(), label.into(), on, true)
                    .on_hover(Studio::hint(tip, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_node_corner(style, window, cx);
                        cx.notify();
                    })),
            );
        }
        let Some(corner) = open else { return row };
        let preview = self.node_corner_preview();
        let ready = matches!(preview, Some(Ok(_)));
        let note = match preview {
            Some(Err(error)) => error,
            None if corner.size_mm.is_none() => "Enter a size".into(),
            None => "Click one or more corners · Shift adds".into(),
            Some(Ok(_)) => String::new(),
        };
        row.child(tr(match corner.style {
            CornerCut::Round => "Radius",
            CornerCut::Bevel => "Distance",
        }))
        .child(
            div()
                .id("node-corner-size")
                .debug_selector(|| "node-corner-size".into())
                .w(px(76.))
                .child(stepped_input(
                    "node-corner-step",
                    &corner.field.input,
                    NumberStep::length(self.display_units, 0.1, MAX_CANVAS_MM).live(),
                    cx,
                )),
        )
        .child(tr(self.display_units.label()))
        .child(
            button("node-corner-apply".into(), "Apply".into(), ready, ready).when(ready, |el| {
                el.on_click(cx.listener(|this, _, _, cx| {
                    this.apply_node_corner();
                    cx.notify();
                }))
            }),
        )
        .child(div().text_color(rgb(palette().text_muted)).child(tr(note)))
    }
}
