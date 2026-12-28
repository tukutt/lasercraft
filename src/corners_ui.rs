//! Corner radius and style of selected rectangles, in the Object tab.
//! The shared `set_corner_radius` action owns the change; the last value
//! set here is also the Rectangle tool's corners for new rectangles.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::corners::{BedCorner, CornerStyle, RectangleCorners, largest_radius};
use lasercraft::model::MAX_CANVAS_MM;

/// The toggles' order, id and hint.
const CORNERS: [(BedCorner, &str, &str); 4] = [
    (BedCorner::TopLeft, "corner-top-left", "Top left corner"),
    (BedCorner::TopRight, "corner-top-right", "Top right corner"),
    (
        BedCorner::BottomLeft,
        "corner-bottom-left",
        "Bottom left corner",
    ),
    (
        BedCorner::BottomRight,
        "corner-bottom-right",
        "Bottom right corner",
    ),
];

const STYLES: [(CornerStyle, &str, &str); 3] = [
    (CornerStyle::Round, "round", "Round"),
    (CornerStyle::InvertedRound, "inverted_round", "Inverted"),
    (CornerStyle::Chamfer, "chamfer", "Chamfer"),
];

impl Studio {
    /// The first selected rectangle, if the selection holds one.
    fn selected_rectangle(&self) -> Option<&Shape> {
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        (self.document.shapes.iter())
            .find(|shape| matches!(shape, Shape::Rectangle { id, .. } if ids.contains(id)))
    }

    /// The corners of the first selected rectangle.
    pub(super) fn selected_rectangle_corners(&self) -> Option<RectangleCorners> {
        match self.selected_rectangle()? {
            Shape::Rectangle { corners, .. } => Some(*corners),
            _ => None,
        }
    }

    /// The corners to show: a selected rectangle's, or the next one's while
    /// the Rectangle tool is in hand.
    fn shown_rectangle_corners(&self) -> Option<RectangleCorners> {
        self.selected_rectangle_corners().or_else(|| {
            (self.tool_options_shown()
                && self.text_armed.is_none()
                && self.drawing.tool == Tool::Rectangle)
                .then_some(self.new_shapes.corners)
        })
    }

