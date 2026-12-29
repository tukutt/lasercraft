//! The transform dialog and inline fields, resize, duplicate, text conversion and the path preview.
use super::*;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::handles::ResizeAnchor;

impl Studio {
    #[cfg(test)]
    pub(super) fn open_transform(&mut self) {
        if self.transform_draft.is_some() {
            self.message = Notice::info("Apply a field or Cancel the open numeric editor");
            return;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        match TransformDraft::new(&self.document, self.selection.observed.clone()) {
            Ok(draft) => {
                self.transform_draft = Some(draft);
                self.message.clear();
            }
            Err(error) => self.message = Notice::error(error),
        }
    }
    pub(super) fn cancel_transform(&mut self) {
        self.transform_edit_generation = self.transform_edit_generation.wrapping_add(1);
        self.transform_draft = None;
        self.pending_transform = None;
        if let Some(queued) = self.queued_transform.take() {
            queued.reply.cancel();
        }
        self.message = Notice::done("Numeric draft cancelled; accepted geometry unchanged");
    }
    pub(super) fn apply_transform(&mut self, field: usize) {
        if let Err(error) = self.apply_transform_request(field) {
            self.transform_error(error);
        }
    }
    pub(super) fn transform_error(&mut self, error: String) {
        if let Some(draft) = self.transform_draft.as_mut() {
            draft.error = Some(error.clone());
        }
        self.message = Notice::error(error);
    }
    pub(super) fn apply_transform_request(&mut self, field: usize) -> Result<(), String> {
        if self.queued_transform.is_some() {
            return Ok(());
        }
        if self.pending_transform.is_some() {
            return Err("Wait for accepted transform reconciliation".into());
        }
        if let Some(reason) = self.selection_activity_blocker(true) {
            return Err(reason.into());
        }
        let draft = self
            .transform_draft
            .as_ref()
            .ok_or("Select an object to edit its position or size")?;
        if draft.origin != self.selection.observed {
            return Err("Design or selection changed; Cancel this value change".into());
        }
        if matches!(field, 2 | 3)
            && draft.origin.targets.len() == 1
            && self
                .document
                .shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Line { id, .. } if *id == self.selected))
            && self.geometry.outlines.iter().any(|outline| {
                outline.id == self.selected
                    && (if field == 2 {
                        outline.bounds.2
                    } else {
                        outline.bounds.3
                    }) == 0.0
            })
        {
            return Err(
                "Cannot expand a flat Line axis: edit its endpoints to choose a direction".into(),
            );
        }
        if !draft.field_pending(field) {
            return Ok(());
        }
        let (action, args) = draft.request(field, self.transform_aspect)?;
        let request = CommandRequest {
            command: cmd::Command::parse(action, args).map_err(|error| error.message)?,
            expected_document_id: Some(draft.origin.document_id.clone()),
            expected_revision: Some(draft.origin.revision),
            discard_document_id: None,
        };
        self.queued_transform = Some(TransformCommand {
            field,
            generation: self.transform_edit_generation,
            reply: self.handle.submit(request),
        });
        self.message = Notice::progress("Applying geometry…");
        self.poll_transform_reply();
        Ok(())
    }
    /// Applies the queued numeric transform's reply once the engine has one.
    pub(super) fn poll_transform_reply(&mut self) -> bool {
        let Some(mut queued) = self.queued_transform.take() else {
            return false;
        };
        let Some(reply) = queued.reply.try_take() else {
            self.queued_transform = Some(queued);
            return false;
        };
        match reply {
            Some(reply) if queued.generation == self.transform_edit_generation => {
                if let Err(error) = self.finish_transform(queued.field, reply) {
                    self.transform_error(error);
                }
            }
            _ => {
                self.refresh();
            }
        }
        true
    }
    pub(super) fn finish_transform(
        &mut self,
        field: usize,
        reply: LiveReply,
    ) -> Result<(), String> {
        if !reply.ok {
            let error = reply
                .error
                .unwrap_or_else(|| "Numeric transform refused".into());
            self.refresh();
            return Err(error);
        }
        let accepted = Observed::reply(&reply)
            .ok_or("Accepted transform did not include exact editor state")?;
        self.pending_transform = Some((accepted, field));
        self.refresh();
        if let Some(error) = self
            .transform_draft
            .as_ref()
            .and_then(|draft| draft.error.clone())
        {
            return Err(error);
        }
        self.message = Notice::done("Geometry updated");
        Ok(())
    }
    pub(super) fn commit_inline_transform(
        &mut self,
        field: usize,
        origin: &Observed,
        generation: u64,
    ) {
        if self.transform_edit_generation != generation
            || self
                .transform_draft
                .as_ref()
                .is_none_or(|draft| draft.origin != *origin || !draft.field_pending(field))
        {
            return;
        }
        self.apply_transform(field);
    }
    pub(super) fn ensure_transform_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stale_clean = self.transform_draft.as_ref().is_none_or(|draft| {
            !draft.pending()
                && (draft.origin != self.selection.observed
                    || draft.units != self.display_units
                    || draft.reference != self.transform_reference)
        });
        if stale_clean && self.pending_transform.is_none() {
            self.transform_edit_generation = self.transform_edit_generation.wrapping_add(1);
            self.transform_draft = if self.text_creation.active {
                None
            } else {
                TransformDraft::with_units(
                    &self.document,
                    self.selection.observed.clone(),
                    self.display_units,
                    self.transform_reference,
                )
                .ok()
            };
        }
        if self.transform_inputs.is_none() {
            let inputs = std::array::from_fn(|field| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx).validate(|text, _| accept_native_draft(text))
                });
                self.transform_subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this: &mut Studio, input, event, window, cx| {
                        match event {
                            InputEvent::Focus => this.transform_focused = Some(field),
                            InputEvent::Blur if this.transform_focused == Some(field) => {
                                this.transform_focused = None
                            }
                            _ => {}
                        }
                        cx.notify();
                        if this.scene != Scene::Editor
                            || this.pending_transform.is_some()
                            || this.text_creation.active
                        {
                            return;
                        }
                        match event {
                            // A drag's live readout is not a typed draft.
                            InputEvent::Change if this.canvas_gesture.is_some() => {}
                            InputEvent::Change => {
                                // Enter reports a change after it applied the
                                // field, with the text it already had.
                                let text = input.read(cx).value().to_string();
                                if this.transform_typed[field] == text {
                                    return;
                                }
                                this.transform_typed[field].clone_from(&text);
                                this.cancel_clipboard();
                                if let Some(draft) = this.transform_draft.as_mut()
                                    && draft.origin == this.selection.observed
                                    && draft.replace(field, &text)
                                {
                                    this.transform_edit_generation =
                                        this.transform_edit_generation.wrapping_add(1);
                                }
                            }
                            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                                if let Some(draft) = this.transform_draft.as_ref() {
                                    let origin = draft.origin.clone();
                                    let generation = this.transform_edit_generation;
                                    if matches!(event, InputEvent::Blur) {
                                        cx.defer_in(window, move |this, _, cx| {
                                            this.commit_inline_transform(
                                                field, &origin, generation,
                                            );
                                            cx.notify();
                                        });
                                    } else {
                                        this.commit_inline_transform(field, &origin, generation);
                                    }
                                }
                            }
                            _ => {}
                        }
                        cx.notify();
                    },
                ));
                input
            });
            self.transform_inputs = Some(inputs);
        }
        let disabled = self.text_creation.active
            || self
                .transform_draft
                .as_ref()
                .is_none_or(|draft| draft.origin != self.selection.observed)
            || self.selection_activity_blocker(true).is_some()
            || self.pending_transform.is_some();
        for (field, input) in self.transform_inputs.as_ref().unwrap().iter().enumerate() {
            let value = self.inline_transform_value(field);
            if input.read(cx).value().as_ref() != value {
                self.transform_typed[field].clone_from(&value);
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            let placeholder = self.inline_transform_placeholder();
            if input.read(cx).presentation().placeholder().as_ref() != placeholder {
                input.update(cx, |state, cx| {
                    state.set_placeholder(placeholder, window, cx)
                });
            }
            input.update(cx, |state, cx| state.set_disabled(disabled, cx));
        }
    }
    pub(super) fn inline_transform_value(&self, field: usize) -> String {
        if self.text_creation.active {
            String::new()
        } else if let Some(drag) = self.canvas_gesture.as_ref().filter(|drag| drag.moved()) {
            // Live readout while a handle or the selection is dragged.
            let b = drag.preview();
            let at = self.transform_reference.anchor.point(b);
            match (field, drag.angle()) {
                (5.., _) => "0".into(),
                (4, Some(angle)) => transform_ui::format_angle(angle),
                (4, None) => self
                    .transform_draft
                    .as_ref()
                    .map_or_else(String::new, |draft| draft.values[4].clone()),
                _ => self
                    .display_units
                    .format_length([at.x, at.y, b.width, b.height][field]),
            }
        } else {
            self.transform_draft
                .as_ref()
                .map_or_else(String::new, |draft| draft.values[field].clone())
        }
    }
    pub(super) fn inline_transform_placeholder(&self) -> &'static str {
        if self.text_creation.active || self.transform_draft.is_none() {
            "—"
        } else {
            ""
        }
    }
    /// Keeps width and height in proportion while either is typed.
    fn aspect_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("transform-aspect")
            .debug_selector(|| "transform-aspect".into())
            .flex_shrink_0()
            .focusable()
            .tab_stop(true)
            .w(px(26.))
            .h(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgba(0x00000000))
            .focus_visible(|style| style.border_color(rgb(palette().accent)))
            .on_hover(Studio::hint(
                if self.transform_aspect {
                    "Unlock aspect ratio"
                } else {
                    "Lock aspect ratio"
                },
                cx,
            ))
            .bg(rgb(if self.transform_aspect {
                palette().accent_soft
            } else {
                palette().panel
            }))
            .child(icon(
                if self.transform_aspect {
                    Icon::Lock
                } else {
                    Icon::Unlock
                },
                if self.text_creation.active {
                    palette().text_muted
                } else {
                    palette().text
                },
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.text_creation.active && this.pending_transform.is_none() {
                    this.transform_aspect = !this.transform_aspect;
                }
                cx.notify();
            }))
    }

    fn transform_units(&self) -> &'static str {
        self.transform_draft
            .as_ref()
            .map_or(self.display_units, |draft| draft.units)
            .label()
    }

    /// X, Y, W and H on one row, for the toolbar while Properties is closed.
    pub(super) fn geometry_row(&self, cx: &mut Context<Self>) -> Div {
        div()
            .debug_selector(|| "toolbar-geometry".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(self.inline_transform_input(0, cx))
            .child(self.inline_transform_input(1, cx))
            .child(self.inline_transform_input(2, cx))
            .child(self.aspect_button(cx))
            .child(self.inline_transform_input(3, cx))
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(self.transform_units()),
            )
    }

    /// X, Y, W, H and angle of the selection, with the points they refer to.
    pub(super) fn transform_fields(&self, cx: &mut Context<Self>) -> Div {
        let units = self.transform_units();
        let row = || div().flex().items_center().gap(px(6.));
        div()
            .px(px(16.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                row().child(self.anchor_picker(false, cx)).child(
                    div()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            row()
                                .child(self.inline_transform_input(0, cx))
                                .child(
                                    div()
                                        .w(px(26.))
                                        .flex_shrink_0()
                                        .text_center()
                                        .text_color(rgb(palette().text_muted))
                                        .child(units),
                                )
                                .child(self.inline_transform_input(1, cx)),
                        )
                        .child(
                            row()
                                .child(self.inline_transform_input(2, cx))
                                .child(self.aspect_button(cx))
                                .child(self.inline_transform_input(3, cx)),
                        ),
                ),
            )
            .child(
                row().child(self.anchor_picker(true, cx)).child(
                    div()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            row().child(self.inline_transform_input(4, cx)).child(
                                div()
                                    .text_color(rgb(palette().text_muted))
                                    .child(tr("Rotation centre")),
                            ),
                        )
                        .child(
                            row()
                                .child(self.inline_transform_input(5, cx))
                                .child(
                                    div()
                                        .w(px(26.))
                                        .flex_shrink_0()
                                        .text_center()
                                        .text_color(rgb(palette().text_muted))
                                        .whitespace_nowrap()
                                        .child(tr("Skew")),
                                )
                                .child(self.inline_transform_input(6, cx)),
                        ),
                ),
            )
    }
    /// Nine dots for a point of the selection box: what rotation turns
    /// around (`pivot`), or what X and Y refer to and sizes change from.
    fn anchor_picker(&self, pivot: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, hint, current) = if pivot {
            (
                "rotation-pivot",
                "Point rotation turns around · Arrow keys to move it",
                self.transform_reference.pivot,
            )
        } else {
            (
                "transform-anchor",
                "Point X and Y refer to; sizes change from it · Arrow keys to move it",
                self.transform_reference.anchor,
            )
        };
        let mut grid = div()
            .id(name)
            .debug_selector(move || name.into())
            .focusable()
            .tab_stop(true)
            .w(px(50.))
            .h(px(50.))
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(palette().divider))
            .focus_visible(|style| style.border_color(rgb(palette().accent)))
            .on_hover(Studio::hint(hint, cx))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let (x, y) = match event.keystroke.key.as_str() {
                    "left" => (-1, 0),
                    "right" => (1, 0),
                    "up" => (0, -1),
                    "down" => (0, 1),
                    _ => return,
                };
                let (column, row) = this.reference_point(pivot).sides();
                *this.reference_point(pivot) = ResizeAnchor::at((column + x, row + y));
                cx.stop_propagation();
                cx.notify();
            }));
        for (index, anchor) in ResizeAnchor::ALL.into_iter().enumerate() {
            let id = format!("{name}-{index}");
            grid = grid.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .w(px(16.))
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(if anchor == current { 8. } else { 5. }))
                            .rounded_full()
                            .bg(rgb(if anchor == current {
                                palette().accent
                            } else {
                                palette().border
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        *this.reference_point(pivot) = anchor;
                        cx.notify();
                    })),
            );
        }
        grid
    }
    fn reference_point(&mut self, pivot: bool) -> &mut ResizeAnchor {
        if pivot {
            &mut self.transform_reference.pivot
        } else {
            &mut self.transform_reference.anchor
        }
    }
    /// The pending or refused numeric edit, with Cancel.
    pub(super) fn transform_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let draft = self.transform_draft.as_ref()?;
        if !draft.pending() && draft.error.is_none() {
            return None;
        }
        let notice = tr_text(
            draft
                .error
                .as_deref()
                .unwrap_or("Enter to apply · Escape to cancel"),
        );
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(10.))
                .child(
                    div()
                        .debug_selector(|| "transform-notice".into())
                        .min_w(px(0.))
                        .text_color(rgb(palette().danger))
                        .child(notice),
                )
                .child(
                    div()
                        .id("transform-cancel")
                        .debug_selector(|| "transform-cancel".into())
                        .flex_shrink_0()
                        .cursor_pointer()
                        .text_color(rgb(palette().accent))
                        .child(tr("Cancel"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_transform();
                            if let Some(focus) = this.drawing_focus.as_ref() {
                                focus.focus(window, cx);
                            }
                            cx.notify();
                        })),
                ),
        )
    }
    pub(super) fn inline_transform_input(
        &self,
        field: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let input = self
            .transform_inputs
            .as_ref()
            .expect("inline transform inputs")[field]
            .clone();
        let invalid = self.transform_draft.as_ref().is_some_and(|draft| {
            draft.field_pending(field) && draft.request(field, self.transform_aspect).is_err()
        });
        let focus_input = input.clone();
        let (width, height) = (self.document.width_mm, self.document.height_mm);
        let step = match field {
            0 => NumberStep::length(self.display_units, 0., width),
            1 => NumberStep::length(self.display_units, 0., height),
            2 => NumberStep::length(self.display_units, 0.1, width),
            3 => NumberStep::length(self.display_units, 0.1, height),
            4 => NumberStep::number(-360., 360.),
            _ => NumberStep::number(-80., 80.),
        };
        let paste_input = input.clone();
        div()
            .id(SharedString::from(format!("transform-input-{field}")))
            .debug_selector(move || format!("transform-input-{field}"))
            // Narrower in a narrow panel, such as the compact layout's.
            .w(px(78.))
            .min_w(px(50.))
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(3.))
            .px(px(4.))
            .rounded(px(4.))
            .border_1()
            .border_color(if invalid {
                rgb(palette().danger)
            } else if self.transform_focused == Some(field) {
                rgb(palette().success)
            } else {
                rgb(palette().divider)
            })
            .when(!invalid && self.transform_focused != Some(field), |el| {
                el.hover(|style| style.bg(rgb(palette().window)))
            })
            .cursor_text()
            .on_hover(Studio::hint(
                match field {
                    5 => "Leans the top to the right, below 0 to the left · Added to the shape as it is",
                    6 => "Lowers the right side, below 0 raises it · Added to the shape as it is",
                    _ => "Geometry · Enter or leave field to apply · Escape to cancel",
                },
                cx,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    focus_input.update(cx, |state, cx| state.focus(window, cx));
                }),
            )
            .capture_action::<InputEscape>(cx.listener(|this, _, window, cx| {
                // Preview opens without taking focus from a geometry field:
                // the first Escape still closes Preview, as from the canvas.
                if this.scene == Scene::Preview {
                    this.close_preview();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.templates_open {
                    this.templates_open = false;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                this.cancel_transform();
                if let Some(focus) = this.drawing_focus.as_ref() {
                    focus.focus(window, cx);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_action::<Paste>(cx.listener(move |this, _, window, cx| {
                if !this.text_creation.active
                    && this.selection_activity_blocker(true).is_none()
                    && this.pending_transform.is_none()
                    && this
                        .transform_draft
                        .as_ref()
                        .is_some_and(|draft| draft.origin == this.selection.observed)
                    && let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text())
                    && accept_raw_paste(&raw)
                {
                    paste_input.update(cx, |state, cx| state.replace(raw, window, cx));
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w(px(11.))
                    .text_color(rgb(palette().text_muted))
                    .child(tr_in("size", ["X", "Y", "W", "H", "°", "X", "Y"][field])),
            )
            .child(stepped_input(
                format!("transform-step-{field}"),
                &input,
                step,
                cx,
            ))
    }
    #[cfg(test)]
    pub(super) fn resize_selected(&mut self, axis: &'static str, delta_mm: f64) {
        if self.selection.observed.targets.len() > 1 {
            self.message = Notice::info("Select one outline to edit settings");
            return;
        }
        if self.scene != Scene::Editor {
            return;
        }
        if self.editor_settings_pending() {
            self.message = Notice::info("Apply or resolve pending settings before resizing");
            return;
        }
        let Some(bounds) = self
            .geometry
            .outlines
            .iter()
            .find(|outline| outline.id == self.selected)
            .map(|outline| outline.bounds)
        else {
            return;
        };
        let value = if axis == "width" { bounds.2 } else { bounds.3 };
        if value == 0.0
            && self
                .document
                .shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Line { id, .. } if *id == self.selected))
        {
            self.message = Notice::error(message!(
                "Cannot expand a flat Line {axis}: edit its endpoints to choose a direction",
                axis = axis
            ));
            return;
        }
        self.dispatch_edit("resize_target", json!({"target":{"kind":"shape","id":self.selected},"axis":axis,"value":value + delta_mm,"lock_aspect":false}));
    }
    pub(super) fn duplicate_selected(&mut self) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.composition_enabled(CompositionAction::Duplicate) {
            self.message = Notice::info("Select artwork to duplicate");
            return;
        }
        self.dispatch_selection(
            "duplicate_targets",
            json!({"targets":self.selection.observed.targets,"expected_selection_epoch":self.selection.observed.epoch}),
            Transition::Duplicated,
        );
        if self.message.is_empty() {
            self.message = Notice::done("Selection duplicated at its original position");
        }
    }
    pub(super) fn text_conversion_enabled(&self) -> bool {
        !self.text_creation.active
            && self.selected_standalone_text().is_some()
            && self.composition_blocker().is_none()
    }
    /// Convert the selected text to a path, or split it into letters.
    pub(super) fn convert_selected_text(&mut self, split: bool) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.text_conversion_enabled() {
            self.message = Notice::info("Select one text first");
            return;
        }
        self.dispatch_selection(
            if split {
                "split_text"
            } else {
                "convert_text_to_path"
            },
            json!({"id": self.selected, "expected_selection_epoch": self.selection.observed.epoch}),
            Transition::Composed,
        );
        if self.message.is_empty() {
            self.message = if split {
                Notice::done("Text split into letters")
            } else {
                Notice::done("Text converted to a path")
            };
        }
    }
    pub(super) fn begin_preview(&mut self) -> Option<RevisionGuard> {
        if self.text_creation.active {
            self.message = Notice::info("Accept or Cancel the text draft before Preview");
            return None;
        }
        if self.editor_settings_pending() {
            self.message = Notice::info("Apply or resolve pending settings before Preview");
            return None;
        }
        if self.preview_busy || self.file_busy {
            return None;
        }
        // Pin the revision the user is looking at. The worker reads the
        // document and its revision together and refuses any other revision,
        // so this needs no extra (contended) Session read here.
        let guard = self.guard();
        self.preview_busy = true;
        self.message = Notice::progress("Preparing preview…");
        Some(guard)
    }
    pub(super) fn start_preview(&mut self, cx: &mut Context<Self>) {
        let Some(guard) = self.begin_preview() else {
            return;
        };
        let handle = self.handle.clone();
        let worker_guard = guard.clone();
        cx.spawn(async move |view, cx| {
            let geometry = cx
                .background_executor()
                .spawn(async move {
                    let (document, revision) = handle.document_snapshot();
                    if revision.document_id != worker_guard.document_id
                        || revision.revision != worker_guard.revision
                    {
                        Err(
                            "Document changed while preparing preview; review the updated geometry"
                                .to_owned(),
                        )
                    } else {
                        Ok(Geometry::compiled(&document))
                    }
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.finish_preview(guard, geometry);
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn finish_preview(
        &mut self,
        guard: RevisionGuard,
        geometry: Result<Geometry, String>,
    ) {
        if !self.preview_busy {
            return;
        }
        self.preview_busy = false;
        if self.text_creation.active {
            self.message = Notice::warning(
                "Text draft started while preparing Preview; accept or Cancel Text and preview again",
            );
            return;
        }
        if self.editor_settings_pending() {
            self.message = Notice::warning(
                "Processing settings changed while preparing Preview; Apply settings and preview again",
            );
            return;
        }
        if guard.generation != self.generation {
            return;
        }
        // The worker compiled exactly the guarded revision (read atomically with
        // the document). Compare it with the revision this view has observed;
        // any later change is caught by the next poll, which closes Preview.
        // Do not take the Session lock again here: background status reads hold
        // it briefly on every poll tick, and a failed try-lock used to discard a
        // valid preview ("Lasercraft is busy; preview was discarded").
        if self.metadata.document_id != guard.document_id
            || self.metadata.revision != guard.revision
        {
            self.refresh();
            self.message = Notice::warning(
                "Document changed while preparing preview; review the updated geometry",
            );
            return;
        }
        match geometry {
            Err(error) => {
                self.refresh();
                self.message = Notice::error(error);
            }
            Ok(geometry) => {
                let pictures = geometry.error.as_deref() == Some(crate::geometry::PICTURES_ERROR);
                let prints = self.prints_something();
                if pictures && !prints {
                    // The laser path can't be traced; the 3D side can be shown.
                    self.message.clear();
                    self.preview_revision = Some((guard.document_id, guard.revision));
                    self.preview_geometry = Some(geometry);
                    self.piece_view.shown = true;
                    self.scene = Scene::Preview;
                } else if let Some(error) = geometry.error.as_ref().filter(|_| !pictures) {
                    self.message = Notice::error(error.clone());
                } else {
                    self.message.clear();
                    self.preview_revision = Some((guard.document_id, guard.revision));
                    self.preview_playback = Some(preview_ui::Playback::new(
                        geometry
                            .outlines
                            .iter()
                            .flat_map(|outline| &outline.contours),
                    ));
                    self.preview_geometry = Some(geometry);
                    // The 3D side has no printed colours.
                    if prints {
                        self.piece_view.shown = false;
                    }
                    self.scene = Scene::Preview;
                }
            }
        }
    }
    #[cfg(test)]
    pub(super) fn enter_preview(&mut self) {
        if let Some(guard) = self.begin_preview() {
            let (document, revision) = self.handle.document_snapshot();
            let geometry = if revision.document_id == guard.document_id
                && revision.revision == guard.revision
            {
                Ok(Geometry::compiled(&document))
            } else {
                Err("Document changed while preparing preview; review the updated geometry".into())
            };
            self.finish_preview(guard, geometry);
        }
    }
}
