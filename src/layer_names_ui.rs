//! Layer names: typed in the Layer tab, or in the layer list after a double
//! click, and listed in Preview and on the check screen. Also the Layer tab's
//! buttons for a colour's default settings.
use super::*;
use crate::layers_ui::swatch;

/// The name fields of the Layer tab and of a row of the layer list.
#[derive(Default)]
pub(super) struct LayerNames {
    tab: Option<NameField>,
    row: Option<NameField>,
    focus_row: bool,
}

impl LayerNames {
    pub fn inputs(&self) -> impl Iterator<Item = &Entity<InputState>> {
        self.tab.iter().chain(&self.row).map(|field| &field.input)
    }
}

struct NameField {
    input: Entity<InputState>,
    /// The layer it is for and the name it last showed.
    shown: Option<(u8, String)>,
    _subscription: Subscription,
}

impl NameField {
    fn new(
        layer: Option<u8>,
        in_list: bool,
        window: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Layer name")));
        let _subscription = cx.subscribe_in(
            &input,
            window,
            move |this: &mut Studio, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let names = &mut this.layer_names;
                    // The list's field closes once done with.
                    let edit = if in_list {
                        names.row.take().and_then(|mut row| row.take_edit(cx))
                    } else {
                        names.tab.as_mut().and_then(|tab| tab.take_edit(cx))
                    };
                    this.rename_layer(edit);
                    if in_list
                        && matches!(event, InputEvent::PressEnter { .. })
                        && let Some(focus) = this.drawing_focus.as_ref()
                    {
                        focus.focus(window, cx);
                    }
                    cx.notify();
                }
            },
        );
        Self {
            input,
            shown: layer.map(|layer| (layer, String::new())),
            _subscription,
        }
    }

    /// The typed name when it is not the one shown, once.
    fn take_edit(&mut self, cx: &App) -> Option<(u8, String)> {
        let (layer, shown) = self.shown.as_mut()?;
        let text = self.input.read(cx).value().trim().to_owned();
        (text != *shown).then(|| {
            shown.clone_from(&text);
            (*layer, text)
        })
    }

    fn show(&mut self, to: Option<(u8, String)>, window: &mut Window, cx: &mut Context<Studio>) {
        if self.shown != to {
            let text = to
                .as_ref()
                .map_or_else(String::new, |(_, name)| name.clone());
            self.input
                .update(cx, |state, cx| state.set_value(text, window, cx));
            self.shown = to;
        }
    }
}

impl Studio {
    fn layer_name(&self, layer: u8) -> String {
        self.document
            .layer(layer)
            .and_then(|entry| entry.name.clone())
            .unwrap_or_default()
    }

    fn rename_layer(&mut self, edit: Option<(u8, String)>) {
        if let Some((layer, name)) = edit
            && name != self.layer_name(layer)
        {
            self.edit_layer(json!({"layer": layer, "name": name}));
        }
    }

