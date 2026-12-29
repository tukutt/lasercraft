//! Drawing pen settings in Properties: Line or Fill, pressure, speed, passes and
//! the Fill line spacing.
use super::*;
use lasercraft::material_context::{
    FOIL_PRESSURE_RANGE_G, FOIL_SPACING_RANGE_MM, FOIL_SPEED_RANGE_MM_S, FoilStyle, PenSettings,
    PenSettingsPatch,
};

impl Studio {
    /// The selection's pen settings when the pen draws every selected object.
    pub(super) fn active_pen(&self) -> Option<PenSettings> {
        if self.selection_tool() != Some(SheetTool::Pen) {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let mut first = None;
        for id in ids {
            let binding = self
                .document
                .vector_assignment(id)
                .ok()
                .filter(|b| b.active_operation.is_output())?;
            first = first.or(Some(binding.pen.settings));
        }
        first
    }

    fn patch_pen(&mut self, patch: PenSettingsPatch) {
        let command = cmd::Command::PatchTargetsPenSettings(cmd::PatchTargetsPenSettingsArgs {
            targets: self.selection.observed.targets.clone(),
            patch,
            expected_selection_epoch: self.selection.observed.epoch,
        });
        self.patch_tool_settings(command);
    }

    pub(super) fn pen_controls(&self, pen: PenSettings, cx: &mut Context<Self>) -> Div {
        // The last step stops at the end of the range.
        let pressure = |delta: i32| {
            let next = (i32::from(pen.pressure_g) + delta).clamp(
                i32::from(*FOIL_PRESSURE_RANGE_G.start()),
                i32::from(*FOIL_PRESSURE_RANGE_G.end()),
            ) as u16;
            (next != pen.pressure_g).then(|| PenSettingsPatch {
                pressure_g: Some(next),
                ..Default::default()
            })
        };
        let speed = |delta: f64| {
            let next = (pen.speed_mm_s + delta)
                .clamp(*FOIL_SPEED_RANGE_MM_S.start(), *FOIL_SPEED_RANGE_MM_S.end());
            (next != pen.speed_mm_s).then(|| PenSettingsPatch {
                speed_mm_s: Some(next),
                ..Default::default()
            })
        };
        let passes = |delta: i8| {
            pen.passes
                .checked_add_signed(delta)
                .filter(|p| (1..=10).contains(p))
                .map(|p| PenSettingsPatch {
                    passes: Some(p),
                    ..Default::default()
                })
        };
        let spacing = |delta: f64| {
            let next = ((pen.line_spacing_mm + delta) * 100.).round() / 100.;
            FOIL_SPACING_RANGE_MM
                .contains(&next)
                .then(|| PenSettingsPatch {
                    line_spacing_mm: Some(next),
                    ..Default::default()
                })
        };
        div()
            .debug_selector(|| "pen-settings".into())
            .px(px(18.))
            .mt(px(10.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.tool_choices(
                "pen-style",
                pen.style,
                &[
                    (FoilStyle::Line, "Line", true),
                    (FoilStyle::Fill, "Fill", self.selection_can_fill()),
                ],
                |style| PenSettingsPatch {
                    style: Some(style),
                    ..Default::default()
                },
                Self::patch_pen,
                cx,
            ))
            .child(self.tool_stepper(
                "pen-pressure",
                "Pressure (g)",
                pen.pressure_g.to_string(),
                pressure(-5),
                pressure(5),
                Self::patch_pen,
                cx,
            ))
            .child(self.tool_stepper(
                "pen-speed",
                "Speed (mm/s)",
                format!("{}", pen.speed_mm_s),
                speed(-5.),
                speed(5.),
                Self::patch_pen,
                cx,
            ))
            .child(self.tool_stepper(
                "pen-passes",
                "Passes",
                pen.passes.to_string(),
                passes(-1),
                passes(1),
                Self::patch_pen,
                cx,
            ))
            .when(pen.style == FoilStyle::Fill, |panel| {
                panel.child(self.tool_stepper(
                    "pen-spacing",
                    "Line spacing (mm)",
                    format!("{:.2}", pen.line_spacing_mm),
                    spacing(-0.05),
                    spacing(0.05),
                    Self::patch_pen,
                    cx,
                ))
            })
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Fit the pen without its cap. Use one sheet per colour.")),
            )
    }
}
