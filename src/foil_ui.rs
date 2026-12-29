//! Hot foil pen settings in Properties, as in xTool Studio's Hot foil pen
//! mode: Line or Fill transfer, the tip, pen pressure, speed, passes and the
//! Fill line spacing. Each click sends one sparse Foil settings patch; the
//! engine owns and checks the values.
use super::*;
use lasercraft::material_context::{
    FOIL_PRESSURE_RANGE_G, FOIL_SPACING_RANGE_MM, FOIL_SPEED_RANGE_MM_S, FoilSettings,
    FoilSettingsPatch, FoilStyle, FoilTip,
};

impl Studio {
    /// The selection's Foil settings when the pen transfers every selected object.
    pub(super) fn active_foil(&self) -> Option<FoilSettings> {
        if self.selection_tool() != Some(SheetTool::HotFoilPen) {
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
            first = first.or(Some(binding.foil.settings));
        }
        first
    }

    fn patch_foil(&mut self, patch: FoilSettingsPatch) {
        let command = cmd::Command::PatchTargetsFoilSettings(cmd::PatchTargetsFoilSettingsArgs {
            targets: self.selection.observed.targets.clone(),
            patch,
            expected_selection_epoch: self.selection.observed.epoch,
        });
        self.patch_tool_settings(command);
    }

