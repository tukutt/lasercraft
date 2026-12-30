//! Cut options in the inspector: kerf offset, overcut, leads, tabs, perforation
//! and shared edges of a Cut; a Score has no overcut, leads or tabs. Each click sends
//! one processing settings patch; the engine owns and checks the values.
use super::*;
use crate::hand_tabs_ui::Placing;
use lasercraft::model::{CutOptions, ProcessSettingsPatch, TabPlacement};

/// The mode and outline options every selected leaf shares, when all of
/// them Score or all of them Cut.
fn common(
    document: &Document,
    targets: &[SelectionTarget],
) -> Option<(ProcessingMode, CutOptions)> {
    let ids = lasercraft::controller::resolve_target_leaf_ids(document, targets).ok()?;
    let mut options = ids.into_iter().map(|id| {
        let p = document.processing_settings(id).ok()?;
        Some((p.active_mode, p.settings(p.active_mode).cut_options))
    });
    let first = options.next()??;
    options.all(|o| o == Some(first)).then_some(first)
}

#[derive(Clone, Copy)]
enum Toggle {
    Kerf,
    Overcut,
    Tabs,
    Perforation,
    SharedEdges,
    Leads,
    TabCorners,
    TabHoles,
}
impl Toggle {
    fn id(self) -> &'static str {
        match self {
            Self::Kerf => "cut-option-kerf",
            Self::Overcut => "cut-option-overcut",
            Self::Tabs => "cut-option-tabs",
            Self::Perforation => "cut-option-perforation",
            Self::SharedEdges => "cut-option-shared-edges",
            Self::Leads => "cut-option-leads",
            Self::TabCorners => "cut-option-tabs-corners",
            Self::TabHoles => "cut-option-tabs-holes",
        }
    }
    fn get(self, o: &CutOptions) -> bool {
        match self {
            Self::Kerf => o.kerf_enabled,
            Self::Overcut => o.overcut_enabled,
            Self::Tabs => o.tabs_enabled,
            Self::Perforation => o.perforation_enabled,
            Self::SharedEdges => o.shared_edges_enabled,
            Self::Leads => o.leads_enabled,
            Self::TabCorners => o.tabs_avoid_corners,
            Self::TabHoles => o.tabs_skip_holes,
        }
    }
    fn patch(self, on: bool) -> ProcessSettingsPatch {
        let mut patch = ProcessSettingsPatch::default();
        match self {
            Self::Kerf => patch.kerf_enabled = Some(on),
            Self::Overcut => patch.overcut_enabled = Some(on),
            Self::Tabs => patch.tabs_enabled = Some(on),
            Self::Perforation => patch.perforation_enabled = Some(on),
            Self::SharedEdges => patch.shared_edges_enabled = Some(on),
            Self::Leads => patch.leads_enabled = Some(on),
            Self::TabCorners => patch.tabs_avoid_corners = Some(on),
            Self::TabHoles => patch.tabs_skip_holes = Some(on),
        }
        patch
    }
}

