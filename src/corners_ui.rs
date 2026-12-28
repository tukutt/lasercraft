//! Corner radius and style of selected rectangles, in the Object tab.
//! The shared `set_corner_radius` action owns the change; the last value
//! set here is also the Rectangle tool's corners for new rectangles.
use super::*;
use crate::length_field_ui::LengthField;
use lasercraft::corners::{CornerStyle, RectangleCorners};

const STYLES: [(CornerStyle, &str, &str); 3] = [
    (CornerStyle::Round, "round", "Round"),
    (CornerStyle::InvertedRound, "inverted_round", "Inverted"),
    (CornerStyle::Chamfer, "chamfer", "Chamfer"),
];

impl Studio {
    /// The corners of the first selected rectangle, if the selection holds one.
    pub(super) fn selected_rectangle_corners(&self) -> Option<RectangleCorners> {
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Rectangle { id, corners, .. } if ids.contains(id) => Some(*corners),
            _ => None,
        })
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
                self.message = Notice::info(format!(
                    "Enter a corner radius in {}",
                    self.display_units.label()
                ));
            }
            return;
        };
        if radius < 0.0 {
            self.message = Notice::error("Corner radius can't be negative");
            return;
        }
        self.new_shapes.corners.radius = radius;
        if self
            .selected_rectangle_corners()
            .is_some_and(|corners| corners.radius != radius)
        {
            if let Some(field) = self.corner_field.as_mut() {
                field.forget();
            }
            self.apply_corners(None);
        }
    }

    fn choose_corner_style(&mut self, style: CornerStyle) {
        self.new_shapes.corners.style = style;
        if let Some(corners) = self.selected_rectangle_corners() {
            self.new_shapes.corners.radius = corners.radius;
            self.apply_corners(Some(style));
        }
    }

    fn apply_corners(&mut self, style: Option<CornerStyle>) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        self.dispatch_selection(
            "set_corner_radius",
            json!({
                "targets": self.selection.observed.targets,
                "radius": self.new_shapes.corners.radius,
                "style": style,
                "expected_selection_epoch": self.selection.observed.epoch
            }),
            Transition::Transformed,
        );
    }

    /// Corner radius field and style buttons, for the selected or the next rectangle.
    pub(super) fn corner_controls(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let corners = self.shown_rectangle_corners()?;
        let input = self.corner_field.as_ref()?.input.clone();
        let focus_input = input.clone();
        let mut row = div()
            .flex()
            .flex_wrap()
            .max_w_full()
            .items_center()
            .gap(px(3.))
            .child("Corner radius")
            .child(
                div()
                    .id("corner-radius")
                    .debug_selector(|| "corner-radius".into())
                    .w(px(56.))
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
                    .child(Input::new(&input)),
            );
        for (style, key, label) in STYLES {
            let active = corners.style == style;
            row = row.child(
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
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_corner_style(style);
                        cx.notify();
                    })),
            );
        }
        Some(row)
    }
}
