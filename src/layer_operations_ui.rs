//! Several operations on one layer: the list in the Layer tab, with each
//! operation's place, Output switch and main settings. The rest of the tab
//! edits the first operation in full; the others have their power, speed,
//! passes and line density here.
use super::*;
use lasercraft::layer_operations::MAX_OPERATIONS;
use lasercraft::material_context::VectorAssignment;
use lasercraft_ui_model::layers::OperationRow;

const FIELDS: [&str; 4] = ["Power (%)", "Speed (mm/s)", "Passes", "Lines per cm"];

/// The fields of the operation being edited.
#[derive(Default)]
pub(super) struct LayerOperations {
    editor: Option<Editor>,
}
struct Editor {
    layer: u8,
    number: usize,
    inputs: [Entity<InputState>; 4],
    shown: [String; 4],
    _subscriptions: [Subscription; 4],
}

impl LayerOperations {
    pub fn inputs(&self) -> impl Iterator<Item = &Entity<InputState>> {
        self.editor.iter().flat_map(|editor| &editor.inputs)
    }
}

/// Power, speed, passes and, for Engrave, lines per cm.
fn values(settings: &VectorAssignment) -> [String; 4] {
    let line = |s: &lasercraft::model::ProcessSettings| {
        [
            s.power_percent.to_string(),
            s.speed_mm_s.to_string(),
            s.passes.to_string(),
            String::new(),
        ]
    };
    match settings.active_operation {
        VectorOperation::Cut => line(&settings.cut.settings),
        VectorOperation::Fill => {
            let s = &settings.fill.settings;
            [
                s.power_percent.to_string(),
                s.speed_mm_s.to_string(),
                s.passes.to_string(),
                s.density_lines_per_cm.to_string(),
            ]
        }
        VectorOperation::Score | VectorOperation::Info => line(&settings.score.settings),
    }
}

impl Studio {
    fn later_operation(&self, layer: u8, number: usize) -> Option<VectorAssignment> {
        let entry = self.document.layer(layer)?;
        (entry.more.get(number.checked_sub(2)?)).map(|operation| operation.settings.clone())
    }