#[derive(Clone, Copy)]
enum Value {
    Kerf,
    Overcut,
    TabCount,
    TabSpacing,
    TabSize,
    TabPower,
    PerforationCut,
    PerforationSkip,
    SharedTolerance,
    LeadIn,
    LeadInAngle,
    LeadOut,
    LeadOutAngle,
}
impl Value {
    fn id(self) -> &'static str {
        match self {
            Self::Kerf => "cut-option-kerf-mm",
            Self::Overcut => "cut-option-overcut-mm",
            Self::TabCount => "cut-option-tab-count",
            Self::TabSpacing => "cut-option-tab-spacing",
            Self::TabSize => "cut-option-tab-size",
            Self::TabPower => "cut-option-tab-power",
            Self::PerforationCut => "cut-option-perforation-cut",
            Self::PerforationSkip => "cut-option-perforation-skip",
            Self::SharedTolerance => "cut-option-shared-tolerance",
            Self::LeadIn => "cut-option-lead-in",
            Self::LeadInAngle => "cut-option-lead-in-angle",
            Self::LeadOut => "cut-option-lead-out",
            Self::LeadOutAngle => "cut-option-lead-out-angle",
        }
    }
    /// Label, step and range, matching the engine's limits.
    fn spec(self) -> (&'static str, f64, f64, f64) {
        match self {
            Self::Kerf => ("Compensated width (mm)", 0.05, -1.0, 1.0),
            Self::Overcut => ("Overcut size (mm)", 0.1, 0.3, 2.0),
            Self::TabCount => ("Number of tabs", 1.0, 1.0, 50.0),
            Self::TabSpacing => ("Tab spacing (mm)", 10.0, 1.0, 1000.0),
            Self::TabSize => ("Tab size (mm)", 0.1, 0.1, 10.0),
            Self::TabPower => ("Tab cut power (%)", 1.0, 0.0, 100.0),
            Self::PerforationCut => ("Cut length (mm)", 0.5, 0.1, 100.0),
            Self::PerforationSkip => ("Skip length (mm)", 0.5, 0.1, 100.0),
            Self::SharedTolerance => ("Tolerance (mm)", 0.05, 0.01, 1.0),
            Self::LeadIn => ("Lead-in length (mm)", 0.5, 0.0, 20.0),
            Self::LeadInAngle => ("Lead-in angle (°)", 5.0, 10.0, 90.0),
            Self::LeadOut => ("Lead-out length (mm)", 0.5, 0.0, 20.0),
            Self::LeadOutAngle => ("Lead-out angle (°)", 5.0, 10.0, 90.0),
        }
    }
    fn get(self, o: &CutOptions) -> f64 {
        match self {
            Self::Kerf => o.kerf_distance_mm,
            Self::Overcut => o.overcut_mm,
            Self::TabCount => f64::from(o.tab_count),
            Self::TabSpacing => o.tab_spacing_mm,
            Self::TabSize => o.tab_size_mm,
            Self::TabPower => o.tab_power_percent,
            Self::PerforationCut => o.perforation_cut_mm,
            Self::PerforationSkip => o.perforation_skip_mm,
            Self::SharedTolerance => o.shared_edge_tolerance_mm,
            Self::LeadIn => o.lead_in_mm,
            Self::LeadInAngle => o.lead_in_angle_degrees,
            Self::LeadOut => o.lead_out_mm,
            Self::LeadOutAngle => o.lead_out_angle_degrees,
        }
    }
    fn patch(self, value: f64) -> ProcessSettingsPatch {
        let mut patch = ProcessSettingsPatch::default();
        match self {
            Self::Kerf => patch.kerf_distance_mm = Some(value),
            Self::Overcut => patch.overcut_mm = Some(value),
            Self::TabCount => patch.tab_count = Some(value as u8),
            Self::TabSpacing => patch.tab_spacing_mm = Some(value),
            Self::TabSize => patch.tab_size_mm = Some(value),
            Self::TabPower => patch.tab_power_percent = Some(value),
            Self::PerforationCut => patch.perforation_cut_mm = Some(value),
            Self::PerforationSkip => patch.perforation_skip_mm = Some(value),
            Self::SharedTolerance => patch.shared_edge_tolerance_mm = Some(value),
            Self::LeadIn => patch.lead_in_mm = Some(value),
            Self::LeadInAngle => patch.lead_in_angle_degrees = Some(value),
            Self::LeadOut => patch.lead_out_mm = Some(value),
            Self::LeadOutAngle => patch.lead_out_angle_degrees = Some(value),
        }
        patch
    }
}

