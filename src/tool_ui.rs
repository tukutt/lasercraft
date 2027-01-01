//! The Tool row of the Layer tab: what the selected layer is made with.
use super::*;

impl Studio {
    /// The tool of the selected objects, if they share one.
    pub(super) fn selection_tool(&self) -> Option<SheetTool> {
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        self.document.common_tool(&ids)
    }

    pub(super) fn uses_blade(&self) -> bool {
        (self.document.tool_runs().iter()).any(|run| run.tool.is_blade())
    }

    /// The tool of the job, or of its current step, that the multi-function
    /// module holds.
    pub(super) fn step_carriage_tool(&self) -> Option<SheetTool> {
        match self.process_steps.as_ref() {
            Some(steps) => (steps.step().tools.iter().copied()).find(|tool| tool.in_carriage()),
            None => self.document.tool_steps().first()?.carriage_tool(),
        }
    }

    /// Whether the job, or its current step, needs the measured Distance.
    pub(super) fn needs_distance(&self) -> bool {
        self.step_carriage_tool().is_none()
    }

    pub(super) fn set_electrostatic_mat(&mut self, on: bool) {
        self.submit_tool(cmd::SetToolArgs {
            tool: None,
            layer: None,
            electrostatic_mat: Some(on),
        });
    }

    fn set_layer_tool(&mut self, layer: u8, tool: SheetTool) {
        self.submit_tool(cmd::SetToolArgs {
            tool: Some(tool),
            layer: Some(layer),
            electrostatic_mat: None,
        });
    }

    fn submit_tool(&mut self, args: cmd::SetToolArgs) {
        if self.editor_settings_pending() || self.queued_history.is_some() {
            self.message = Notice::info("Apply or reset pending settings before changing the tool");
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::SetTool(args),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            studio.refresh();
            if !reply.ok {
                studio.message = Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "The tool was not changed".into()),
                );
            }
        });
    }

    /// None unless the selection is on one layer; images are laser work.
    pub(super) fn tool_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let layer = self.selection_layer()?;
        let current = self.document.layer_tool(layer);
        let mut choices = div()
            .w_full()
            .flex()
            .flex_wrap()
            .bg(rgb(palette().raised))
            .rounded(px(6.));
        for (i, tool) in SheetTool::ALL.into_iter().enumerate() {
            let selected = tool == current;
            // The layer's own tool stays in sight, ticked or not.
            if !selected && !self.owns_tool(tool) {
                continue;
            }
            choices = choices.child(
                div()
                    .id(SharedString::from(format!("tool-{i}")))
                    .debug_selector(move || format!("tool-{i}"))
                    .h(px(26.))
                    .px(px(6.))
                    .flex_grow(1.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(if selected {
                        palette().border
                    } else {
                        palette().raised
                    }))
                    .when(selected, |el| {
                        el.bg(rgb(palette().panel))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |el| {
                        el.text_color(rgb(palette().text_muted)).cursor_pointer()
                    })
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|el| el.bg(rgb(palette().accent_soft)))
                    .child(tr(tool.short_label()))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            if !selected {
                                this.set_layer_tool(layer, tool);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !selected {
                            this.set_layer_tool(layer, tool);
                        }
                        cx.notify();
                    })),
            );
        }
        Some(
            div()
                .debug_selector(|| "layer-tool".into())
                .px(px(16.))
                .py(px(6.))
                .text_size(px(11.))
                .child(choices)
                .children(self.tool_not_ticked(current).map(|note| {
                    div()
                        .debug_selector(|| "tool-not-ticked".into())
                        .pt(px(6.))
                        .text_color(rgb(palette().text_muted))
                        .child(note)
                })),
        )
    }
}