    /// Keeps the Layer tab's field on the selection's layer.
    pub(super) fn ensure_layer_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_layer_row(window, cx);
        let to = self
            .selection_layer()
            .map(|layer| (layer, self.layer_name(layer)));
        let mut field = self
            .layer_names
            .tab
            .take()
            .unwrap_or_else(|| NameField::new(None, false, window, cx));
        let leaving =
            field.shown.as_ref().map(|(layer, _)| *layer) != to.as_ref().map(|(layer, _)| *layer);
        if leaving {
            // A name being typed belongs to the layer it was typed for.
            let edit = field.take_edit(cx);
            field.show(to, window, cx);
            self.layer_names.tab = Some(field);
            self.rename_layer(edit);
            return;
        }
        if !field.input.read(cx).focus_handle(cx).is_focused(window) {
            field.show(to, window, cx);
        }
        self.layer_names.tab = Some(field);
    }

    /// Opens a row of the layer list for a new name.
    pub(super) fn start_layer_rename(
        &mut self,
        layer: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut field = NameField::new(Some(layer), true, window, cx);
        field.show(Some((layer, self.layer_name(layer))), window, cx);
        self.layer_names.row = Some(field);
        self.layer_names.focus_row = true;
    }

    /// Focuses a name just opened, once it is drawn.
    fn focus_layer_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.layer_names.focus_row)
            && let Some(row) = &self.layer_names.row
        {
            row.input.update(cx, |state, cx| {
                state.select_all(window, cx);
                state.focus(window, cx);
            });
        }
    }

    /// Drops what is being typed and gives the keyboard back to the canvas.
    fn cancel_layer_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layer_names = LayerNames::default();
        if let Some(focus) = self.drawing_focus.as_ref() {
            focus.focus(window, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn layer_name_input(&self, id: &'static str, field: &NameField, cx: &mut Context<Self>) -> Div {
        let focus = field.input.clone();
        div()
            .debug_selector(move || id.into())
            .flex_1()
            .min_w_0()
            .h(px(24.))
            .px(px(4.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(palette().divider))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    focus.update(cx, |state, cx| state.focus(window, cx));
                    cx.stop_propagation();
                }),
            )
            .capture_action::<InputEscape>(
                cx.listener(|this, _, window, cx| this.cancel_layer_rename(window, cx)),
            )
            .child(Input::new(&field.input))
    }

    /// The name field of a row of the layer list while it is renamed.
    pub(super) fn layer_row_input(&self, layer: u8, cx: &mut Context<Self>) -> Option<Div> {
        let field = self.layer_names.row.as_ref()?;
        (field.shown.as_ref()?.0 == layer)
            .then(|| self.layer_name_input("layer-row-name", field, cx))
    }

    /// The Layer tab's Name row.
    pub(super) fn layer_name_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.selection_layer()?;
        let field = self.layer_names.tab.as_ref()?;
        Some(
            div()
                .px(px(16.))
                .pb(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(11.))
                .child(tr("Name"))
                .child(self.layer_name_input("layer-name", field, cx)),
        )
    }

    /// The colour's saved default: save the layer's settings as it, take it
    /// back, or forget it.
    pub(super) fn layer_default_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let layer = self.selection_layer()?;
        let editor = self.handle.editor();
        let saved = editor.layer_defaults.contains(&layer);
        let module = editor.laser_module.code();
        let mut button = |id, label, hint, action: &'static str, done| {
            text_options_ui::text_button(id, label, false)
                .on_hover(Studio::hint(hint, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.layer_command_with(action, json!({ "layer": layer }), done);
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        Some(
            div()
                .px(px(16.))
                .pb(px(8.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .text_size(px(11.))
                .child(button(
                    "layer-default-save",
                    "Use for this colour",
                    "New projects start this colour with these settings, on this laser module",
                    "save_layer_default",
                    "Saved as this colour's default",
                ))
                .child(button(
                    "layer-default-reset",
                    "Reset to default",
                    "Take the colour's saved settings again, or the app's own if none are saved",
                    "reset_layer",
                    "Layer reset to its default",
                ))
                .when(saved, |row| {
                    row.child(button(
                        "layer-default-clear",
                        "Forget default",
                        "Remove the settings saved for this colour on this laser module",
                        "clear_layer_default",
                        "This colour has no saved default now",
                    ))
                    .child(
                        div()
                            .debug_selector(|| "layer-default-saved".into())
                            .text_color(rgb(palette().text_muted))
                            .child(t!(
                                "Default saved for the {module} W laser",
                                module = module
                            )),
                    )
                }),
        )
    }

    /// The layers the job runs, by name, each with its operation and main
    /// settings.
    pub(super) fn job_layers(&self, id: &'static str) -> Option<Div> {
        let rows = lasercraft_ui_model::layers::job_rows(&self.document);
        if rows.is_empty() {
            return None;
        }
        let mut list = div()
            .debug_selector(move || id.into())
            .flex()
            .flex_wrap()
            .gap_x(px(18.))
            .gap_y(px(4.))
            .text_size(px(12.));
        for row in rows {
            let layer = row.layer;
            list = list.child(
                div()
                    .debug_selector(move || format!("{id}-{layer}"))
                    .max_w_full()
                    .flex()
                    // The settings go under a name they have no room beside.
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(6.))
                    .child(swatch(layer))
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(110.))
                            .truncate()
                            .child(tr_name(&row.title)),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .text_color(rgb(palette().text_muted))
                            .child(if row.operations.is_empty() {
                                format!(
                                    "{} · {}",
                                    tr(self.document.tool.operation_label(row.operation)),
                                    tr_text(&row.summary)
                                )
                            } else {
                                // What goes out, in the order it runs.
                                (row.operations.iter())
                                    .filter(|operation| operation.output)
                                    .map(|operation| {
                                        let label =
                                            self.document.tool.operation_label(operation.operation);
                                        format!("{} · {}", tr(label), tr_text(&operation.summary))
                                    })
                                    .collect::<Vec<_>>()
                                    .join(tr(", then "))
                            }),
                    ),
            );
        }
        Some(list)
    }
}
