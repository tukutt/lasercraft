//! Options of one selected line, path or group in the Object tab. The shared
//! `set_line` command owns the line's length and direction. Edit nodes is here
//! for every shape with nodes, and in the toolbar while this panel is closed.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::model::MAX_CANVAS_MM;
use lasercraft::node_edit;

/// The length and direction fields of a selected line.
pub(super) struct LineFields {
    pub length: LengthField,
    /// Degrees, shown and typed as they are in either display unit.
    pub angle: LengthField,
}

impl Studio {
    /// The only shape the selection resolves to.
    fn selected_leaf(&self) -> Option<&Shape> {
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let [id] = ids.as_slice() else { return None };
        self.document.shapes.iter().find(|shape| shape.id() == *id)
    }

    /// The selected line with its length in mm and its direction in degrees.
    fn selected_line(&self) -> Option<(u64, f64, f64)> {
        let shape = self.selected_leaf()?;
        let (length, degrees) = shape.line_measure().ok()?;
        Some((shape.id(), length, degrees))
    }

    pub(super) fn ensure_line_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.selected_line();
        let units = self.display_units;
        let fields = self.line_fields.get_or_insert_with(|| LineFields {
            length: LengthField::new(false, Self::commit_line_length, window, cx),
            angle: LengthField::new(
                false,
                |this, _, text| this.commit_line_angle(text),
                window,
                cx,
            ),
        });
        fields
            .length
            .show(line.map(|(_, length, _)| length), units, window, cx);
        fields.angle.show(
            line.map(|(_, _, degrees)| degrees),
            DisplayUnits::Mm,
            window,
            cx,
        );
    }

    fn commit_line_length(&mut self, length: Option<f64>, text: &str) {
        let Some((id, old, _)) = self.selected_line() else {
            return;
        };
        match length {
            Some(length) if length == old => {}
            Some(length) if length > 0. => self.apply_line(id, json!({ "length_mm": length })),
            _ if text.trim().is_empty() => self.forget_line_fields(),
            _ => {
                self.message = Notice::error(message!(
                    "Enter a line length above 0 {a}",
                    a = self.display_units.label()
                ));
            }
        }
    }

    fn commit_line_angle(&mut self, text: &str) {
        let Some((id, _, old)) = self.selected_line() else {
            return;
        };
        let text = text.trim();
        // The rounded text as shown is not an edit.
        if text == DisplayUnits::Mm.format_length(old) {
            return;
        }
        match DisplayUnits::Mm.parse_length(text) {
            Some(degrees) => self.apply_line(id, json!({ "angle_degrees": degrees })),
            None if text.is_empty() => self.forget_line_fields(),
            None => self.message = Notice::error("Enter the line's angle in degrees"),
        }
    }

    /// Show the line's own values again, whatever was typed.
    fn forget_line_fields(&mut self) {
        if let Some(fields) = self.line_fields.as_mut() {
            fields.length.forget();
            fields.angle.forget();
        }
    }

    fn apply_line(&mut self, id: u64, mut arguments: serde_json::Value) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        self.forget_line_fields();
        arguments["id"] = json!(id);
        arguments["expected_selection_epoch"] = json!(self.selection.observed.epoch);
        self.dispatch_selection("set_line", arguments, Transition::Transformed);
    }

    /// Options of the selected line, path or group.
    pub(super) fn shape_options(&self, cx: &mut Context<Self>) -> Option<Div> {
        let row = || div().flex().flex_wrap().items_center().gap(px(6.));
        let muted = |text: String| div().text_color(rgb(palette().text_muted)).child(tr(text));
        if let [SelectionTarget::Group { .. }] = self.selection.observed.targets.as_slice() {
            let count = lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &self.selection.observed.targets,
            )
            .ok()?
            .len();
            let objects = format!("{count} {}", if count == 1 { "object" } else { "objects" });
            return Some(row().child(muted(objects).debug_selector(|| "group-count".into())));
        }
        let shape = self.selected_leaf()?;
        match shape {
            Shape::Line { .. } => {
                let fields = self.line_fields.as_ref()?;
                Some(
                    row()
                        .child(tr("Length"))
                        .child(line_input(
                            "line-length",
                            "Length of the line; its start stays put · Enter to apply",
                            &fields.length,
                            NumberStep::length(self.display_units, 0.1, MAX_CANVAS_MM),
                            cx,
                        ))
                        .child(tr(self.display_units.label()))
                        .child(tr("Direction"))
                        .child(line_input(
                            "line-angle",
                            "Degrees clockwise from pointing right · Enter to apply",
                            &fields.angle,
                            NumberStep::number(-360., 360.),
                            cx,
                        ))
                        .child("°"),
                )
            }
            Shape::Path { .. } | Shape::CurvePath { .. } | Shape::Outline { .. } => {
                let facts = path_facts(&node_edit::editable(shape).ok()?);
                Some(row().child(muted(facts).debug_selector(|| "path-facts".into())))
            }
            _ => None,
        }
    }

    /// Node editing, for one shape that has nodes.
    pub(super) fn edit_nodes_option(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        node_edit::editable(self.selected_leaf()?).ok()?;
        Some(
            option_button("path-edit-nodes", "Edit nodes")
                .on_click(cx.listener(|this, _, window, cx| this.open_node_edit(window, cx))),
        )
    }
}