    /// Opens or closes the fields of a later operation.
    fn toggle_operation_editor(
        &mut self,
        layer: u8,
        number: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = (self.layer_operations.editor.as_ref())
            .is_some_and(|editor| (editor.layer, editor.number) == (layer, number));
        self.layer_operations.editor = None;
        let Some(settings) = self.later_operation(layer, number).filter(|_| !same) else {
            return;
        };
        let shown = values(&settings);
        let inputs = shown.clone().map(|value| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(value, window, cx);
                state
            })
        });
        let _subscriptions = std::array::from_fn(|field| {
            cx.subscribe_in(
                &inputs[field],
                window,
                move |this: &mut Studio, _, event, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.commit_operation_field(field, cx);
                        cx.notify();
                    }
                },
            )
        });
        self.layer_operations.editor = Some(Editor {
            layer,
            number,
            inputs,
            shown,
            _subscriptions,
        });
    }

    /// Sends a field that changed; one that isn't a number stays, with the reason.
    fn commit_operation_field(&mut self, field: usize, cx: &mut Context<Self>) {
        let Some(editor) = self.layer_operations.editor.as_mut() else {
            return;
        };
        let text = editor.inputs[field].read(cx).value().trim().to_owned();
        if text == editor.shown[field] {
            return;
        }
        let whole = field >= 2;
        let value = match (text.parse::<u32>(), text.parse::<f64>()) {
            (Ok(value), _) if whole => json!(value),
            (_, Ok(value)) if !whole && value.is_finite() => json!(value),
            _ => {
                self.message = Notice::error(message!("Enter a number for {a}", a = FIELDS[field]));
                return;
            }
        };
        let (layer, number) = (editor.layer, editor.number);
        editor.shown[field] = text;
        let Some(settings) = self.later_operation(layer, number) else {
            return;
        };
        let (profile, density) = match settings.active_operation {
            VectorOperation::Cut => ("cut", ""),
            VectorOperation::Fill => ("fill", "density_lines_per_cm"),
            VectorOperation::Score | VectorOperation::Info => ("score", ""),
        };
        let name = ["power_percent", "speed_mm_s", "passes", density][field];
        self.edit_layer(json!({"layer": layer, "number": number, profile: {name: value}}));
    }

    /// Keeps the open fields on their operation, and closes them when another
    /// layer is selected or the operation is gone.
    pub(super) fn ensure_operation_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layer = self.selection_layer();
        let Some(editor) = &self.layer_operations.editor else {
            return;
        };
        let settings = self
            .later_operation(editor.layer, editor.number)
            .filter(|_| layer == Some(editor.layer));
        let Some(settings) = settings else {
            self.layer_operations.editor = None;
            return;
        };
        let now = values(&settings);
        let Some(editor) = self.layer_operations.editor.as_mut() else {
            return;
        };
        for (field, value) in now.into_iter().enumerate() {
            let input = &editor.inputs[field];
            if editor.shown[field] != value && !input.read(cx).focus_handle(cx).is_focused(window) {
                input.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
                editor.shown[field] = value;
            }
        }
    }

    fn operation_edit(&mut self, action: &'static str, arguments: serde_json::Value) {
        // Numbers move with the list, so open fields would edit another one.
        self.layer_operations.editor = None;
        self.layer_command_with(action, arguments, "Layers updated");
    }

    /// The Layer tab's list of operations.
    pub(super) fn layer_operations_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let layer = self.selection_layer()?;
        if !self.document.layer_tool(layer).is_laser() {
            return None;
        }
        let rows = lasercraft_ui_model::layers::operations(&self.document, layer);
        let info = (rows.first()).is_none_or(|row| row.operation == VectorOperation::Info);
        if info {
            return None;
        }
        let several = rows.len() > 1;
        let mut section = div()
            .debug_selector(|| "layer-operations".into())
            .px(px(16.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(11.));
        if several {
            section = section.child(tr("Operations, in the order they run"));
            let count = rows.len();
            for row in rows {
                let number = row.number;
                section = section.child(self.operation_row(layer, row, count, cx));
                if number > 1
                    && let Some(editor) = (self.layer_operations.editor.as_ref())
                        .filter(|editor| (editor.layer, editor.number) == (layer, number))
                {
                    section = section.child(self.operation_fields(editor));
                }
            }
            section = section.child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(tr("The settings below are those of operation 1. Move another one to the top for its other options. Objects with their own settings run only those.")),
            );
        }
        let count = if several {
            self.document.layer(layer)?.operation_count()
        } else {
            1
        };
        if count < MAX_OPERATIONS {
            let mut add = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(tr(if several { "Add" } else { "Then also" }));
            for (label, value) in [("Score", "score"), ("Engrave", "fill"), ("Cut", "cut")] {
                add = add.child(
                    text_options_ui::text_button(
                        format!("layer-operation-add-{value}"),
                        label,
                        false,
                    )
                    .on_hover(Studio::hint(
                        "Run this on the same objects after the layer's other operations",
                        cx,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.operation_edit(
                            "add_layer_operation",
                            json!({"layer": layer, "operation": value}),
                        );
                        cx.stop_propagation();
                        cx.notify();
                    })),
                );
            }
            section = section.child(add);
        }
        Some(section)
    }

    fn operation_row(
        &self,
        layer: u8,
        row: OperationRow,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let number = row.number;
        let output = row.output;
        let button = |id: &str, label: &'static str, shown: bool| {
            let id = format!("layer-operation-{id}-{number}");
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .w(px(14.))
                .flex_shrink_0()
                .text_color(rgb(palette().text_muted))
                .when(!shown, |el| el.opacity(0.))
                .when(shown, |el| el.cursor_pointer())
                .child(tr(label))
        };
        let shift = |to: usize| json!({"layer": layer, "number": number, "to": to});
        let (up, down) = (number > 1, number < count);
        let (before, after) = (shift(number.saturating_sub(1)), shift(number + 1));
        let id = format!("layer-operation-row-{number}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .h(px(24.))
            .flex()
            .items_center()
            .gap(px(5.))
            .when(number > 1, |el| el.cursor_pointer())
            .child(format!("{number}"))
            .child(object_tree_ui::operation_badge(
                SheetTool::Laser,
                row.operation,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!output, |el| el.text_color(rgb(palette().text_muted)))
                    .child(format!(
                        "{} · {}",
                        tr(SheetTool::Laser.operation_label(row.operation)),
                        tr_text(&row.summary)
                    )),
            )
            .child(
                button("up", "▲", up).on_click(cx.listener(move |this, _, _, cx| {
                    if up {
                        this.operation_edit("move_layer_operation", before.clone());
                    }
                    cx.stop_propagation();
                    cx.notify();
                })),
            )
            .child(
                button("down", "▼", down).on_click(cx.listener(move |this, _, _, cx| {
                    if down {
                        this.operation_edit("move_layer_operation", after.clone());
                    }
                    cx.stop_propagation();
                    cx.notify();
                })),
            )
            .child({
                let id = format!("layer-operation-output-{number}");
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .child(object_tree_ui::mini_switch(output, false))
                    .on_hover(Studio::hint(
                        "Output: include this operation in processing",
                        cx,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_layer(
                            json!({"layer": layer, "number": number, "output": !output}),
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }))
            })
            .child(
                button("remove", "✕", true)
                    .on_hover(Studio::hint("Remove this operation", cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.operation_edit(
                            "remove_layer_operation",
                            json!({"layer": layer, "number": number}),
                        );
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_operation_editor(layer, number, window, cx);
                cx.notify();
            }))
    }

    fn operation_fields(&self, editor: &Editor) -> Div {
        let engrave = !editor.shown[3].is_empty();
        let mut fields = div().flex().gap(px(6.)).pb(px(4.));
        for (field, label) in FIELDS.into_iter().enumerate() {
            if field == 3 && !engrave {
                continue;
            }
            fields = fields.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(rgb(palette().text_muted))
                            .child(tr(label)),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("layer-operation-field-{field}"))
                            .h(px(24.))
                            .px(px(4.))
                            .border_1()
                            .rounded(px(4.))
                            .border_color(rgb(palette().divider))
                            .child(Input::new(&editor.inputs[field])),
                    ),
            );
        }
        fields
    }
}
