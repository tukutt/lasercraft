//! The Tool row in Properties: what the active sheet is made with.
use super::*;

impl Studio {
    pub(super) fn set_sheet_tool(&mut self, tool: SheetTool, electrostatic_mat: Option<bool>) {
        if self.editor_settings_pending() || self.queued_history.is_some() {
            self.message = Notice::info("Apply or reset pending settings before changing the tool");
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::SetTool(cmd::SetToolArgs {
                tool,
                electrostatic_mat,
            }),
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

    pub(super) fn tool_row(&self, cx: &mut Context<Self>) -> Div {
        let mut choices = div()
            .w_full()
            .flex()
            .flex_wrap()
            .bg(rgb(palette().raised))
            .rounded(px(6.));
        for (i, tool) in SheetTool::ALL.into_iter().enumerate() {
            let selected = tool == self.document.tool;
            choices = choices.child(
                div()
                    .id(SharedString::from(format!("tool-{i}")))
                    .debug_selector(move || format!("tool-{i}"))
                    .h(px(26.))
                    .px(px(8.))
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
                                this.set_sheet_tool(tool, None);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !selected {
                            this.set_sheet_tool(tool, None);
                        }
                        cx.notify();
                    })),
            );
        }
        div()
            .px(px(16.))
            .py(px(6.))
            .text_size(px(11.))
            .child(choices)
    }
}