/// "5 nodes · Closed"; a compound path also says how many paths it joins.
fn path_facts(contours: &[node_edit::NodeContour]) -> String {
    let nodes: usize = contours.iter().map(|contour| contour.nodes.len()).sum();
    let closed = contours.iter().filter(|contour| contour.closed).count();
    let state = if closed == contours.len() {
        "Closed"
    } else if closed == 0 {
        "Open"
    } else {
        "Open and closed"
    };
    let nodes = format!("{nodes} {}", if nodes == 1 { "node" } else { "nodes" });
    match contours.len() {
        0 | 1 => format!("{nodes} · {state}"),
        paths => t!(
            "{nodes} in {paths} paths · {state}",
            nodes = nodes,
            paths = paths,
            state = state
        ),
    }
}

pub(super) fn option_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .focusable()
        .tab_stop(true)
        .px(px(8.))
        .h(px(28.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(palette().divider))
        .focus_visible(|style| style.border_color(rgb(palette().accent)))
        .hover(|style| style.bg(rgb(palette().window)))
        .cursor_pointer()
        .child(tr(label))
}

pub(super) fn line_input(
    id: &'static str,
    hint: &'static str,
    field: &LengthField,
    step: NumberStep,
    cx: &mut Context<Studio>,
) -> Stateful<Div> {
    let focus = field.input.clone();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .w(px(76.))
        .h(px(28.))
        .px(px(4.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(palette().divider))
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, window, cx| {
                focus.update(cx, |state, cx| state.focus(window, cx));
            }),
        )
        .on_hover(Studio::hint(hint, cx))
        .child(stepped_input(format!("{id}-step"), &field.input, step, cx))
}

#[cfg(test)]
mod tests {
    use super::path_facts;
    use lasercraft::node_edit;

    #[test]
    fn path_facts_count_nodes_paths_and_open_ends() {
        let contour = |nodes: usize, closed| node_edit::NodeContour {
            nodes: vec![node_edit::Node::corner(lasercraft::model::Point { x: 0., y: 0. }); nodes],
            closed,
        };
        assert_eq!(path_facts(&[contour(1, false)]), "1 node · Open");
        assert_eq!(path_facts(&[contour(4, true)]), "4 nodes · Closed");
        assert_eq!(
            path_facts(&[contour(4, true), contour(3, true)]),
            "7 nodes in 2 paths · Closed"
        );
        assert_eq!(
            path_facts(&[contour(4, true), contour(3, false)]),
            "7 nodes in 2 paths · Open and closed"
        );
    }
}
