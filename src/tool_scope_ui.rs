//! What the tool's settings on screen belong to. The Layer tab always shows and
//! changes the layer; the Object tab changes the selected objects, once
//! Customise the tool gives them settings of their own.
use super::*;
use crate::processing_settings_ui::ProcessingSelection;
use lasercraft::layers::LayerEdit;
use lasercraft::material_context::{
    BladeSettingsPatch, FillSettingsPatch, FoilSettingsPatch, PenSettingsPatch, VectorAssignment,
};
use lasercraft::model::ProcessSettingsPatch;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ToolScope {
    #[default]
    Objects,
    Layer(u8),
}

/// One change to the settings on screen.
pub(super) enum ToolEdit {
    Operation(VectorOperation),
    Process(ProcessingMode, ProcessSettingsPatch),
    Fill(FillSettingsPatch),
    Pen(PenSettingsPatch),
    Foil(FoilSettingsPatch),
    Blade(BladeSettingsPatch),
}

/// How many of the selected objects have settings of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Customised {
    pub own: usize,
    pub of: usize,
}

impl Studio {
    /// Follows the tab and the selection. A value being typed goes where it
    /// was typed for, before the other settings show.
    pub(super) fn refresh_tool_scope(&mut self) {
        let visible = |panel| self.panels.is_visible(panel);
        self.tool_panel = match (visible(Panel::Object), visible(Panel::Layer)) {
            (true, true) => self.tool_panel,
            (false, true) => Panel::Layer,
            _ => Panel::Object,
        };
        let scope = match (self.tool_panel, self.selection_layer()) {
            (Panel::Layer, Some(layer)) => ToolScope::Layer(layer),
            _ => ToolScope::Objects,
        };
        if scope == self.tool_scope {
            return;
        }
        self.settle_processing_draft_for_selection();
        if self.processing_slider_gesture.is_some() {
            self.cancel_processing_slider();
        }
        self.tool_scope = scope;
        if !self.processing_settings_pending() {
            self.processing_draft = None;
            self.fill_draft = None;
        }
    }

