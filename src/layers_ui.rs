//! The layers of the Objects panel's tree and the layer picker in the settings
//! panel, thin over list/set/move layer commands.
use super::*;
use lasercraft::layers::{LAYER_COUNT, colour};
use lasercraft_ui_model::{
    layers,
    tree::{self, Hidden, Key, Section},
};
use object_tree_ui::row_count;

pub(super) fn swatch(layer: u8) -> Div {
    div()
        .w(px(12.))
        .h(px(12.))
        .flex_shrink_0()
        .rounded(px(2.))
        // Black shows on a dark panel too.
        .border_1()
        .border_color(rgb(palette().border))
        .bg(rgb(colour(layer)))
}

impl Studio {
    /// Send a layer command; the reply refreshes the document.
    fn layer_command(&mut self, action: &str, arguments: serde_json::Value) {
        let done = if action == "move_layer" {
            self.layer_moved_text()
        } else {
            "Layers updated"
        };
        self.layer_command_with(action, arguments, done);
    }

    pub(super) fn layer_command_with(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        done: &'static str,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return;
            }
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, move |studio, reply| {
            studio.refresh();
            studio.message = if reply.ok {
                Notice::done(done)
            } else {
                Notice::error(
                    reply
                        .error
                        .unwrap_or_else(|| "Layer change rejected".into()),
                )
            };
        });
    }

    pub(super) fn edit_layer(&mut self, edit: serde_json::Value) {
        self.layer_command("set_layer", edit);
    }

    /// Put the selection on a layer.
    pub(super) fn pick_layer(&mut self, layer: u8) {
        let targets = self.selection.observed.targets.clone();
        let epoch = self.selection.observed.epoch;
        self.layer_command(
            "set_targets_layer",
            json!({"targets":targets,"layer":layer,"expected_selection_epoch":epoch}),
        );
    }

    /// The selection's layer when it is on one.
    pub(super) fn selection_layer(&self) -> Option<u8> {
        layers::selection_layer(&self.document, &self.selection.observed.targets)
    }

    /// The selection's layer; a click shows the 16 colours.
    pub(super) fn layer_button(
        &self,
        current: Option<u8>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id("layer-button")
            .debug_selector(|| "layer-button".into())
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(px(11.))
            .text_color(rgb(palette().text_muted))
            .cursor_pointer()
            .when_some(current, |el, layer| el.child(swatch(layer)))
            .child(match current {
                Some(layer) => format!("{} ▾", tr_name(&self.document.layer_title(layer))),
                None => tr("Layer ▾").into(),
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.layer_menu_open = !this.layer_menu_open;
                cx.notify();
            }))
    }

    /// Studio's Move to: the 16 layer colours, the selection's own marked.
    pub(super) fn layer_picker(&self, current: Option<u8>, cx: &mut Context<Self>) -> Div {
        let mut grid = div().flex().flex_wrap().gap(px(3.));
        for layer in 1..=LAYER_COUNT {
            let id = format!("layer-pick-{layer}");
            grid = grid.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .p(px(2.))
                    .border_1()
                    .border_color(rgb(if current == Some(layer) {
                        palette().text
                    } else {
                        palette().panel
                    }))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .child(swatch(layer))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layer_menu_open = false;
                        if this.text_creating() || this.selection.observed.targets.is_empty() {
                            this.new_shapes.layer = Some(layer);
                        } else {
                            this.pick_layer(layer);
                        }
                        cx.notify();
                    })),
            );
        }
        div().px(px(16.)).py(px(6.)).child(grid)
    }

    /// Select a layer, so the settings panel edits it.
    pub(super) fn select_layer(&mut self, layer: u8) {
        let targets = layers::layer_targets(&self.document, layer);
        self.properties_tabs.show_layer();
        self.select_from_tree(targets);
    }

    /// The layer whose objects are exactly the selection.
    pub(super) fn selected_layer(&self) -> Option<u8> {
        layers::selected_layer(&self.document, &self.selection.observed.targets)
    }

    /// The title above the tree, with "+ New layer".
    pub(super) fn layers_title(&self, cx: &mut Context<Self>) -> Div {
        let view = layers::view(&self.document, &self.selection.observed.targets);
        let (free, can_add) = (view.free, view.can_add);
        div()
            .h(px(30.))
            .px(px(8.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .child(tr("Layers"))
            .child(
                div()
                    .id("layer-add")
                    .debug_selector(|| "layer-add".into())
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .text_size(px(11.))
                    .text_color(rgb(if can_add {
                        palette().accent
                    } else {
                        palette().text_muted
                    }))
                    .when(can_add, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(rgb(palette().accent_soft)))
                    })
                    .child(tr("+ New layer"))
                    .on_hover(Studio::hint(
                        if free.is_none() {
                            "All 16 layer colours are in use"
                        } else if can_add {
                            "Put the selection on a new layer"
                        } else {
                            "Select objects to put them on a new layer"
                        },
                        cx,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(layer) = free.filter(|_| can_add) {
                            this.pick_layer(layer);
                        }
                        cx.notify();
                    })),
            )
    }

    /// A layer of the tree, in the order the job runs them. A click selects
    /// its objects, so the settings panel edits the layer.
    pub(super) fn layer_tree_row(
        &self,
        line: Stateful<Div>,
        row: &layers::LayerRow,
        listed: &tree::Row,
        hidden: Hidden,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let layer = row.layer;
        let work = objects_ui::Work {
            tool: row.tool,
            operation: row.operation,
        };
        let muted = !row.output || hidden == Hidden::All;
        let title = self.layer_row_input(layer, cx).unwrap_or_else(|| {
            div()
                .truncate()
                .text_color(rgb(if muted {
                    palette().text_muted
                } else {
                    palette().text
                }))
                .child(tr_name(&row.title))
        });
        let id = format!("layer-row-{layer}");
        let name = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .flex_1()
            .min_w(px(24.))
            .h_full()
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .child(title)
            .child(row_count(listed.leaves.len()))
            .on_hover(Studio::hint(
                "Select this layer's objects to edit its settings · Double-click to rename",
                cx,
            ))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.start_layer_rename(layer, window, cx);
                } else {
                    let row = Key::Section(Section::Layer(layer));
                    this.select_object_row(row, event.modifiers());
                }
                cx.notify();
            }));
        line.child(swatch(layer))
            .child(self.work_badge(&format!("layer-{layer}"), work, cx))
            .child(name)
            // Run order arrows appear on the selected layer only.
            .when(row.selected, |line| {
                line.child(self.run_order_arrow("up", layer, "▲", row.up, cx))
                    .child(self.run_order_arrow("down", layer, "▼", row.down, cx))
            })
    }

    /// Moves a layer to `position` in the run order, if it can go there.
    fn run_order_arrow(
        &self,
        way: &str,
        layer: u8,
        label: &'static str,
        position: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("layer-{way}-{layer}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .w(px(14.))
            .flex_shrink_0()
            .text_size(px(9.))
            .text_color(rgb(palette().text_muted))
            .when(position.is_none(), |el| el.opacity(0.))
            .when(position.is_some(), |el| {
                el.cursor_pointer()
                    .hover(|s| s.text_color(rgb(palette().text)))
            })
            .child(tr(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(position) = position {
                    this.layer_command("move_layer", json!({"layer":layer,"position":position}));
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// Whether the layer goes out with the job.
    pub(super) fn layer_output_switch(
        &self,
        layer: u8,
        output: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        object_tree_ui::row_switch(format!("layer-output-{layer}"))
            .child(object_tree_ui::mini_switch(output, false))
            .on_hover(Studio::hint("Output: include this layer in processing", cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit_layer(json!({"layer":layer,"output":!output}));
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// The settings of one of a layer's operations, under its row, and whether
    /// the layer is hidden.
    pub(super) fn layer_settings_line(
        &self,
        line: Stateful<Div>,
        key: Key,
        then: Option<objects_ui::Work>,
        text: String,
        output: bool,
        hidden: Hidden,
    ) -> Stateful<Div> {
        let Key::Settings(layer, operation) = key else {
            return line;
        };
        let tool = self.document.layer_tool(layer);
        let gone = match hidden {
            Hidden::None => None,
            Hidden::Some(n) => Some(t!("{n} hidden", n = n)),
            Hidden::All => Some(tr("Hidden, not processed").to_owned()),
        };
        line.debug_selector(move || format!("layer-row-{layer}-operation-{}", operation + 1))
            .pl(px(34.))
            .text_size(px(10.))
            .text_color(rgb(palette().text_muted))
            .when(!output, |line| line.opacity(0.5))
            .when_some(then, |line, work| {
                line.child(tr("then"))
                    .child(object_tree_ui::operation_badge(work.tool, work.operation))
            })
            // The laser is what a layer has unless another is named.
            .when(!tool.is_laser(), |line| {
                line.child(
                    div()
                        .debug_selector(move || format!("layer-tool-name-{layer}"))
                        .flex_shrink_0()
                        .text_color(rgb(palette().text))
                        .child(tr(tool.short_label())),
                )
            })
            .when(hidden != Hidden::All, |line| {
                line.child(div().min_w_0().truncate().child(tr(text)))
            })
            .when_some(gone, |line, text| {
                line.child(
                    div()
                        .debug_selector(move || format!("layer-hidden-{layer}"))
                        .flex_shrink_0()
                        .text_color(rgb(palette().danger))
                        .child(text),
                )
            })
    }
}
