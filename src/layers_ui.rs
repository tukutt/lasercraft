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

/// Objects of the tree held by the pointer.
#[derive(Clone)]
pub(super) struct TreeDrag {
    targets: Vec<SelectionTarget>,
    title: String,
}

impl Render for TreeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .bg(rgb(palette().raised))
            .border_1()
            .border_color(rgb(palette().accent))
            .rounded(px(4.))
            .text_size(px(12.))
            .text_color(rgb(palette().text))
            .child(self.title.clone())
    }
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
            .or_else(|| self.chosen_layer())
    }

    /// The layer chosen for what is drawn next, while nothing is selected.
    pub(super) fn chosen_layer(&self) -> Option<u8> {
        (self.new_shapes.layer)
            .filter(|_| self.selection.observed.targets.is_empty())
            .filter(|layer| self.document.layer(*layer).is_some())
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
        let panel = self.follow_selection.select_layer();
        self.bring_forward(panel);
        // What is drawn next goes on a layer without objects to select.
        if targets.is_empty() {
            self.new_shapes.layer = Some(layer);
        } else if self.new_shapes.layer != Some(layer) {
            self.new_shapes.layer = None;
        }
        self.select_from_tree(targets);
    }

    /// The layer whose objects are exactly the selection.
    pub(super) fn selected_layer(&self) -> Option<u8> {
        layers::selected_layer(&self.document, &self.selection.observed.targets)
    }

    /// The title above the tree, with "+ New layer".
    pub(super) fn layers_title(&self, cx: &mut Context<Self>) -> Div {
        let view = layers::view(&self.document, &self.selection.observed.targets);
        let free = view.free;
        let several = view.can_add;
        let add = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(11.))
                .text_color(rgb(if free.is_some() {
                    palette().accent
                } else {
                    palette().text_muted
                }))
                .when(free.is_some(), |el| {
                    el.cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .hover(|s| s.bg(rgb(palette().accent_soft)))
                })
                .child(tr(label))
        };
        let open = self.layer_add_open && several;
        div()
            .flex_shrink_0()
            .child(
                div()
                    .h(px(30.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr("Layers"))
                    .child(
                        add("layer-add", "+ New layer")
                            .on_hover(Studio::hint(
                                if free.is_none() {
                                    "All 16 layer colours are in use"
                                } else if several {
                                    "Put the selection on a new layer, or make an empty one"
                                } else {
                                    "Make an empty layer and draw on it"
                                },
                                cx,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if several {
                                    this.layer_add_open = !this.layer_add_open;
                                    // It would cover the two ways.
                                    this.hover_hint = None;
                                } else if free.is_some() {
                                    this.add_empty_layer();
                                }
                                cx.notify();
                            })),
                    ),
            )
            .when(open, |title| {
                title.child(
                    div()
                        .px(px(8.))
                        .pb(px(6.))
                        .flex()
                        .flex_col()
                        .child(
                            add("layer-add-move", "Move the selected objects to it").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.layer_add_open = false;
                                    if let Some(layer) = free {
                                        this.pick_layer(layer);
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            add("layer-add-empty", "Empty layer, leave the objects").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.layer_add_open = false;
                                    if free.is_some() {
                                        this.add_empty_layer();
                                    }
                                    cx.notify();
                                }),
                            ),
                        ),
                )
            })
    }

    /// Makes an empty layer and chooses it for what is drawn next.
    fn add_empty_layer(&mut self) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let request = CommandRequest {
            command: cmd::Command::AddLayer(cmd::AddLayerArgs {
                layer: None,
                name: None,
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, move |studio, reply| {
            studio.refresh();
            let layer = (reply.result.as_ref())
                .and_then(|result| result["layer"].as_u64())
                .and_then(|layer| u8::try_from(layer).ok());
            match layer.filter(|_| reply.ok) {
                Some(layer) => {
                    studio.select_layer(layer);
                    studio.message =
                        Notice::done("Empty layer made. What you draw next goes on it.");
                }
                None => {
                    studio.message = Notice::error(
                        (reply.error).unwrap_or_else(|| "Layer change rejected".into()),
                    );
                }
            }
        });
    }

    /// Takes an empty layer off the list.
    pub(super) fn remove_layer_button(&self, layer: u8, cx: &mut Context<Self>) -> Stateful<Div> {
        object_tree_ui::row_switch(format!("layer-remove-{layer}"))
            .text_color(rgb(palette().text_muted))
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .child("×")
            .on_hover(Studio::hint("Remove this empty layer", cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.layer_command_with(
                    "remove_layer",
                    json!({"layer":layer}),
                    "Empty layer removed",
                );
                if this.new_shapes.layer == Some(layer) {
                    this.new_shapes.layer = None;
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// Objects of the tree can be dragged onto a layer.
    pub(super) fn tree_drag(
        &self,
        line: Stateful<Div>,
        key: Key,
        kind: &tree::Kind,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if let Some(target) = key.target() {
            let selected = &self.selection.observed.targets;
            let targets = if selected.contains(&target) {
                selected.clone()
            } else {
                vec![target]
            };
            let title = match targets.as_slice() {
                [target] => tr_name(&objects_ui::title(&self.document, *target)).to_string(),
                _ => t!("{n} objects", n = targets.len()),
            };
            return line.on_drag(TreeDrag { targets, title }, |drag, _, _, cx| {
                let drag = drag.clone();
                cx.new(|_| drag)
            });
        }
        let tree::Kind::Layer(row) = kind else {
            return line;
        };
        let layer = row.layer;
        line.drag_over::<TreeDrag>(|style, _, _, _| style.bg(rgb(palette().accent_soft)))
            .on_drop(cx.listener(move |this, drag: &TreeDrag, _, cx| {
                this.layer_command_with(
                    "set_targets_layer",
                    json!({"targets":drag.targets,"layer":layer,
                        "expected_selection_epoch":this.selection.observed.epoch}),
                    "Objects moved to the layer",
                );
                cx.notify();
            }))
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
