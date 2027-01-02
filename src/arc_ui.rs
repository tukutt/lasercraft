//! The arc tools (Shapes ▸ Arc and Arc from centre). Arc takes both ends,
//! then a point the arc passes through; Arc from centre takes the centre, the
//! start, then how far round to go. Points snap like the other drawing tools.
//! The Object tab shows the radius and angle, and a typed one is held until
//! the arc is drawn. The shared `create_arc` command adds the arc.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::NumberStep;
use lasercraft::arc::{Arc as CircleArc, MIN_RADIUS_MM};
use lasercraft::model::MAX_CANVAS_MM;
use lasercraft::model::Point as Mm;

/// The arc being drawn.
#[derive(Clone, Debug, Default)]
pub(super) struct ArcDraft {
    /// The points placed: both ends, or the centre and the start.
    placed: Vec<Mm>,
    pointer: Option<Mm>,
    /// Typed values, held until the arc is drawn.
    radius: Option<f64>,
    angle: Option<f64>,
    /// How far round from the start the pointer has gone, in degrees.
    turned: f64,
}

/// The Object tab's fields while an arc tool is on.
pub(super) struct ArcFields {
    radius: LengthField,
    /// Degrees, shown and typed as they are in either display unit.
    angle: LengthField,
    _enter: [Subscription; 2],
}

fn distance(a: Mm, b: Mm) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

impl ArcDraft {
    /// The arc as it would be drawn now, once two points are placed.
    fn arc(&self, tool: Tool) -> Option<Result<CircleArc, lasercraft::model::DocumentError>> {
        let &[first, second] = self.placed.as_slice() else {
            return None;
        };
        if tool == Tool::ArcCenter {
            return Some(
                CircleArc {
                    center: first,
                    radius_mm: self.radius.unwrap_or_else(|| distance(first, second)),
                    start_degrees: (second.y - first.y).atan2(second.x - first.x).to_degrees(),
                    sweep_degrees: self.angle.unwrap_or(self.turned),
                }
                .checked(),
            );
        }
        let pointer = self.pointer?;
        // The arc bulges to the pointer's side of the line between the ends.
        let side = (second.x - first.x) * (pointer.y - first.y)
            - (second.y - first.y) * (pointer.x - first.x);
        let side = if side > 0. { -1. } else { 1. };
        let free = CircleArc::through(first, pointer, second);
        Some(match (self.radius, self.angle) {
            (_, Some(angle)) => CircleArc::between(first, second, angle.abs() * side),
            (Some(radius), None) => {
                let like = free.map_or(side, |arc| arc.sweep_degrees);
                CircleArc::with_radius(first, second, radius, like)
            }
            _ => free,
        })
    }

    /// The radius and angle to show: typed, or as the pointer has them.
    fn shown(&self, tool: Tool) -> (Option<f64>, Option<f64>) {
        let arc = self.arc(tool).and_then(Result::ok);
        let to_pointer = match (tool, self.placed.as_slice(), self.pointer) {
            (Tool::ArcCenter, &[center], Some(pointer)) => Some(distance(center, pointer)),
            _ => None,
        };
        let angle = arc.map(|arc| match tool {
            Tool::ArcCenter => arc.sweep_degrees,
            _ => arc.sweep_degrees.abs(),
        });
        (
            self.radius.or(arc.map(|arc| arc.radius_mm)).or(to_pointer),
            self.angle.or(angle),
        )
    }

    /// Follow the pointer; around a centre, count its way round so an arc
    /// can pass a half turn either way.
    fn follow(&mut self, tool: Tool, to: Mm, shift: bool) {
        self.pointer = Some(to);
        if let (Tool::ArcCenter, &[center, start]) = (tool, self.placed.as_slice())
            && distance(center, to) > MIN_RADIUS_MM
        {
            let round = |p: Mm| (p.y - center.y).atan2(p.x - center.x).to_degrees();
            let ahead = round(to) - round(start) - self.turned;
            let step = (ahead + 180.).rem_euclid(360.) - 180.;
            self.turned = (self.turned + step).clamp(-359.9, 359.9);
            if shift {
                self.turned = (self.turned / 15.).round() * 15.;
            }
        }
    }
}