    pub(super) fn ensure_corner_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let radius = self.shown_rectangle_corners().map(|c| c.radius);
        let units = self.display_units;
        self.corner_field
            .get_or_insert_with(|| LengthField::new(false, Self::commit_corner_radius, window, cx))
            .show(radius, units, window, cx);
    }

    fn commit_corner_radius(&mut self, radius: Option<f64>, text: &str) {
        let Some(radius) = radius else {
            if !text.trim().is_empty() {
                self.message = Notice::info(message!(
                    "Enter a corner radius in {a}",
                    a = self.display_units.label()
                ));
            }
            return;
        };
        if radius < 0.0 {
            self.message = Notice::error("Corner radius can't be negative");
            return;
        }
        self.new_shapes.corners.radius = radius;
        if radius == 0. {
            self.new_shapes.corners.keep_sharp = Default::default();
        }
        if self
            .selected_rectangle_corners()
            .is_some_and(|corners| corners.radius != radius)
        {
            if let Some(field) = self.corner_field.as_mut() {
                field.forget();
            }
            let targets = &self.selection.observed.targets;
            if let Some(limit) = largest_radius(&self.document, targets).filter(|l| radius > *l) {
                // Shown once the edit applies.
                self.dropped_draft_notice = Some((
                    self.selection.observed.clone(),
                    message!(
                        "That corner radius is too large: limited to {a} {b}, half the shorter side",
                        a = self.display_units.format_length(limit),
                        b = self.display_units.label()
                    ),
                ));
            }
            self.apply_corners(json!({}));
        }
    }

    fn choose_corner_style(&mut self, style: CornerStyle) {
        self.new_shapes.corners.style = style;
        if let Some(corners) = self.selected_rectangle_corners() {
            self.new_shapes.corners.radius = corners.radius;
            self.apply_corners(json!({"style": style}));
        }
    }

    /// The corners that take the radius, as they lie on the bed: the selected
    /// rectangle's, or the next one's.
    fn shaped_corners(&self) -> Vec<BedCorner> {
        let selected = self.selected_rectangle();
        let corners = self.shown_rectangle_corners().unwrap_or_default();
        BedCorner::ALL
            .into_iter()
            .filter(|corner| {
                let index = match selected {
                    Some(shape) => corner.index_in(shape),
                    None => Some(*corner as usize),
                };
                index.is_some_and(|index| !corners.keep_sharp[index])
            })
            .collect()
    }

    /// Round `corner`, or leave it sharp when it already is rounded.
    fn toggle_corner(&mut self, corner: BedCorner) {
        let mut chosen = self.shaped_corners();
        match chosen.iter().position(|c| *c == corner) {
            Some(index) => {
                chosen.remove(index);
            }
            None => chosen.push(corner),
        }
        if chosen.is_empty() {
            self.message = Notice::info("Choose at least one corner, or set the radius to 0");
            return;
        }
        self.new_shapes.corners.keep_sharp = BedCorner::ALL.map(|c| !chosen.contains(&c));
        if let Some(corners) = self.selected_rectangle_corners() {
            self.new_shapes.corners.radius = corners.radius;
            self.apply_corners(json!({"corners": chosen}));
        }
    }

    /// Send the radius, with the style or the corners when they change.
    fn apply_corners(&mut self, mut change: serde_json::Value) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        change["targets"] = json!(self.selection.observed.targets);
        change["radius"] = json!(self.new_shapes.corners.radius);
        change["expected_selection_epoch"] = json!(self.selection.observed.epoch);
        self.dispatch_selection("set_corner_radius", change, Transition::Transformed);
    }

    /// One toggle per corner, drawn as that corner.
    fn corner_toggles(&self, cx: &mut Context<Self>) -> Div {
        let chosen = self.shaped_corners();
        let mut row = div().flex().items_center().gap(px(3.));
        for (corner, name, tip) in CORNERS {
            let on = chosen.contains(&corner);
            let color = rgb(if on {
                palette().accent
            } else {
                palette().text_muted
            });
            let mark = div().size(px(12.)).border_color(color);
            let round = px(if on { 7. } else { 0. });
            let mark = match corner {
                BedCorner::TopLeft => mark.border_t_2().border_l_2().rounded_tl(round),
                BedCorner::TopRight => mark.border_t_2().border_r_2().rounded_tr(round),
                BedCorner::BottomRight => mark.border_b_2().border_r_2().rounded_br(round),
                BedCorner::BottomLeft => mark.border_b_2().border_l_2().rounded_bl(round),
            };
            row = row.child(
                div()
                    .id(name)
                    .debug_selector(move || name.into())
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .when(on, |el| el.bg(rgb(palette().accent_soft)))
                    .cursor_pointer()
                    .hover(|el| el.bg(rgb(palette().window)))
                    .child(mark)
                    .on_hover(Studio::hint(tip, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_corner(corner);
                        cx.notify();
                    })),
            );
        }
        row
    }

    /// Corner radius field and style buttons, for the selected or the next rectangle.
    pub(super) fn corner_controls(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let corners = self.shown_rectangle_corners()?;
        let input = self.corner_field.as_ref()?.input.clone();
        let focus_input = input.clone();
        let step = NumberStep::length(self.display_units, 0., MAX_CANVAS_MM);
        let row = div()
            .flex()
            .flex_wrap()
            .max_w_full()
            .items_center()
            .gap(px(3.))
            .child(tr("Corner radius"))
            .child(
                div()
                    .id("corner-radius")
                    .debug_selector(|| "corner-radius".into())
                    .w(px(72.))
                    .flex_shrink_0()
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
                            focus_input.update(cx, |state, cx| state.focus(window, cx));
                        }),
                    )
                    .on_hover(Studio::hint(
                        "Corner radius · at most half the shorter side · Enter to apply",
                        cx,
                    ))
                    .child(stepped_input("corner-radius-step", &input, step, cx)),
            );
        let mut styles = div().flex().gap(px(3.));
        for (style, key, label) in STYLES {
            let active = corners.style == style;
            styles = styles.child(
                div()
                    .id(SharedString::from(format!("corner-style-{key}")))
                    .debug_selector(move || format!("corner-style-{key}"))
                    .px(px(6.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .text_size(px(10.))
                    .bg(rgb(if active {
                        palette().accent_soft
                    } else {
                        palette().panel
                    }))
                    .cursor_pointer()
                    .hover(|el| el.bg(rgb(palette().window)))
                    .child(tr(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_corner_style(style);
                        cx.notify();
                    })),
            );
        }
        Some(row.child(styles).when(!corners.is_sharp(), |row| {
            row.child(self.corner_toggles(cx))
        }))
    }
}