    /// Send one settings edit of a layer's tool.
    pub(super) fn patch_tool_settings(&mut self, command: cmd::Command) {
        if self.editor_settings_pending() || self.queued_history.is_some() {
            self.message =
                Notice::info("Apply or reset pending settings before changing tool settings");
            return;
        }
        let Some(reply) = self.handle.try_document_request(CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        }) else {
            self.message =
                Notice::warning("Lasercraft is busy; try again after the file operation");
            return;
        };
        self.refresh();
        if !reply.ok {
            self.message = Notice::error(
                reply
                    .error
                    .unwrap_or_else(|| "Tool settings rejected".into()),
            );
        }
    }

    /// A row of choices; the selected one is highlighted.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tool_choices<T: Copy + PartialEq + 'static, P: 'static>(
        &self,
        id: &'static str,
        current: T,
        choices: &[(T, &'static str, bool)],
        patch: fn(T) -> P,
        send: fn(&mut Self, P),
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = div().flex().gap(px(4.));
        for (index, &(value, label, enabled)) in choices.iter().enumerate() {
            let selected = value == current;
            let id = format!("{id}-{index}");
            row = row.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .flex_1()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if selected {
                        palette().success
                    } else {
                        palette().border
                    }))
                    .bg(rgb(if selected {
                        palette().success_soft
                    } else {
                        palette().panel
                    }))
                    .text_color(rgb(if enabled {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .when(enabled && !selected, |el| el.cursor_pointer())
                    .child(tr(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled && !selected {
                            send(this, patch(value));
                        }
                        cx.notify();
                    })),
            );
        }
        row
    }

    /// A value with − and + buttons that step it within its range.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tool_stepper<P: Copy + 'static>(
        &self,
        id: &'static str,
        label: &'static str,
        value: String,
        down: Option<P>,
        up: Option<P>,
        send: fn(&mut Self, P),
        cx: &mut Context<Self>,
    ) -> Div {
        let button = |suffix: &'static str, text: &'static str, patch: Option<P>| {
            let id = format!("{id}-{suffix}");
            let enabled = patch.is_some();
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(palette().border))
                .when(!enabled, |el| el.opacity(0.4))
                .when(enabled, |el| el.cursor_pointer())
                .child(tr(text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(patch) = patch {
                        send(this, patch);
                    }
                    cx.notify();
                }))
        };
        div()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().child(tr(label)))
            .child(button("down", "−", down))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-value")))
                    .debug_selector(move || format!("{id}-value"))
                    .w(px(56.))
                    .flex()
                    .justify_center()
                    .child(value),
            )
            .child(button("up", "+", up))
    }

    /// Whether every selected object is closed, so it can be filled.
    pub(super) fn selection_can_fill(&self) -> bool {
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .is_ok_and(|ids| {
            let ids: HashSet<u64> = ids.into_iter().collect();
            self.document
                .shapes
                .iter()
                .filter(|s| ids.contains(&s.id()))
                .all(|s| {
                    lasercraft::engraving_geometry::shape_geometry(s).is_ok_and(|g| g.fill_eligible)
                })
        })
    }

    /// The Foil settings for an all-Foil selection.
    pub(super) fn foil_controls(&self, foil: FoilSettings, cx: &mut Context<Self>) -> Div {
        let fill_allowed = self.selection_can_fill();
        let pressure = |delta: i32| {
            let next = i32::from(foil.pressure_g) + delta;
            u16::try_from(next)
                .ok()
                .filter(|g| FOIL_PRESSURE_RANGE_G.contains(g))
                .map(|g| FoilSettingsPatch {
                    pressure_g: Some(g),
                    ..Default::default()
                })
        };
        let speed = |delta: f64| {
            let next = foil.speed_mm_s + delta;
            FOIL_SPEED_RANGE_MM_S
                .contains(&next)
                .then_some(FoilSettingsPatch {
                    speed_mm_s: Some(next),
                    ..Default::default()
                })
        };
        let passes = |delta: i8| {
            foil.passes
                .checked_add_signed(delta)
                .filter(|p| (1..=10).contains(p))
                .map(|p| FoilSettingsPatch {
                    passes: Some(p),
                    ..Default::default()
                })
        };
        let spacing = |delta: f64| {
            let next = ((foil.line_spacing_mm + delta) * 100.).round() / 100.;
            FOIL_SPACING_RANGE_MM
                .contains(&next)
                .then_some(FoilSettingsPatch {
                    line_spacing_mm: Some(next),
                    ..Default::default()
                })
        };
        div()
            .debug_selector(|| "foil-settings".into())
            .px(px(18.))
            .mt(px(10.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.tool_choices(
                "foil-style",
                foil.style,
                &[
                    (FoilStyle::Line, "Line", true),
                    (FoilStyle::Fill, "Fill", fill_allowed),
                ],
                |style| FoilSettingsPatch {
                    style: Some(style),
                    ..Default::default()
                },
                Self::patch_foil,
                cx,
            ))
            .child(div().text_color(rgb(palette().text_muted)).child(tr("Pen tip")))
            .child(self.tool_choices(
                "foil-tip",
                foil.tip,
                &[
                    (FoilTip::Thin, "Thin", true),
                    (FoilTip::Regular, "Regular", true),
                    (FoilTip::Bold, "Bold", true),
                ],
                |tip| FoilSettingsPatch {
                    tip: Some(tip),
                    ..Default::default()
                },
                Self::patch_foil,
                cx,
            ))
            .child(self.tool_stepper(
                "foil-pressure",
                "Pressure (g)",
                foil.pressure_g.to_string(),
                pressure(-5),
                pressure(5),
                Self::patch_foil,
                cx,
            ))
            .child(self.tool_stepper(
                "foil-speed",
                "Speed (mm/s)",
                format!("{}", foil.speed_mm_s),
                speed(-1.),
                speed(1.),
                Self::patch_foil,
                cx,
            ))
            .child(self.tool_stepper(
                "foil-passes",
                "Passes",
                foil.passes.to_string(),
                passes(-1),
                passes(1),
                Self::patch_foil,
                cx,
            ))
            .when(foil.style == FoilStyle::Fill, |panel| {
                panel.child(self.tool_stepper(
                    "foil-spacing",
                    "Line spacing (mm)",
                    format!("{:.2}", foil.line_spacing_mm),
                    spacing(-0.05),
                    spacing(0.05),
                Self::patch_foil,
                    cx,
                ))
            })
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(
                        tr("Fit the hot foil pen and lay the foil shiny side up. Press the pen's heat button and wait about a minute before you start."),
                    ),
            )
    }
}
