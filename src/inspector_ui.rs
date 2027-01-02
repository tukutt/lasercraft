//! The Objects panel and the Properties inspector.
use super::*;
use crate::tool_scope_ui::ToolScope;
use lasercraft_ui_model::{properties::PropertiesTab, tree};

impl Studio {
    #[cfg(test)]
    pub(super) fn processing_target_label(&self) -> &'static str {
        match self.upload.software_target_profile() {
            lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline
            | lasercraft::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar(_) => "M1 Ultra",
        }
    }

    pub(super) fn select_object_row(&mut self, row: tree::Key, modifiers: Modifiers) {
        self.settle_processing_draft_for_selection();
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let anchor = self
            .object_selection_anchor
            .as_ref()
            .filter(|(document, _)| document == &self.metadata.document_id)
            .map(|(_, row)| *row);
        let toggle = modifiers.control || modifiers.platform;
        if let tree::Key::Section(tree::Section::Layer(layer)) = row
            && !toggle
            && !modifiers.shift
        {
            self.select_layer(layer);
            return;
        }
        let targets = tree::row_selection(
            &self.document,
            &self.object_rows(),
            &self.selection.observed.targets,
            anchor,
            row,
            toggle,
            modifiers.shift,
        );
        if !modifiers.shift || anchor.is_none() {
            self.object_selection_anchor = Some((self.metadata.document_id.clone(), row));
        }
        self.select_from_tree(targets);
    }
    pub(super) fn select_objects(&mut self, targets: Vec<SelectionTarget>) {
        self.settle_processing_draft_for_selection();
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        self.dispatch_selection("select_targets", json!({"targets":targets,"change":"replace","expected_selection_epoch":self.selection.observed.epoch}), Transition::Selected { last: None, shift: false });
    }
    /// Output for one Objects row, without changing the selection. The
    /// document revision guards it; the row names its own targets.
    pub(super) fn set_row_output(&mut self, targets: Vec<SelectionTarget>, enabled: bool) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::SetTargetsOutput(cmd::OutputSetArgs {
                scope: lasercraft::output::OutputScope::PRIMARY,
                targets,
                enabled,
                expected_selection_epoch: None,
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.message = match self.handle.try_document_request(request) {
            Some(reply) if reply.ok => Notice::default(),
            Some(reply) => Notice::error(reply.error.unwrap_or_else(|| "Output rejected".into())),
            None => Notice::warning("Lasercraft is busy; try Output again"),
        };
        self.refresh();
    }
    /// Hide or show, lock or unlock targets; `None` keeps that state.
    pub(super) fn set_object_state(
        &mut self,
        targets: Vec<SelectionTarget>,
        hidden: Option<bool>,
        locked: Option<bool>,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::SetObjectState(cmd::SetObjectStateArgs {
                targets,
                hidden,
                locked,
                expected_selection_epoch: None,
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            studio.message = if reply.ok {
                Notice::default()
            } else {
                Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "Objects changed; try again".into()),
                )
            };
            studio.refresh();
        });
    }
    /// While the Objects panel is folded away, one line naming the
    /// selection: inside a group it starts with the path back to All
    /// objects, then "Show objects". The open tree already shows both.
    pub(super) fn object_selection_navigation(&self, cx: &mut Context<Self>) -> Option<Div> {
        let targets = &self.selection.observed.targets;
        // With the Objects panel open the tree names the selection; a whole
        // layer is still named here, since this panel then edits the layer.
        if targets.is_empty()
            || (self.panels.is_visible(Panel::Objects) && self.selected_layer().is_none())
        {
            return None;
        }
        let groups = objects_ui::group_path(&self.document, targets);
        let mut path = div().flex().flex_wrap().items_center().gap(px(4.));
        if !groups.is_empty() {
            let ancestors = std::iter::once((
                "All objects".to_string(),
                objects_ui::scope_targets(&self.document, &[]),
            ))
            .chain(groups.into_iter().map(|id| {
                (
                    objects_ui::title(&self.document, SelectionTarget::Group { id }),
                    vec![SelectionTarget::Group { id }],
                )
            }));
            for (index, (label, selection)) in ancestors.enumerate() {
                if index > 0 {
                    path = path.child("›");
                }
                path = path.child(
                    div()
                        .id(SharedString::from(format!("selection-path-{index}")))
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .py(px(3.))
                        .px(px(3.))
                        .text_color(rgb(palette().accent))
                        .cursor_pointer()
                        .child(tr(label))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_objects(selection.clone());
                            cx.notify();
                        })),
                );
            }
            path = path.child("›");
        }
        let caption = match targets.as_slice() {
            _ if let Some(layer) = self.selected_layer() => {
                let title = tr_name(&self.document.layer_title(layer));
                let row = self
                    .document
                    .cut_list()
                    .into_iter()
                    .find(|r| r.layer == layer);
                match row {
                    Some(row) => {
                        let objects = match row.objects {
                            1 => "1 object".to_string(),
                            n => format!("{n} objects"),
                        };
                        match row.own_settings {
                            0 => format!("{title} · {objects}"),
                            own => {
                                t!(
                                    "{title} · {objects}; {own} keep their own settings",
                                    title = title,
                                    objects = objects,
                                    own = own
                                )
                            }
                        }
                    }
                    None => title,
                }
            }
            [target] => objects_ui::title(&self.document, *target),
            _ => t!(
                "{a} objects selected",
                a = lasercraft::controller::resolve_target_leaf_ids(&self.document, targets)
                    .unwrap_or_default()
                    .len()
            ),
        };
        Some(
            div()
                .px(px(16.))
                .min_h(px(28.))
                .text_size(px(11.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    path.child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(tr(caption)),
                    ),
                )
                .when(!self.panels.is_visible(Panel::Objects), |row| {
                    row.child(
                        div()
                            .id("inspector-show-objects")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .flex_shrink_0()
                            .py(px(5.))
                            .text_color(rgb(palette().accent))
                            .cursor_pointer()
                            .child(tr("Show objects"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_panel_open(Panel::Objects, true, cx);
                                this.canvas_gesture = None;
                                this.selection_drag = None;
                                this.canvas_marquee = None;
                                this.reveal_selection_again();
                                cx.notify();
                            })),
                    )
                }),
        )
    }
    pub(super) fn objects_panel(&self, cx: &mut Context<Self>) -> Div {
        let rows = self.object_tree_rows(cx);
        div()
            .debug_selector(|| "objects-panel".into())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(11.))
            .child(self.layers_title(cx))
            .child(rows)
            .when(!self.selection.observed.targets.is_empty(), |panel| {
                let mut actions = div().p(px(6.)).flex().flex_wrap().gap(px(4.));
                for (hidden, locked, label, id) in [
                    (Some(true), None, "Hide", "objects-hide-selected"),
                    (Some(false), None, "Show", "objects-show-selected"),
                    (None, Some(true), "Lock", "objects-lock-selected"),
                    (None, Some(false), "Unlock", "objects-unlock-selected"),
                ] {
                    let targets = self.selection.observed.targets.clone();
                    actions = actions.child(
                        div()
                            .id(id)
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .flex_1()
                            .px(px(4.))
                            .py(px(6.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(4.))
                            .text_size(px(10.))
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .child(tr(label))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_object_state(targets.clone(), hidden, locked);
                                cx.notify();
                            })),
                    );
                }
                panel.child(actions)
            })
    }

    /// Device, tool, material and distance.
    fn machine_tab(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.panels.is_visible(lasercraft::panels::Panel::Run) {
            let note = div()
                .debug_selector(|| "machine-in-run".into())
                .p(px(16.))
                .text_size(px(11.))
                .text_color(rgb(palette().text_muted))
                .child(tr("The machine is in the Run panel."));
            return vec![note.into_any_element()];
        }
        self.machine_settings(cx)
    }

    /// Device, tool, material and distance: in the Run panel, or in
    /// Properties while that is closed. Move head is a child of its own, at
    /// `HEAD_SECTION`, so the panel can scroll to it.
    pub(super) fn machine_settings(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let device = div()
            .w_full()
            .flex()
            .flex_col()
            .child(self.device_card(cx))
            .when_some(
                device_connection_ui::module_note(&self.handle.device().connection),
                |panel, note| {
                    panel.child(
                        div()
                            .debug_selector(|| "module-note".into())
                            .px(px(16.))
                            .py(px(8.))
                            .text_size(px(11.))
                            .text_color(rgb(palette().danger))
                            .child(tr(note)),
                    )
                },
            )
            .children(self.machine_ink_test(cx));
        vec![
            device.into_any_element(),
            self.head_section(cx).into_any_element(),
            self.job_settings(cx).into_any_element(),
        ]
    }

    /// What is on the machine, the material and the distance.
    fn job_settings(&self, cx: &mut Context<Self>) -> Div {
        let mut p = div()
            .w_full()
            .flex()
            .flex_col()
            .children(self.connected_accessories())
            .children(self.machine_blade(cx))
            .child(self.my_machine_row(cx));
        p = p.child(
            div()
                .h(px(34.))
                .px(px(16.))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.))
                .child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child(tr("Material")),
                )
                .child(
                    div()
                        .id("sidebar-material-menu")
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                        .h(px(30.))
                        .px(px(3.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .child(tr(self
                            .document
                            .material_contexts
                            .first()
                            .and_then(|c| c.material.as_ref())
                            .map(|m| m.name.clone())
                            .unwrap_or_else(|| "Unknown Material".into())))
                        .child(icon(Icon::Chevron, palette().text))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_materials(cx);
                            cx.notify();
                        })),
                ),
        );
        if self.ordinary_process.conflict {
            p = p.child(
                div()
                    .px(px(16.))
                    .py(px(5.))
                    .text_size(px(11.))
                    .text_color(rgb(palette().danger))
                    .child(tr("Process selection changed in this session"))
                    .child(
                        div()
                            .id("use-shared-process-selection")
                            .cursor_pointer()
                            .text_color(rgb(palette().accent))
                            .child(tr("Use shared selection"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let status = this.handle.ordinary_process_context_status();
                                if this.ordinary_process.use_shared(
                                    &status.document_id,
                                    status.document_revision,
                                    status.selection_revision,
                                    status.selection,
                                ) {
                                    if let Some(selection) = status.selection {
                                        this.upload.adopt_ordinary_selection(selection);
                                    } else {
                                        this.upload.clear_ordinary_selection();
                                    }
                                    this.upload.message =
                                        "Shared Process selection is ready to review".into();
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        if !self.needs_distance() {
            return p.child(
                div()
                    .debug_selector(|| "distance-not-needed".into())
                    .h(px(34.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(tr("Distance")),
                    )
                    .child(tr("Not needed for this blade")),
            );
        }
        p = p.child(
            div()
                .id("sidebar-distance")
                .relative()
                .px(px(16.))
                .py(px(5.))
                .text_size(px(11.))
                .child(self.setup_input(0, "Distance", true, cx))
                .when_some(self.automatic_distance.measure_failure(), |el, failure| {
                    el.child(
                        div()
                            .mt(px(4.))
                            .text_color(rgb(palette().danger))
                            .child(tr(failure)),
                    )
                })
                .children((self.home_offer("distance-home", cx)).map(|offer| offer.mt(px(6.))))
                .when(
                    self.automatic_distance
                        .current
                        .as_ref()
                        .is_some_and(|v| v.busy() && !v.jog && !v.ink_test),
                    |el| {
                        el.child(
                            div()
                                .mt(px(4.))
                                .text_color(rgb(palette().text_muted))
                                .child(tr("Measuring Distance…")),
                        )
                    },
                )
                .when_some(
                    sidebar_distance_message(&self.automatic_distance),
                    |el, message| {
                        el.child(
                            div()
                                .mt(px(4.))
                                .text_color(rgb(palette().text_muted))
                                .child(tr_text(message)),
                        )
                    },
                )
                .when(self.marking.flag_menu_open, |el| {
                    let mut menu = div()
                        .id("mark-area-menu")
                        .absolute()
                        .left(px(58.))
                        .top(px(38.))
                        .w(px(192.))
                        .p(px(5.))
                        .bg(rgb(palette().panel))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .rounded(px(5.))
                        .flex()
                        .flex_col()
                        .gap(px(3.));
                    menu = menu
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                this.marking.flag_menu_open = false;
                                this.marking.clear_confirmation = false;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.marking.flag_menu_open = false;
                            this.marking.clear_confirmation = false;
                            cx.notify();
                        }));
                    let actions: &[(&str, &str)] = if self.marking.clear_confirmation {
                        &[("cancel", "Cancel"), ("confirm", "Confirm")]
                    } else {
                        &[
                            ("mark", "Mark area"),
                            ("add", "Add another marked area"),
                            ("preview", "Preview marked area"),
                            ("delete", "Delete marked area"),
                        ]
                    };
                    if self.marking.clear_confirmation {
                        menu = menu.child(div().p(px(6.)).child(tr("Delete all marked areas?")));
                    }
                    for &(id, label) in actions {
                        menu = menu.child(
                            div()
                                .id(id)
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                                .px(px(8.))
                                .py(px(8.))
                                .cursor_pointer()
                                .hover(|style| style.bg(rgb(palette().window)))
                                .child(tr(label))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    match id {
                                        "mark" => this.open_mark_area(cx),
                                        "add" => this.open_mark_area_with_existing(true, cx),
                                        "preview" => {
                                            this.open_mark_area_with_existing(true, cx);
                                            this.marking.preview_requested = true;
                                        }
                                        "delete" => {
                                            this.marking.clear_confirmation = true;
                                            this.marking.clear_revision =
                                                Some(this.marking.overlay_revision);
                                        }
                                        "cancel" => {
                                            this.marking.flag_menu_open = false;
                                            this.marking.clear_confirmation = false;
                                        }
                                        "confirm" => {
                                            this.marking.flag_menu_open = false;
                                            this.marking.clear_confirmation = false;
                                            let revision = this.marking.clear_revision.take();
                                            this.request_marking_action(
                                                "mark_area_clear",
                                                json!({"expected_overlay_revision":revision}),
                                                cx,
                                            );
                                        }
                                        _ => unreachable!(),
                                    }
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                        );
                    }
                    el.child(deferred(menu).with_priority(3))
                })
                .when(self.marking.flag_hovered, |el| {
                    el.child(
                        deferred(
                            div()
                                .id("mark-area-tooltip")
                                .absolute()
                                .left(px(66.))
                                .top(px(38.))
                                .px(px(10.))
                                .py(px(7.))
                                .bg(rgb(0x1d2129))
                                .text_color(rgb(palette().on_accent))
                                .rounded(px(4.))
                                .child(tr("Mark area")),
                        )
                        .with_priority(2),
                    )
                })
                .when(self.distance_hovered, |el| {
                    // Keep the popover anchored to this Distance row, but paint
                    // it after the remaining scroll-pane siblings. Otherwise
                    // the Vector header and settings cover its instructions.
                    el.child(deferred(self.automatic_distance_tooltip()).with_priority(1))
                }),
        );
        p
    }

    fn properties_tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.properties_tabs.shown();
        let mut bar = div()
            .h(px(34.))
            .flex_shrink_0()
            .px(px(12.))
            .flex()
            .gap(px(4.))
            .border_b_1()
            .border_color(rgb(palette().divider))
            .text_size(px(12.));
        for tab in PropertiesTab::ALL {
            let active = tab == shown;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("properties-tab-{}", tab.id())))
                    .debug_selector(move || format!("properties-tab-{}", tab.id()))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_b_2()
                    .border_color(if active {
                        rgb(palette().accent)
                    } else {
                        rgba(0x00000000)
                    })
                    .text_color(rgb(if active {
                        palette().text
                    } else {
                        palette().text_muted
                    }))
                    .cursor_pointer()
                    .child(tr(tab.title()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.properties_tabs.show(tab);
                        cx.notify();
                    })),
            );
        }
        bar
    }

    /// The selected objects: their colour, output and own options.
    fn object_tab(&self, cx: &mut Context<Self>) -> Div {
        let targets = &self.selection.observed.targets;
        let mut tab = div().w_full().flex().flex_col().text_size(px(11.));
        let heading = |title: String| {
            div()
                .debug_selector(|| "object-tab-title".into())
                .px(px(16.))
                .pt(px(12.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(tr(title))
        };
        if self.text_creating() {
            return tab
                .child(heading("New text".into()))
                .child(self.new_object_layer_row(cx))
                .child(
                    div()
                        .px(px(16.))
                        .py(px(12.))
                        .children(self.text_options(cx)),
                );
        }
        if self.tool_options_shown() {
            let (title, options) = self.tool_options(cx);
            return tab
                .child(heading(title.into()))
                .child(self.new_object_layer_row(cx))
                .children(self.arc_controls(cx))
                .child(options);
        }
        tab = tab.children(self.arc_controls(cx));
        if targets.is_empty() {
            return tab.child(
                div()
                    .debug_selector(|| "object-tab-empty".into())
                    .p(px(16.))
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Select an object to see its options.")),
            );
        }
        let title = match targets.as_slice() {
            [target] => objects_ui::title(&self.document, *target),
            _ => objects_ui::summary(&self.document, targets),
        };
        tab = tab
            .child(heading(title))
            .children(self.object_actions(cx))
            .children(
                (self.node_toolbar(cx)).map(|nodes| div().px(px(16.)).py(px(8.)).child(nodes)),
            )
            .children(self.action_settings(cx))
            .child(self.transform_fields(cx))
            .child(self.selection_layer_row(cx))
            .children(self.customise_section(cx))
            .children(self.power_scale_row(cx))
            .children(self.print_colour_rows(cx));
        let options = div()
            .px(px(16.))
            .py(px(6.))
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(self.corner_controls(cx))
            .children(self.shape_options(cx))
            .children(self.edit_nodes_option(cx))
            .children(self.clip_mask_controls(cx))
            .children(self.array_controls(cx))
            .children(self.code_controls(cx))
            .children(self.text_attach_control(cx))
            .when(
                !self.text_creation.active && self.selected_standalone_text().is_some(),
                |options| options.child(self.text_content_toolbar(cx)),
            )
            .children(self.text_options(cx))
            .when(self.primitive_draft.is_some(), |row| {
                row.child(self.primitive_parameters(cx))
            });
        tab.child(options).children(self.picture_options(cx))
    }

    /// Colour and output of the selection, with the colour picker when open.
    fn selection_layer_row(&self, cx: &mut Context<Self>) -> Div {
        let selected = !self.selection.observed.targets.is_empty();
        div()
            .child(
                div()
                    .h(px(45.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(selected, |row| {
                        row.child(self.layer_button(self.selection_layer(), cx))
                    })
                    .child(self.output_control(cx)),
            )
            .when(self.layer_menu_open && selected, |el| {
                el.child(self.layer_picker(self.selection_layer(), cx))
            })
    }

    /// Messages about a field or an import, shown above every tab.
    fn properties_feedback(&self) -> Div {
        let mut p = div().w_full().flex().flex_col().flex_shrink_0();
        if let Some(diagnostic) = &self.import_diagnostic {
            p = p.child(
                div()
                    .px(px(16.))
                    .text_size(px(11.))
                    .text_color(rgb(palette().danger))
                    .child(diagnostic.clone()),
            );
        }
        // Messages live in the canvas message area; this row shows only
        // field-bound feedback, and only while there is some.
        let feedback_text = self
            .retained_primitive_stale_feedback()
            .or(self.geometry.error.as_deref())
            .unwrap_or_default()
            .to_string();
        let primitive_stale_feedback =
            feedback_text == "Selection or document changed; reset the Polygon or Star draft";
        p = p.when(!feedback_text.is_empty(), |p| {
            p.child(
                div()
                    .id("editor-feedback")
                    .px(px(16.))
                    .min_h(px(24.))
                    .flex()
                    .items_start()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(24.))
                            .flex()
                            .text_size(px(11.))
                            .text_color(rgb(palette().danger))
                            .when(primitive_stale_feedback, |row| {
                                row.flex_col()
                                    .justify_center()
                                    .child(tr("Selection or document changed;"))
                                    .child(tr("reset the Polygon or Star draft"))
                            })
                            .when(!primitive_stale_feedback, |row| {
                                row.items_center().child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(tr_text(&feedback_text)),
                                )
                            }),
                    ),
            )
        });
        p
    }

    /// Operation and settings of the selection.
    fn layer_tab(&self, cx: &mut Context<Self>) -> Div {
        let mut p = div()
            .w_full()
            .flex()
            .flex_col()
            .child(self.layer_tab_row(cx))
            .children(self.image_print_row(cx))
            .children(self.layer_name_row(cx))
            .children(self.tool_row(cx))
            .children(self.mat_to_take_out())
            .children(self.layer_material_row(cx))
            .children(self.layer_default_row(cx))
            .children(self.layer_customised_row(cx))
            .children(self.layer_operations_section(cx))
            .children(self.air_section(cx));
        let selection_ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default();
        let hidden_count = selection_ids
            .iter()
            .filter(|id| self.document.is_hidden(**id))
            .count();
        if hidden_count > 0 {
            p = p.child(div().px(px(16.)).py(px(6.)).text_size(px(11.)).child(t!(
                "{hidden_count} selected objects hidden: not drawn or output.",
                hidden_count = hidden_count
            )));
        }
        p = p.children(self.object_selection_navigation(cx));
        if let Some(choose) = self.choose_layer_section(cx) {
            return p.child(choose);
        }
        p.child(self.tool_settings(cx))
    }

    /// The top of the Layer tab: the layer and whether it goes out, or the same
    /// for the selected objects when they are not on one layer.
    fn layer_tab_row(&self, cx: &mut Context<Self>) -> Div {
        let Some(layer) = self.selection_layer() else {
            return self.selection_layer_row(cx);
        };
        let output = self.document.layer(layer).is_none_or(|entry| entry.output);
        div()
            .child(
                div()
                    .h(px(45.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(rgb(palette().text_muted))
                    .child(self.layer_button(Some(layer), cx))
                    .child(
                        div()
                            .id("layer-tab-output")
                            .debug_selector(|| "layer-tab-output".into())
                            .h(px(28.))
                            .px(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .cursor_pointer()
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .child(tr("Output"))
                            .child(object_tree_ui::mini_switch(output, false))
                            .on_hover(Studio::hint("Output: include this layer in processing", cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_layer(json!({"layer": layer, "output": !output}));
                                cx.notify();
                            })),
                    ),
            )
            .when(self.layer_menu_open, |el| {
                el.child(self.layer_picker(Some(layer), cx))
            })
    }

    /// Operation and settings of the layer, in its tab, or of the customised
    /// objects in theirs.
    pub(super) fn tool_settings(&self, cx: &mut Context<Self>) -> Div {
        let mut p = div().w_full().flex().flex_col();
        let of_layer = matches!(self.tool_scope, ToolScope::Layer(_));
        let scoped = self.scoped_settings().unwrap_or_default();
        let nothing = self.selection.observed.targets.is_empty();
        let mixed = self.active_fill().is_none()
            && self.active_bitmap().is_none()
            && (self.scoped_processing()).is_none_or(|selection| selection.mode.is_none());
        let all_info = !scoped.is_empty()
            && (scoped.iter()).all(|a| a.active_operation == VectorOperation::Info);
        if let Some(foil) = self.active_foil() {
            p = p
                .child(self.vector_operation_controls(cx))
                .child(self.foil_controls(foil, cx));
        } else if let Some(pen) = self.active_pen() {
            p = p
                .child(self.vector_operation_controls(cx))
                .child(self.pen_controls(pen, cx));
        } else if let Some((_, ink)) = self.active_ink().filter(|_| of_layer) {
            p = p
                .child(self.ink_controls(ink, cx))
                .children((self.mat_section(cx)).map(|mat| mat.px(px(18.)).mt(px(10.))));
        } else if let Some(blade) = self.active_blade() {
            p = p
                .child(self.vector_operation_controls(cx))
                .child(self.blade_controls(blade, cx));
        } else if all_info {
            p = p.child(self.vector_operation_controls(cx)).child(
                div()
                    .id("info-operation-note")
                    .debug_selector(|| "info-operation-note".into())
                    .text_size(px(12.))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Info")))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(tr("Notes for you: shown and saved, never sent to the laser. Not framed, timed or processed.")),
                    ),
            );
        } else if mixed {
            if !nothing {
                p = p.child(self.vector_operation_controls(cx));
            }
            p = p.child(
                div()
                    .text_size(px(12.))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(tr(if nothing {
                        "Select objects to edit".to_string()
                    } else {
                        objects_ui::summary(&self.document, &self.selection.observed.targets)
                    }))
                    .child(tr(
                        "Choose an operation above, or select an object in the tree.",
                    )),
            );
        } else {
            let segments = self.vector_operation_controls(cx);
            let aggregate = self.scoped_processing();
            // One set of settings, which can come from one material.
            let singleton_vector = of_layer
                || self.selection.observed.targets
                    == [SelectionTarget::Shape { id: self.selected }];
            let fill_active = self.active_fill().is_some();
            let bitmap_active = self.active_bitmap().is_some();
            let attribution = (scoped.first())
                .map(|settings| settings.origin(settings.active_operation))
                .and_then(|origin| match origin {
                    lasercraft::material_context::ProfileOrigin::OfficialRecipe { provenance } => {
                        Some((**provenance).clone())
                    }
                    _ => None,
                });
            let (mut material_title, mut material_context) = attribution.map_or_else(
                || (tr("User-defined").to_string(), String::new()),
                |entry| {
                    let name = self
                        .document
                        .material_contexts
                        .first()
                        .and_then(|c| c.material.as_ref())
                        .filter(|m| {
                            m.id == entry.recipe_key.material_id
                                && m.catalogue_snapshot_sha256 == entry.catalogue_snapshot_sha256
                        })
                        .map(|m| m.name.as_str())
                        .or_else(|| {
                            self.material.matching_name(
                                &entry.catalogue_snapshot_sha256,
                                entry.recipe_key.material_id,
                            )
                        });
                    (
                        name.map(str::to_owned).unwrap_or_else(|| {
                            t!("Material {a}", a = entry.recipe_key.material_id)
                        }),
                        "Material settings".into(),
                    )
                },
            );
            if !singleton_vector && !bitmap_active {
                material_title =
                    objects_ui::summary(&self.document, &self.selection.observed.targets);
                material_context = "Only edited values change".into();
            }
            p = p
                .child(segments)
                .when(!singleton_vector && !bitmap_active, |panel| {
                    // Keep numeric hit areas fixed when the last mixed value becomes common.
                    panel.child(
                        div()
                            .px(px(18.))
                            .h(px(32.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .text_size(px(10.))
                            .text_color(rgb(palette().text_muted))
                            .when(
                                aggregate.as_ref().is_some_and(|selection| {
                                    selection.mode.is_none()
                                        || selection.values.iter().any(String::is_empty)
                                }),
                                |row| row.child(tr("Edit a value to apply it to the selection.")),
                            ),
                    )
                })
                .child(
                    // Settings source on the left; the grid test and recipe
                    // save sit beside it as links instead of two full rows.
                    div()
                        .min_h(px(38.))
                        .px(px(20.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(11.))
                        .child(
                            div()
                                .id("material-browser-open")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .child(div().truncate().child(material_title))
                                .when(!material_context.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette().text_muted))
                                            .child(material_context),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id("save-recipe")
                                .debug_selector(|| "save-recipe".into())
                                .flex_shrink_0()
                                .text_color(rgb(palette().accent))
                                .cursor_pointer()
                                .child(tr("Save as material"))
                                .on_hover(Studio::hint("Save these settings in My materials", cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_recipe_form(None, window, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .when(fill_active, |panel| {
                    panel
                        .child(self.engraving_style_controls(cx))
                        .child(self.fill_type_controls(cx))
                })
                .child(
                    div()
                        .px(px(18.))
                        .child(self.processing_slider_row("Power (%)", 0, cx)),
                )
                .child(
                    div()
                        .px(px(18.))
                        .child(self.processing_slider_row("Speed (mm/s)", 1, cx)),
                )
                .child(
                    div()
                        .px(px(18.))
                        .child(self.value_row_with_note("Pass", 2, cx)),
                )
                .when(bitmap_active, |panel| {
                    let resampled = self.bitmap_draft.as_ref().is_none_or(|draft| {
                        draft.mode != lasercraft::raster::BitmapMode::PassThrough
                    });
                    panel
                        .when(resampled, |panel| {
                            panel.child(div().px(px(18.)).child(self.processing_slider_row(
                                "Lines per cm",
                                3,
                                cx,
                            )))
                        })
                        .child(
                            div()
                                .px(px(18.))
                                .mt(px(10.))
                                .text_size(px(11.))
                                .text_color(rgb(palette().text_muted))
                                .child(tr("Mode and adjustments are in the Object tab.")),
                        )
                })
                .when(fill_active, |panel| {
                    panel
                        .child(div().px(px(18.)).child(self.processing_slider_row(
                            "Lines per cm",
                            3,
                            cx,
                        )))
                        .child(self.fill_options_section(cx))
                })
                .when_some(self.bitmap_settings_feedback(), |panel, feedback| {
                    panel.child(
                        div()
                            .id("bitmap-settings-feedback")
                            .mx(px(18.))
                            .mt(px(8.))
                            .text_size(px(11.))
                            .min_w(px(0.))
                            .text_color(rgb(notice_ui::colours(self.message.kind).2))
                            .child(tr_text(feedback)),
                    )
                })
                .child(
                    div()
                        .mx(px(18.))
                        .mt(px(10.))
                        .text_size(px(11.))
                        .id("processing-apply")
                        .text_color(rgb(if self.processing_settings_pending() {
                            palette().text
                        } else {
                            palette().text_muted
                        }))
                        .when(self.processing_settings_pending(), |el| {
                            el.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                this.commit_processing_settings();
                                cx.notify();
                            }))
                        })
                        .when(self.processing_settings_pending(), |el| {
                            el.child(tr(self.processing_scope_label()))
                        }),
                )
                .when(of_layer || bitmap_active, |panel| {
                    panel.child(
                        div()
                            .id("planning-details-toggle")
                            .mx(px(18.))
                            .mt(px(14.))
                            .text_size(px(11.))
                            .text_color(rgb(palette().text_muted))
                            .cursor_pointer()
                            .child(tr(if self.planning_details_open {
                                "Layer and priority ▴"
                            } else {
                                "Layer and priority ▾"
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.planning_details_open = !this.planning_details_open;
                                cx.notify();
                            })),
                    )
                })
                .when(
                    self.planning_details_open && (of_layer || bitmap_active),
                    |panel| {
                        panel
                            .child(
                                div()
                                    .mx(px(18.))
                                    .mt(px(14.))
                                    .text_size(px(11.))
                                    .child(tr("Selected outline planning keys")),
                            )
                            .child(
                                div()
                                    .mx(px(18.))
                                    .mt(px(5.))
                                    .flex()
                                    .justify_between()
                                    .items_center()
                                    .child(tr("Layer"))
                                    .child(self.planning_input(0, cx)),
                            )
                            .child(
                                div()
                                    .mx(px(18.))
                                    .mt(px(5.))
                                    .flex()
                                    .justify_between()
                                    .items_center()
                                    .child(tr("Priority"))
                                    .child(self.planning_input(1, cx)),
                            )
                            .child(
                                div()
                                    .mx(px(18.))
                                    .mt(px(4.))
                                    .text_size(px(10.))
                                    .text_color(rgb(palette().text_muted))
                                    .child(tr("Blank = Unassigned · signed whole numbers")),
                            )
                            .child(
                                div()
                                    .mx(px(18.))
                                    .mt(px(6.))
                                    .text_size(px(11.))
                                    .id("planning-apply")
                                    .cursor_pointer()
                                    .child(tr("Apply keys to selected outline"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_planning_keys();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .mx(px(18.))
                                    .mt(px(4.))
                                    .text_size(px(11.))
                                    .id("planning-reset")
                                    .cursor_pointer()
                                    .child(tr("Reset key draft"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.planning_draft = None;
                                        this.message = Notice::done(
                                            "Layer and priority draft reset to accepted keys",
                                        );
                                        cx.notify();
                                    })),
                            )
                    },
                )
                .child(self.cut_options_section(cx));
        }
        p
    }

    pub(super) fn inspector(&self, cx: &mut Context<Self>) -> Div {
        let tab = match self.properties_tabs.shown() {
            PropertiesTab::Object => vec![self.object_tab(cx).into_any_element()],
            PropertiesTab::Layer => vec![self.layer_tab(cx).into_any_element()],
            PropertiesTab::Machine => self.machine_tab(cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(rgb(palette().text))
            .child(self.properties_tab_bar(cx))
            .children(self.text_edit_bar(cx))
            .child(self.properties_feedback())
            .child(
                div()
                    .debug_selector(|| "properties-panel".into())
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("inspector-settings-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.inspector_scroll)
                            .children(tab),
                    )
                    .child(Scrollbar::vertical(&self.inspector_scroll).mode(ScrollbarMode::Always)),
            )
            // Below the fields: it goes when a click applies the draft, and
            // must not move what is being clicked.
            .children(
                self.transform_notice(cx)
                    .map(|notice| notice.flex_shrink_0().px(px(16.)).py(px(4.))),
            )
            .child(self.run_buttons(cx))
    }

    /// Preview, Framing and Process.
    pub(super) fn run_buttons(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(palette().divider))
            .px(px(15.))
            .py(px(9.))
            .children(self.run_order_link(cx))
            .child(
                div()
                    .h(px(32.))
                    .flex()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(5.))
                            .text_size(px(11.))
                            .cursor_pointer()
                            .child(tr("Preview"))
                            .id("click-13")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_preview(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(5.))
                            .text_size(px(11.))
                            .cursor_pointer()
                            .child(tr("Framing"))
                            .id("open-framing")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_framing();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .mt(px(8.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(if self.automatic_distance.status_uncertain {
                        palette().track
                    } else {
                        palette().primary
                    }))
                    .rounded(px(5.))
                    .text_color(rgb(if self.automatic_distance.status_uncertain {
                        palette().text_muted
                    } else {
                        palette().on_accent
                    }))
                    .text_size(px(11.))
                    .child(tr(if self.automatic_distance.status_uncertain {
                        "Checking Distance…"
                    } else {
                        "Process"
                    }))
                    .id("click-15")
                    .debug_selector(|| "process".into())
                    .when(!self.automatic_distance.status_uncertain, |button| {
                        button
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_process(cx);
                                cx.notify();
                            }))
                    }),
            )
    }
}