impl Studio {
    fn patch_cut_options(&mut self, patch: ProcessSettingsPatch) {
        if self.editor_settings_pending() || self.queued_history.is_some() {
            self.message =
                Notice::info("Apply or reset pending settings before changing Cut options");
            return;
        }
        let Some((mode, _)) = common(&self.document, &self.selection.observed.targets) else {
            return;
        };
        let request = CommandRequest {
            command: cmd::Command::PatchTargetsProcessSettings(cmd::PatchSettingsTargetsArgs {
                targets: self.selection.observed.targets.clone(),
                mode,
                patch: Box::new(patch),
                expected_selection_epoch: Some(self.selection.observed.epoch),
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            studio.refresh();
            studio.message = if reply.ok {
                Notice::done("Cut options applied to selection")
            } else {
                Notice::error(reply.error.unwrap_or_else(|| "Cut options rejected".into()))
            };
        });
    }

    /// A labelled switch; `toggle` receives the new state.
    pub(super) fn option_toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        toggle: impl Fn(&mut Self, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .mt(px(12.))
            .px(px(18.))
            .flex()
            .justify_between()
            .items_center()
            .text_size(px(11.))
            .cursor_pointer()
            .child(div().text_color(rgb(palette().text)).child(tr(label)))
            .child(
                div()
                    .w(px(28.))
                    .h(px(16.))
                    .rounded_full()
                    .p(px(2.))
                    .flex()
                    .when(on, |el| el.justify_end())
                    .bg(rgb(if on {
                        palette().success
                    } else {
                        palette().track
                    }))
                    .child(div().size(px(12.)).rounded_full().bg(rgb(palette().panel))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this, !on);
                cx.notify();
            }))
    }

    /// A labelled value with minus and plus steppers. `spec` is the label,
    /// step and range, matching the engine's limits; `set` receives a new value.
    pub(super) fn option_value_row(
        &self,
        id: &'static str,
        (label, step, min, max): (&'static str, f64, f64, f64),
        current: f64,
        set: impl Fn(&mut Self, f64) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = if step < 1.0 {
            format!("{current:.2}")
        } else {
            format!("{current}")
        };
        let button = |direction: f64| {
            let name = format!("{id}-{}", if direction < 0.0 { "minus" } else { "plus" });
            let selector = name.clone();
            let set = set.clone();
            div()
                .id(SharedString::from(name))
                .debug_selector(move || selector.clone())
                .w(px(26.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(palette().window)))
                .child(icon(
                    if direction < 0.0 {
                        Icon::Minus
                    } else {
                        Icon::Plus
                    },
                    palette().text_muted,
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next =
                        (((current + step * direction) * 1000.0).round() / 1000.0).clamp(min, max);
                    if next != current {
                        set(this, next);
                    }
                    cx.notify();
                }))
        };
        let (minus, plus) = (button(-1.0), button(1.0));
        div()
            .mt(px(6.))
            .pl(px(30.))
            .pr(px(18.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .child(
                div()
                    .flex_1()
                    .text_color(rgb(palette().text_muted))
                    .child(tr(label)),
            )
            .child(minus)
            .child(
                div()
                    .debug_selector(move || id.into())
                    .w(px(44.))
                    .text_center()
                    .child(tr(text)),
            )
            .child(plus)
    }

    /// One of two or more side-by-side choices.
    pub(super) fn option_choice(
        &self,
        id: &'static str,
        label: &'static str,
        selected: bool,
        choose: impl Fn(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_1()
            .flex()
            .justify_center()
            .rounded(px(5.))
            .py(px(3.))
            .bg(rgb(if selected {
                palette().panel
            } else {
                palette().raised
            }))
            .border_1()
            .border_color(rgb(if selected {
                palette().border
            } else {
                palette().raised
            }))
            .text_color(rgb(if selected {
                palette().text
            } else {
                palette().text_muted
            }))
            .cursor_pointer()
            .child(tr(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !selected {
                    choose(this);
                }
                cx.notify();
            }))
    }

    fn cut_toggle_row(
        &self,
        label: &'static str,
        toggle: Toggle,
        options: &CutOptions,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.option_toggle_row(
            toggle.id(),
            label,
            toggle.get(options),
            move |this, on| this.patch_cut_options(toggle.patch(on)),
            cx,
        )
    }

    fn cut_value_row(&self, value: Value, options: &CutOptions, cx: &mut Context<Self>) -> Div {
        self.option_value_row(
            value.id(),
            value.spec(),
            value.get(options),
            move |this, next| this.patch_cut_options(value.patch(next)),
            cx,
        )
    }

    /// The options of a selection that cuts, and those of them that apply to
    /// one that scores.
    pub(super) fn cut_options_section(&self, cx: &mut Context<Self>) -> Div {
        let Some((mode, options)) = common(&self.document, &self.selection.observed.targets) else {
            return div();
        };
        let placement = |label: &'static str, choice: TabPlacement, cx: &mut Context<Self>| {
            let id = match choice {
                TabPlacement::Count => "cut-option-tabs-by-count",
                TabPlacement::Spacing => "cut-option-tabs-by-spacing",
                TabPlacement::Placed => "cut-option-tabs-by-hand",
            };
            self.option_choice(
                id,
                label,
                options.tab_placement == choice,
                move |this| {
                    this.patch_cut_options(ProcessSettingsPatch {
                        tab_placement: Some(choice),
                        ..ProcessSettingsPatch::default()
                    })
                },
                cx,
            )
        };
        let note = |id: &'static str, text: &'static str| {
            div()
                .debug_selector(move || id.into())
                .mt(px(4.))
                .pl(px(30.))
                .pr(px(18.))
                .text_size(px(11.))
                .text_color(rgb(palette().text_muted))
                .child(tr(text))
        };
        let kerf = div()
            .mt(px(6.))
            .child(self.cut_toggle_row("Kerf offset", Toggle::Kerf, &options, cx))
            .when(options.kerf_enabled, |el| {
                el.child(self.cut_value_row(Value::Kerf, &options, cx))
            });
        let shared_edges = div()
            .child(self.cut_toggle_row("Shared edges once", Toggle::SharedEdges, &options, cx))
            .when(options.shared_edges_enabled, |el| {
                el.child(self.cut_value_row(Value::SharedTolerance, &options, cx))
                    .when(
                        options.kerf_enabled && options.kerf_distance_mm != 0.0,
                        |el| {
                            el.child(note(
                                "cut-option-shared-kerf-note",
                                "Not used while Kerf offset is on: it moves the two edges apart.",
                            ))
                        },
                    )
            });
        let perforation = div()
            .child(self.cut_toggle_row("Perforation", Toggle::Perforation, &options, cx))
            .when(options.perforation_enabled, |el| {
                el.child(self.cut_value_row(Value::PerforationCut, &options, cx))
                    .child(self.cut_value_row(Value::PerforationSkip, &options, cx))
            });
        if mode == ProcessingMode::Score {
            return kerf.child(perforation).child(shared_edges);
        }
        kerf.child(self.cut_toggle_row("Overcut", Toggle::Overcut, &options, cx))
            .when(options.overcut_enabled, |el| {
                el.child(self.cut_value_row(Value::Overcut, &options, cx))
            })
            .child(self.placed_tabs_rows(Placing::Start, cx))
            .child(self.cut_toggle_row("Lead-in and lead-out", Toggle::Leads, &options, cx))
            .when(options.leads_enabled, |el| {
                [
                    Value::LeadIn,
                    Value::LeadInAngle,
                    Value::LeadOut,
                    Value::LeadOutAngle,
                ]
                .into_iter()
                .fold(el, |el, value| {
                    el.child(self.cut_value_row(value, &options, cx))
                })
                .when(options.perforation_enabled, |el| {
                    el.child(note(
                        "cut-option-leads-perforation-note",
                        "Not used while Perforation is on.",
                    ))
                })
            })
            .child(self.cut_toggle_row("Tabs", Toggle::Tabs, &options, cx))
            .when(options.tabs_enabled, |el| {
                el.child(
                    div()
                        .mt(px(6.))
                        .pl(px(30.))
                        .pr(px(18.))
                        .flex()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .child(placement("By number", TabPlacement::Count, cx))
                        .child(placement("By spacing", TabPlacement::Spacing, cx))
                        .child(placement("By hand only", TabPlacement::Placed, cx)),
                )
                .children(
                    match options.tab_placement {
                        TabPlacement::Count => Some(Value::TabCount),
                        TabPlacement::Spacing => Some(Value::TabSpacing),
                        TabPlacement::Placed => None,
                    }
                    .map(|value| self.cut_value_row(value, &options, cx)),
                )
                .child(self.cut_value_row(Value::TabSize, &options, cx))
                .child(self.cut_value_row(Value::TabPower, &options, cx))
                .child(self.cut_toggle_row(
                    "Keep tabs off corners",
                    Toggle::TabCorners,
                    &options,
                    cx,
                ))
                .child(self.cut_toggle_row(
                    "Leave holes without tabs",
                    Toggle::TabHoles,
                    &options,
                    cx,
                ))
                .child(self.placed_tabs_rows(Placing::Tabs, cx))
            })
            .child(perforation)
            .child(shared_edges)
    }

    /// Warns on the Process page that leads of the prepared job cut into other
    /// objects.
    pub(super) fn lead_crossing_note(&self) -> Option<Div> {
        let objects = self.upload.candidate.as_ref()?.lead_crossings.len();
        let text = match objects {
            0 => return None,
            1 => "A lead of 1 object cuts into another object".to_owned(),
            n => t!("Leads of {n} objects cut into another object", n = n),
        };
        Some(
            div()
                .debug_selector(|| "process-crossing-leads".into())
                .p(px(8.))
                .rounded(px(4.))
                .bg(rgb(palette().danger_soft))
                .child(t!(
                    "{text}. Open Preview to see where, then pick another start point.",
                    text = text
                )),
        )
    }
}
