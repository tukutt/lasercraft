//! Settings of a layer's blade in Properties: cut pressure, speed and passes,
//! and whether the material lies on the electrostatic mat.
use super::*;
use lasercraft::material_context::{BladeSettings, BladeSettingsPatch, blade_ranges};

impl Studio {
    /// The selection's blade settings when the blade cuts every selected object.
    pub(super) fn active_blade(&self) -> Option<BladeSettings> {
        let tool = self.selection_tool().filter(|tool| tool.is_blade())?;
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
            first = first.or(Some(binding.blade_of(tool).settings));
        }
        first
    }

    fn patch_blade(&mut self, patch: BladeSettingsPatch) {
        let command = cmd::Command::PatchTargetsBladeSettings(cmd::PatchTargetsBladeSettingsArgs {
            targets: self.selection.observed.targets.clone(),
            patch,
            expected_selection_epoch: self.selection.observed.epoch,
        });
        self.patch_tool_settings(command);
    }

    pub(super) fn blade_controls(&self, blade: BladeSettings, cx: &mut Context<Self>) -> Div {
        let tool = self.selection_tool().unwrap_or(SheetTool::FineBlade);
        let layer = self.selection_layer();
        let (pressures, speeds) = blade_ranges(tool);
        // The rotary blade presses up to 2800 g.
        let step = if tool == SheetTool::RotaryBlade {
            50
        } else {
            5
        };
        // The last step stops at the end of the range.
        let pressure = |delta: i32| {
            let next = (i32::from(blade.pressure_g) + delta)
                .clamp(i32::from(*pressures.start()), i32::from(*pressures.end()))
                as u16;
            (next != blade.pressure_g).then(|| BladeSettingsPatch {
                pressure_g: Some(next),
                ..Default::default()
            })
        };
        let speed = |delta: f64| {
            let next = (blade.speed_mm_s + delta).clamp(*speeds.start(), *speeds.end());
            (next != blade.speed_mm_s).then(|| BladeSettingsPatch {
                speed_mm_s: Some(next),
                ..Default::default()
            })
        };
        let passes = |delta: i8| {
            blade
                .passes
                .checked_add_signed(delta)
                .filter(|p| (1..=10).contains(p))
                .map(|p| BladeSettingsPatch {
                    passes: Some(p),
                    ..Default::default()
                })
        };
        div()
            .debug_selector(|| "blade-settings".into())
            .px(px(18.))
            .mt(px(10.))
            .text_size(px(11.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.tool_stepper(
                "blade-pressure",
                "Pressure (g)",
                blade.pressure_g.to_string(),
                pressure(-step),
                pressure(step),
                Self::patch_blade,
                cx,
            ))
            .child(self.tool_stepper(
                "blade-speed",
                "Speed (mm/s)",
                format!("{}", blade.speed_mm_s),
                speed(-5.),
                speed(5.),
                Self::patch_blade,
                cx,
            ))
            .child(self.tool_stepper(
                "blade-passes",
                "Passes",
                blade.passes.to_string(),
                passes(-1),
                passes(1),
                Self::patch_blade,
                cx,
            ))
            .children(self.material_blade_rows(blade, cx))
            .children(self.mat_section(cx))
            // Layers selected together may differ in their mat.
            .children(layer.map(|layer| {
                div()
                    .debug_selector(|| "blade-hint".into())
                    .text_color(rgb(palette().text_muted))
                    .child(tr(match (tool, self.document.layer_on_mat(layer)) {
                        (SheetTool::CuttingBlade, true) => {
                            "Fit the cutting blade in the multi-function module and lay the material flat on the electrostatic mat."
                        }
                        (SheetTool::CuttingBlade, false) => {
                            "Fit the cutting blade in the multi-function module and stick the material to a cutting mat."
                        }
                        (SheetTool::RotaryBlade, _) => {
                            "Fit the rotary blade in the multi-function module and stick the material to a cutting mat."
                        }
                        (_, true) => {
                            "Fit the fine-point blade and lay the material flat on the electrostatic mat."
                        }
                        (_, false) => {
                            "Fit the fine-point blade and stick the material to a cutting mat."
                        }
                    }))
            }))
    }

    /// What the library gives for this blade on the sheet's material.
    fn material_blade_rows(&self, blade: BladeSettings, cx: &mut Context<Self>) -> Option<Div> {
        let tool = self.selection_tool()?;
        let offered: Vec<_> = (self.handle.editor().blade_settings.iter())
            .filter(|(blade, _)| *blade == tool)
            .map(|(_, settings)| *settings)
            .collect();
        if offered.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(tr("From the material"))
                .children(offered.into_iter().enumerate().map(|(i, settings)| {
                    let label = t!(
                        "{a} g · {b} mm/s · passes: {c}",
                        a = settings.pressure_g,
                        b = settings.speed_mm_s,
                        c = settings.passes
                    );
                    let id = format!("blade-material-{i}");
                    text_options_ui::text_button(
                        SharedString::from(id.clone()),
                        label,
                        settings == blade,
                    )
                    .debug_selector(move || id.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.patch_blade(BladeSettingsPatch {
                            pressure_g: Some(settings.pressure_g),
                            speed_mm_s: Some(settings.speed_mm_s),
                            passes: Some(settings.passes),
                        });
                        cx.notify();
                    }))
                })),
        )
    }

    /// Whether the material lies on the electrostatic mat for `layer`, beside
    /// what the machine reports. It says when they disagree and changes nothing.
    pub(super) fn mat_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let layer = (self.selection_layer())
            .filter(|layer| self.document.layer_tool(*layer).works_on_mat())?;
        let plugged_in = self.mat_plugged_in();
        let on = self.document.layer_on_mat(layer);
        let detected = match plugged_in {
            Some(true) => "Detected in the machine",
            Some(false) => "Not detected in the machine",
            None => "Not known whether it is in the machine",
        };
        let switch = div()
            .id("electrostatic-mat")
            .debug_selector(|| "electrostatic-mat".into())
            .px(px(10.))
            .h(px(24.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if on {
                palette().success
            } else {
                palette().border
            }))
            .when(on, |el| el.bg(rgb(palette().success_soft)))
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible(|el| el.border_color(rgb(palette().accent)))
            .child(tr(if on { "On" } else { "Off" }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.set_electrostatic_mat(layer, !on);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_electrostatic_mat(layer, !on);
                cx.notify();
            }));
        let row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(tr("Electrostatic mat"))
                    .child(
                        div()
                            .debug_selector(|| "mat-detected".into())
                            .text_color(rgb(palette().text_muted))
                            .child(tr(detected)),
                    ),
            )
            .child(switch);
        let disagreement = (plugged_in.is_some_and(|plugged_in| plugged_in != on)).then(|| {
            mat_warning(if on {
                "This layer is set to work on the electrostatic mat, but the mat is not in the machine."
            } else {
                "The electrostatic mat is in the machine, but this layer is set to work without it."
            })
        });
        Some(
            div()
                .text_size(px(11.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(row)
                .children(disagreement),
        )
    }

    /// A layer whose tool can't work on the mat only hears of one that is in.
    pub(super) fn mat_to_take_out(&self) -> Option<Div> {
        let tool = self.document.layer_tool(self.selection_layer()?);
        (!tool.works_on_mat() && self.mat_plugged_in() == Some(true)).then(|| {
            mat_warning(
                "The electrostatic mat is in the machine. Take it out before this layer is made.",
            )
            .px(px(16.))
            .py(px(6.))
            .text_size(px(11.))
        })
    }
}

fn mat_warning(text: &'static str) -> Div {
    div()
        .debug_selector(|| "mat-disagreement".into())
        .text_color(rgb(palette().warning_text))
        .child(tr(text))
}