    /// With Object and Layer both in view, the one without the tool settings:
    /// they have one set of fields, so a click moves them here.
    pub(super) fn tool_settings_elsewhere(
        &self,
        here: Panel,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let both = [Panel::Object, Panel::Layer]
            .iter()
            .all(|panel| self.panels.is_visible(*panel));
        (both && self.tool_panel != here).then(|| {
            div().px(px(16.)).py(px(8.)).child(
                div()
                    .id("tool-settings-here")
                    .debug_selector(|| "tool-settings-here".into())
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|el| el.bg(rgb(palette().accent_soft)))
                    .text_size(px(11.))
                    .text_color(rgb(palette().accent))
                    .cursor_pointer()
                    .child(tr("Show the tool settings here"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tool_panel = here;
                        cx.notify();
                    })),
            )
        })
    }

    /// The settings on screen: the layer's, or one of each selected object.
    /// None when an object has no such settings.
    pub(super) fn scoped_settings(&self) -> Option<Vec<&VectorAssignment>> {
        match self.tool_scope {
            ToolScope::Layer(layer) => Some(vec![self.document.layer_settings(layer)?]),
            ToolScope::Objects => (self.selected_leaves().iter())
                .map(|id| self.document.vector_assignment(*id).ok())
                .collect(),
        }
        .filter(|settings: &Vec<_>| !settings.is_empty())
    }

    /// The objects a change reaches: the layer's without settings of their
    /// own, or the selected ones.
    fn scoped_ids(&self) -> Vec<u64> {
        match self.tool_scope {
            ToolScope::Layer(layer) => (self.document.processing_settings.iter())
                .filter(|a| a.layer == layer && a.follow_layer)
                .map(|a| a.shape_id)
                .collect(),
            ToolScope::Objects => self.selected_leaves(),
        }
    }

    fn selected_leaves(&self) -> Vec<u64> {
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default()
    }

    pub(super) fn scoped_tool(&self) -> Option<SheetTool> {
        match self.tool_scope {
            ToolScope::Layer(layer) => Some(self.document.layer_tool(layer)),
            ToolScope::Objects => self.selection_tool(),
        }
    }

    pub(super) fn scoped_processing(&self) -> Option<ProcessingSelection> {
        match self.tool_scope {
            ToolScope::Layer(layer) => ProcessingSelection::of([(self.document)
                .layer_settings(layer)
                .and_then(|settings| settings.resolved().ok())]),
            ToolScope::Objects => {
                ProcessingSelection::read(&self.document, &self.selection.observed.targets)
            }
        }
    }

    /// Whether every object a change reaches is closed, so it can be filled.
    pub(super) fn scope_can_fill(&self) -> bool {
        (self.scoped_ids().iter()).all(|id| self.document.can_fill(*id))
    }

    /// The command that makes `edit` where the settings on screen belong.
    pub(super) fn tool_edit_command(&self, edit: ToolEdit) -> cmd::Command {
        let origin = &self.selection.observed;
        let (targets, expected_selection_epoch) = (origin.targets.clone(), origin.epoch);
        let ToolScope::Layer(layer) = self.tool_scope else {
            return match edit {
                ToolEdit::Operation(operation)
                    if targets == [SelectionTarget::Shape { id: self.selected }] =>
                {
                    cmd::Command::SetVectorOperation(cmd::SetVectorOperationArgs {
                        shape_id: self.selected,
                        operation,
                        expected_selection_epoch,
                    })
                }
                ToolEdit::Operation(operation) => {
                    cmd::Command::SetTargetsVectorOperation(cmd::SetTargetsVectorOperationArgs {
                        targets,
                        operation,
                        expected_selection_epoch,
                    })
                }
                ToolEdit::Process(mode, patch) => {
                    cmd::Command::PatchTargetsProcessSettings(cmd::PatchSettingsTargetsArgs {
                        targets,
                        mode,
                        patch: Box::new(patch),
                        expected_selection_epoch: Some(expected_selection_epoch),
                    })
                }
                ToolEdit::Fill(patch) => {
                    cmd::Command::PatchTargetsFillSettings(cmd::PatchTargetsFillSettingsArgs {
                        targets,
                        patch,
                        expected_selection_epoch,
                    })
                }
                ToolEdit::Pen(patch) => {
                    cmd::Command::PatchTargetsPenSettings(cmd::PatchTargetsPenSettingsArgs {
                        targets,
                        patch,
                        expected_selection_epoch,
                    })
                }
                ToolEdit::Foil(patch) => {
                    cmd::Command::PatchTargetsFoilSettings(cmd::PatchTargetsFoilSettingsArgs {
                        targets,
                        patch,
                        expected_selection_epoch,
                    })
                }
                ToolEdit::Blade(patch) => {
                    cmd::Command::PatchTargetsBladeSettings(cmd::PatchTargetsBladeSettingsArgs {
                        targets,
                        patch,
                        expected_selection_epoch,
                    })
                }
            };
        };
        let mut change = LayerEdit {
            layer,
            remember: true,
            ..Default::default()
        };
        match edit {
            ToolEdit::Operation(operation) => change.operation = Some(operation),
            ToolEdit::Process(ProcessingMode::Score, patch) => {
                change.score = Some(Box::new(patch));
            }
            ToolEdit::Process(ProcessingMode::Cut, patch) => change.cut = Some(Box::new(patch)),
            ToolEdit::Fill(patch) => change.fill = Some(patch),
            ToolEdit::Pen(patch) => change.pen = Some(patch),
            ToolEdit::Foil(patch) => change.foil = Some(patch),
            ToolEdit::Blade(patch) => match self.document.layer_tool(layer) {
                SheetTool::CuttingBlade => change.cutting_blade = Some(patch),
                SheetTool::RotaryBlade => change.rotary_blade = Some(patch),
                _ => change.blade = Some(patch),
            },
        }
        cmd::Command::SetLayer(change)
    }

    /// How many selected objects are customised; None without one that a layer
    /// sets.
    pub(super) fn selection_customised(&self) -> Option<Customised> {
        let mut count = Customised { own: 0, of: 0 };
        for id in self.selected_leaves() {
            if let Ok(settings) = self.document.vector_assignment(id) {
                count.of += 1;
                count.own += usize::from(self.document.is_customised(settings));
            }
        }
        (count.of > 0).then_some(count)
    }

    fn customise(&mut self, customise: bool) {
        let origin = self.selection.observed.clone();
        let done = if customise {
            "Settings of its own: change them below"
        } else {
            "Back to the layer's settings"
        };
        self.layer_command_with(
            "customise_targets",
            json!({
                "targets": origin.targets,
                "customise": customise,
                "expected_selection_epoch": origin.epoch,
            }),
            done,
        );
    }

    /// The Object tab's Customise the tool: off, the settings each layer gives;
    /// on, the settings of the selected objects alone.
    pub(super) fn customise_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let section = || {
            div()
                .px(px(16.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(px(11.))
        };
        let muted = |id: &'static str, text: String| {
            div()
                .debug_selector(move || id.into())
                .text_color(rgb(palette().text_muted))
                .child(text)
        };
        let Some(count) = self.selection_customised() else {
            let engraved = self.active_bitmap().is_some()
                && self.document.image_print_layer(self.selected).is_none();
            return engraved.then(|| {
                section().child(muted(
                    "customise-none",
                    tr("An engraved image is on no layer: its power and speed are in the Layer tab.")
                        .into(),
                ))
            });
        };
        let mut on_layers: Vec<u8> = Vec::new();
        for id in self.selected_leaves() {
            if let Ok(settings) = self.document.vector_assignment(id)
                && !on_layers.contains(&settings.layer)
            {
                on_layers.push(settings.layer);
            }
        }
        if (on_layers.iter()).any(|layer| self.document.layer_tool(*layer).prints()) {
            return Some(section().child(muted(
                "customise-none",
                tr("A layer is printed in one go, with one intensity and number of passes: they are in the Layer tab.")
                    .into(),
            )));
        }
        let all = count.own == count.of;
        let mixed = count.own > 0 && !all;
        let switch = div()
            .id("customise-tool")
            .debug_selector(|| "customise-tool".into())
            .h(px(28.))
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible(|el| el.bg(rgb(palette().accent_soft)))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Customise the tool")),
            )
            .child(object_tree_ui::mini_switch(all, mixed))
            .on_hover(Studio::hint(
                "On: these objects have tool settings of their own. Off: they follow their layer.",
                cx,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.customise(!all);
                cx.notify();
            }));
        let several = (on_layers.iter()).any(|layer| {
            self.document.layer_tool(*layer).is_laser()
                && (self.document.layer(*layer)).is_some_and(|entry| !entry.more.is_empty())
        });
        let mut shown = section().child(switch);
        if all {
            let same_tool = self.selection_tool().is_some();
            return Some(
                div()
                    .debug_selector(|| "customise-settings".into())
                    .border_t_1()
                    .border_b_1()
                    .border_color(rgb(palette().divider))
                    .child(
                        shown
                            .child(muted(
                                "customise-on",
                                tr("These settings are for the selected objects only.").into(),
                            ))
                            .when(several, |el| {
                                el.child(muted(
                                    "customise-one-operation",
                                    tr("The layer runs several operations. A customised object runs only the one below.")
                                        .into(),
                                ))
                            })
                            .when(!same_tool, |el| {
                                el.child(muted(
                                    "customise-tools-differ",
                                    tr("These objects are made with different tools. Select objects of one tool to change their settings.")
                                        .into(),
                                ))
                            }),
                    )
                    .when(same_tool, |el| {
                        let elsewhere = self.tool_settings_elsewhere(Panel::Object, cx);
                        el.child(elsewhere.unwrap_or_else(|| self.tool_settings(cx)))
                            .child(div().h(px(12.)))
                    }),
            );
        }
        if mixed {
            shown = shown.child(muted(
                "customise-mixed",
                t!(
                    "{own} of {of} objects are customised. Turn it on to change them all here.",
                    own = count.own,
                    of = count.of
                ),
            ));
        } else {
            shown = shown.child(muted(
                "customise-off",
                tr("Made with the settings of the layer:").into(),
            ));
        }
        let list = self.document.cut_list();
        Some(
            shown
                .children(on_layers.into_iter().filter_map(|layer| {
                    let row = list.iter().find(|row| row.layer == layer)?;
                    let tool = tr(row.tool.short_label());
                    let operations = (std::iter::once(&row.settings))
                        .chain(row.more.iter().map(|more| &more.settings))
                        .take(if row.tool.is_laser() { usize::MAX } else { 1 })
                        .map(|settings| {
                            let operation = row.tool.operation_label(settings.active_operation);
                            let summary = lasercraft_ui_model::layers::summary(row.tool, settings);
                            format!("{} · {}", tr(operation), tr_text(&summary))
                        })
                        .collect::<Vec<_>>()
                        .join(tr(", then "));
                    Some(
                        div()
                            .debug_selector(move || format!("customise-layer-{layer}"))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(layers_ui::swatch(layer))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(format!("{tool} · {operations}")),
                            ),
                    )
                }))
                .border_t_1()
                .border_b_1()
                .border_color(rgb(palette().divider)),
        )
    }

    /// The Layer tab's line on the objects it does not change.
    pub(super) fn layer_customised_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let layer = self.selection_layer()?;
        let own: Vec<SelectionTarget> = (self.document.processing_settings.iter())
            .filter(|a| a.layer == layer && self.document.is_customised(a))
            .map(|a| SelectionTarget::Shape { id: a.shape_id })
            .collect();
        if own.is_empty() || self.document.layer_tool(layer).prints() {
            return None;
        }
        Some(
            div().px(px(16.)).pb(px(8.)).child(
                div()
                    .id("layer-customised")
                    .debug_selector(|| "layer-customised".into())
                    .text_size(px(11.))
                    .text_color(rgb(palette().accent))
                    .cursor_pointer()
                    .child(t!(
                        "Customised objects, not changed here: {n}",
                        n = own.len()
                    ))
                    .on_hover(Studio::hint("Select them", cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_from_tree(own.clone());
                        cx.notify();
                    })),
            ),
        )
    }

    /// For a selection on several layers: which one the Layer tab is to set.
    pub(super) fn choose_layer_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let mut on_layers: Vec<u8> = Vec::new();
        for id in self.selected_leaves() {
            let layer = (self.document.vector_assignment(id).ok().map(|a| a.layer))
                .or_else(|| self.document.image_print_layer(id));
            if let Some(layer) = layer.filter(|layer| !on_layers.contains(layer)) {
                on_layers.push(layer);
            }
        }
        if on_layers.len() < 2 {
            return None;
        }
        on_layers.sort_by_key(|layer| self.document.layer_rank(*layer));
        Some(
            div()
                .debug_selector(|| "choose-layer".into())
                .px(px(16.))
                .py(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(px(11.))
                .child(tr(
                    "The selection is on several layers. Choose the one to set:",
                ))
                .children(on_layers.into_iter().map(|layer| {
                    let id = format!("choose-layer-{layer}");
                    div()
                        .id(SharedString::from(id.clone()))
                        .debug_selector(move || id.clone())
                        .h(px(28.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(palette().accent_soft)))
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|el| el.bg(rgb(palette().accent_soft)))
                        .child(layers_ui::swatch(layer))
                        .child(tr_name(&self.document.layer_title(layer)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_layer(layer);
                            cx.notify();
                        }))
                })),
        )
    }
}