impl Studio {
    pub(super) fn arc_tool(&self) -> bool {
        matches!(self.drawing.tool, Tool::Arc | Tool::ArcCenter)
    }

    /// What the next click places.
    fn arc_step(&self) -> &'static str {
        match (self.drawing.tool, self.arc.placed.len()) {
            (Tool::ArcCenter, 0) => "Click the centre of the arc",
            (Tool::ArcCenter, 1) => "Click where the arc starts",
            (Tool::ArcCenter, _) => "Click where the arc ends · Shift for 15° steps",
            (_, 0) => "Click one end of the arc",
            (_, 1) => "Click the other end",
            _ => "Click a point the arc passes through",
        }
    }

    /// Moves the arc being drawn to the pointer; true when an arc tool is on.
    pub(super) fn arc_move(&mut self, position: (f32, f32), modifiers: Modifiers) -> bool {
        if !self.arc_tool() || self.scene != Scene::Editor {
            return false;
        }
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return false;
        };
        let to = pen_ui::to_mm(layout, self.snap_pointer(position, modifiers.control));
        self.arc.follow(self.drawing.tool, to, modifiers.shift);
        true
    }

    /// A click with an arc tool: places its next point, or draws the arc.
    pub(super) fn arc_click(&mut self, position: (f32, f32), modifiers: Modifiers) -> bool {
        if !self.arc_move(position, modifiers) {
            return false;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return true;
        }
        let Some(at) = self.arc.pointer else {
            return true;
        };
        match self.arc.placed.as_slice() {
            [_, _] => {
                self.finish_arc();
                return true;
            }
            [first] if distance(*first, at) < MIN_RADIUS_MM => {
                self.message = Notice::warning("Click a point further away");
                return true;
            }
            _ => self.arc.placed.push(at),
        }
        self.message = Notice::info(self.arc_step());
        true
    }

    /// Draws the arc once its points are placed.
    fn finish_arc(&mut self) {
        let arc = match self.arc.arc(self.drawing.tool) {
            Some(Ok(arc)) => arc,
            Some(Err(reason)) => {
                self.message = Notice::error(reason.to_string());
                return;
            }
            None => {
                self.message = Notice::info(self.arc_step());
                return;
            }
        };
        let arguments = json!({
            "arc": lasercraft::arc::ArcSpec::Center(arc),
            "expected_selection_epoch": self.selection.observed.epoch,
            "layer": self.new_object_layer(),
        });
        self.pen_command("create_arc", arguments, |studio| {
            studio.end_arc();
            studio.message = Notice::done("Arc created");
        });
    }

    /// Forgets the arc being drawn; true if there was one. Its fields go too,
    /// so leaving one doesn't hold its text for the next arc.
    pub(super) fn end_arc(&mut self) -> bool {
        self.snap_aids.drawing.clear();
        self.arc_fields = None;
        !std::mem::take(&mut self.arc).placed.is_empty()
    }

    pub(super) fn ensure_arc_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.arc_tool() {
            self.arc_fields = None;
            return;
        }
        let units = self.display_units;
        let (radius, angle) = self.arc.shown(self.drawing.tool);
        let fields = self.arc_fields.get_or_insert_with(|| {
            let radius = LengthField::new(true, Self::hold_arc_radius, window, cx);
            let angle =
                LengthField::new(true, |this, _, text| this.hold_arc_angle(text), window, cx);
            // Enter also draws the arc when its points are placed.
            let _enter = [&radius, &angle].map(|field| {
                cx.subscribe_in(
                    &field.input,
                    window,
                    |this: &mut Self, _, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            this.finish_arc();
                            // Drawn: the keyboard goes back to the canvas.
                            if this.arc_fields.is_none()
                                && let Some(focus) = this.drawing_focus.as_ref()
                            {
                                focus.focus(window, cx);
                            }
                            cx.notify();
                        }
                    },
                )
            });
            ArcFields {
                radius,
                angle,
                _enter,
            }
        });
        for (field, value, units) in [
            (&mut fields.radius, radius, units),
            (&mut fields.angle, angle, DisplayUnits::Mm),
        ] {
            // Text being typed stays as it is.
            if !field.input.read(cx).focus_handle(cx).is_focused(window) {
                field.show(value, units, window, cx);
            }
        }
    }

    /// Blank lets the pointer choose again.
    fn hold_arc_radius(&mut self, radius: Option<f64>, text: &str) {
        let (shown, _) = self.arc.shown(self.drawing.tool);
        match radius {
            Some(radius) if Some(radius) == shown => return,
            _ => self.arc.radius = radius.filter(|radius| *radius > 0.),
        }
        // Two ends and a radius fix the angle, and the other way round.
        if self.drawing.tool == Tool::Arc && self.arc.radius.is_some() {
            self.arc.angle = None;
        }
        self.arc_field_message(self.arc.radius.is_some(), text, "radius above 0");
    }

    fn hold_arc_angle(&mut self, text: &str) {
        let (_, shown) = self.arc.shown(self.drawing.tool);
        if shown.is_some_and(|shown| DisplayUnits::Mm.format_length(shown) == text.trim()) {
            return;
        }
        self.arc.angle = DisplayUnits::Mm
            .parse_length(text)
            .filter(|angle| *angle != 0.);
        if self.drawing.tool == Tool::Arc && self.arc.angle.is_some() {
            self.arc.radius = None;
        }
        self.arc_field_message(self.arc.angle.is_some(), text, "angle in degrees");
    }

    fn arc_field_message(&mut self, held: bool, text: &str, what: &str) {
        self.message = if held || text.trim().is_empty() {
            Notice::info(self.arc_step())
        } else {
            Notice::error(message!("Enter a {what}", what = what))
        };
    }

    /// The Object tab's row while an arc tool is on.
    pub(super) fn arc_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let fields = self.arc_fields.as_ref()?;
        Some(
            div()
                .px(px(16.))
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .debug_selector(|| "arc-step".into())
                        .text_color(rgb(palette().text_muted))
                        .child(tr(self.arc_step())),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(tr("Radius"))
                        .child(shape_options_ui::line_input(
                            "arc-radius",
                            "Type a radius to hold it · Enter draws the arc once its points are placed",
                            &fields.radius,
                            NumberStep::length(self.display_units, 0.1, MAX_CANVAS_MM).live(),
                            cx,
                        ))
                        .child(tr(self.display_units.label()))
                        .child(tr("Angle"))
                        .child(shape_options_ui::line_input(
                            "arc-angle",
                            "Type an angle to hold it; from a centre, below 0 runs anticlockwise · Enter draws the arc",
                            &fields.angle,
                            NumberStep::number(-360., 360.).live(),
                            cx,
                        ))
                        .child("°"),
                ),
        )
    }

    /// The arc being drawn, its placed points and, from a centre, its spokes.
    pub(super) fn arc_overlay(&self, viewport: Viewport) -> Option<impl IntoElement + use<>> {
        if !self.arc_tool() {
            return None;
        }
        let arc = self.arc.arc(self.drawing.tool).and_then(Result::ok);
        let mut spokes = Vec::new();
        let curve: Vec<Mm> = arc.map_or_else(Vec::new, |arc| {
            let at =
                |step: i32| arc.at(arc.start_degrees + arc.sweep_degrees * f64::from(step) / 96.);
            if self.drawing.tool == Tool::ArcCenter {
                spokes = vec![at(0), arc.center, at(96)];
            }
            (0..=96).map(at).collect()
        });
        if curve.is_empty()
            && let (&[first], Some(pointer)) = (self.arc.placed.as_slice(), self.arc.pointer)
        {
            spokes = vec![first, pointer];
        }
        let dots = self.arc.placed.clone();
        (!dots.is_empty()).then(|| {
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let at = |p: &Mm| {
                        point(
                            bounds.origin.x + px(viewport.x(p.x)),
                            bounds.origin.y + px(viewport.y(p.y)),
                        )
                    };
                    for (line, width, colour) in [
                        (&spokes, 1., palette().text_muted),
                        (&curve, 2., palette().accent),
                    ] {
                        let mut path = PathBuilder::stroke(px(width));
                        for (index, p) in line.iter().enumerate() {
                            match index {
                                0 => path.move_to(at(p)),
                                _ => path.line_to(at(p)),
                            }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(colour));
                        }
                    }
                    for dot in &dots {
                        let half = point(px(3.), px(3.));
                        let square = Bounds::from_corners(at(dot) - half, at(dot) + half);
                        window.paint_quad(gpui::fill(square, rgb(palette().accent)));
                    }
                },
            )
            .absolute()
            .inset_0()
        })
    }
}

#[cfg(test)]
impl Studio {
    /// The text of the Object tab's radius or angle field.
    pub(super) fn arc_field_text(&self, angle: bool, cx: &App) -> String {
        let fields = self.arc_fields.as_ref().expect("an arc tool is on");
        let field = if angle { &fields.angle } else { &fields.radius };
        field.input.read(cx).value().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{ArcDraft, Mm, Tool};

    fn p(x: f64, y: f64) -> Mm {
        Mm { x, y }
    }

    #[test]
    fn an_arc_from_a_centre_follows_the_pointer_past_a_half_turn() {
        let mut draft = ArcDraft {
            placed: vec![p(50., 50.), p(60., 50.)],
            ..Default::default()
        };
        let sweep = |draft: &ArcDraft| {
            let arc = draft.arc(Tool::ArcCenter).unwrap().unwrap();
            arc.sweep_degrees
        };
        for degrees in [60_f64, 120., 180., 240.] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            draft.follow(Tool::ArcCenter, p(50. + 30. * cos, 50. + 30. * sin), false);
        }
        assert!((sweep(&draft) - 240.).abs() < 1e-9);
        // Shift snaps to 15°, and back past the start runs anticlockwise.
        draft.follow(Tool::ArcCenter, p(50.5, 0.), true);
        assert_eq!(sweep(&draft), 270.);
        for at in [p(0., 50.), p(50., 100.), p(100., 50.), p(50., 0.)] {
            draft.follow(Tool::ArcCenter, at, false);
        }
        assert!((sweep(&draft) + 90.).abs() < 1e-9);
        // Typed values win; the start keeps its direction.
        (draft.radius, draft.angle) = (Some(25.), Some(45.));
        let arc = draft.arc(Tool::ArcCenter).unwrap().unwrap();
        assert_eq!((arc.radius_mm, arc.sweep_degrees), (25., 45.));
        assert_eq!(draft.shown(Tool::ArcCenter), (Some(25.), Some(45.)));
    }

    #[test]
    fn a_typed_radius_or_angle_keeps_both_ends_and_the_pointers_side() {
        let mut draft = ArcDraft {
            placed: vec![p(10., 50.), p(50., 50.)],
            pointer: Some(p(30., 45.)),
            ..Default::default()
        };
        let arc = |draft: &ArcDraft| draft.arc(Tool::Arc).unwrap();
        draft.radius = Some(20.);
        assert!((arc(&draft).unwrap().sweep_degrees - 180.).abs() < 1e-6);
        draft.pointer = Some(p(30., 55.));
        assert!((arc(&draft).unwrap().sweep_degrees + 180.).abs() < 1e-6);
        draft.radius = Some(19.);
        assert!(arc(&draft).is_err());
        (draft.radius, draft.angle) = (None, Some(90.));
        assert!((arc(&draft).unwrap().sweep_degrees + 90.).abs() < 1e-9);
        // The pointer on the line between the ends draws nothing.
        (draft.angle, draft.pointer) = (None, Some(p(30., 50.)));
        assert!(arc(&draft).is_err());
        assert_eq!(draft.shown(Tool::Arc), (None, None));
    }
}
