//! Text options in the Object tab: font, size, alignment, case and spacing,
//! layout, curve, path and warp, and variable fields. While a text is edited
//! they change its draft, shown on the canvas; on a selected text a choice
//! applies at once, and a field opens the draft to type in.
use super::*;
use crate::text_creation_ui::{TextCreationUi, TextIntent, TextLoad, TextOrigin};
use lasercraft::text::{TextAlign, TextOrientation, TextPlacement};

impl Studio {
    /// A new text is being placed, as opposed to a selected one edited.
    pub(super) fn text_creating(&self) -> bool {
        self.text_creation.active
            && !self.text_creation.editing()
            // An edit counts as one while its draft is still loading.
            && self.text_entry_control.is_none()
    }

    /// The draft on the canvas, once loaded; new text starts loaded.
    fn live_text_draft(&self) -> Option<&TextCreationUi> {
        (self.text_creation.active && (self.text_creation.origin.is_some() || self.text_creating()))
            .then_some(&self.text_creation)
    }

    /// The selected text's settings as a draft of their own, so a direct
    /// change follows the same rules as one made while editing.
    fn selected_text_draft(&self) -> Option<TextCreationUi> {
        let spec = self.selected_standalone_text()?;
        let mut draft = TextCreationUi {
            units: self.display_units,
            ..TextCreationUi::default()
        };
        let generation = draft.begin();
        draft.accept_loaded(
            generation,
            TextLoad {
                intent: TextIntent::Edit {
                    id: self.selected,
                    original: Box::new(spec.clone()),
                    // An edit keeps the text where it is; this is not used.
                    placement: TextPlacement::Centered {
                        center_x_mm: 0.,
                        baseline_y_mm: 0.,
                    },
                },
                origin: TextOrigin {
                    document_id: self.metadata.document_id.clone(),
                    revision: self.metadata.revision,
                    selection_epoch: self.selection.observed.epoch,
                    selected: self.selected,
                },
                fonts: vec![spec.font.clone()],
                inventory_notice: None,
            },
        );
        Some(draft)
    }

    /// Changes the draft being edited, or the selected text in one undo step.
    pub(super) fn edit_text(&mut self, change: impl FnOnce(&mut TextCreationUi)) {
        if self.text_creation.active {
            change(&mut self.text_creation);
            return;
        }
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let Some(mut draft) = self.selected_text_draft() else {
            return;
        };
        change(&mut draft);
        match draft.candidate() {
            Ok((spec, _)) if self.selected_standalone_text() == Some(&spec) => {}
            Ok((spec, _)) => self.dispatch_selection(
                "set_text",
                json!({
                    "id": self.selected,
                    "spec": spec,
                    "expected_selection_epoch": self.selection.observed.epoch,
                }),
                Transition::Composed,
            ),
            Err(error) => self.message = Notice::error(error),
        }
    }

    /// Every option of the text being edited or selected.
    pub(super) fn text_options(&self, cx: &mut Context<Self>) -> Option<Div> {
        let live = self.live_text_draft();
        let selected = live.is_none().then(|| self.selected_text_draft()).flatten();
        let draft = live.or(selected.as_ref())?;
        let live = live.is_some();
        // Text on a path follows its path instead of curving, at auto width.
        let path = match &draft.intent {
            TextIntent::Edit { original, .. } => original.path.as_deref(),
            TextIntent::Create => None,
        };
        Some(
            div()
                .debug_selector(|| "text-options".into())
                // The text on the canvas keeps the keyboard.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(self.text_font_section(draft, live, cx))
                .child(self.text_size_section(draft, live, cx))
                .child(option_row("Alignment", self.text_align_choices(draft, cx)))
                .child(option_row("Case", self.text_case_choices(draft, cx)))
                .child(option_row(
                    "Letter spacing",
                    self.text_field(draft, 4, live, cx),
                ))
                .child(option_row("Leading", self.text_field(draft, 5, live, cx)))
                .child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child(tr("Spacing and leading in tenths of an em, -20 to 100")),
                )
                .when(path.is_none(), |options| {
                    options
                        .child(option_block(
                            "Orientation",
                            self.text_orientation_choices(draft, cx),
                        ))
                        .child(option_block(
                            "Text layout",
                            self.text_layout_choices(draft, live, cx),
                        ))
                        .children(self.text_max_width_controls(draft, live, cx))
                        .child(option_row("Curve", self.text_curve_control(draft, cx)))
                })
                .when(path.is_some() && !live, |options| {
                    options.child(option_row("Path", self.text_path_controls(cx)))
                })
                .child(self.text_weld_control(draft.weld, cx))
                .when(path.is_none(), |options| {
                    options.child(self.text_warp_control(draft.warp, draft.curve, cx))
                })
                .child(self.text_variable_section(draft, live, cx)),
        )
    }

    /// A number of the text: an input in the draft, or its value, which opens
    /// the draft to type in.
    fn text_field(
        &self,
        draft: &TextCreationUi,
        field: usize,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        div().w(px(70.)).child(if live {
            self.text_creation_input(field, cx)
        } else {
            let id = format!("text-value-{field}");
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .h(px(28.))
                .px(px(4.))
                .flex()
                .items_center()
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .cursor_text()
                .child(draft.values[field].clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.start_selected_text_control(TextEntryControl::Field(field), cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .into_any_element()
        })
    }

    /// Opens a list in the draft, starting one for a selected text.
    pub(super) fn toggle_text_drawer(
        &mut self,
        control: TextEntryControl,
        drawer: TextDrawer,
        cx: &mut Context<Self>,
    ) {
        if self.tool_options_shown() {
            self.text_panel.toggle(drawer);
        } else if !self.text_creation.active {
            self.start_selected_text_control(control, cx);
        } else if !self.text_creation.busy {
            self.text_panel.toggle(drawer);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn text_font_section(
        &self,
        draft: &TextCreationUi,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        // A font the text names but that isn't installed is shown with a
        // badge until another font is picked.
        let named = draft.font_index.and_then(|index| draft.fonts.get(index));
        let missing = if live {
            draft.missing_font()
        } else {
            named.filter(|font| {
                self.text_font_inventory
                    .as_ref()
                    .is_some_and(|fonts| font.find_in(fonts.iter()).is_none())
            })
        };
        let font = named.or(missing);
        let family = font.map_or(tr("Choose font"), |font| font.family.as_str());
        let style = font.map_or(tr("Choose style"), |font| font.style.as_str());
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        drop_button("text-font-choose", compact_typography_label(family, 18))
                            .flex_1()
                            .when(missing.is_some(), |field| {
                                field.border_color(rgb(palette().warning_border)).child(
                                    div()
                                        .debug_selector(|| "text-font-missing".into())
                                        .text_color(rgb(palette().warning))
                                        .child("A?"),
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_text_drawer(
                                    TextEntryControl::Font,
                                    TextDrawer::Fonts,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        drop_button("text-style-choose", compact_typography_label(style, 10))
                            .w(px(92.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_text_drawer(
                                    TextEntryControl::Style,
                                    TextDrawer::Styles,
                                    cx,
                                );
                            })),
                    ),
            )
            .when(self.text_panel.is_open(TextDrawer::Styles), |section| {
                section.child(
                    self.text_style_list(
                        font.filter(|_| missing.is_none())
                            .map(|font| font.family.as_str()),
                        cx,
                    ),
                )
            })
    }

    fn text_size_section(&self, draft: &TextCreationUi, live: bool, cx: &mut Context<Self>) -> Div {
        let points = draft.values[1].trim().parse().ok();
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(tr("Size"))
                    .child(self.text_field(draft, 1, live, cx))
                    .child(
                        text_button("text-size-presets-toggle", "▾", false)
                            .on_hover(Studio::hint("Choose a font size or type 1–1000 pt", cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_text_drawer(
                                    TextEntryControl::SizePresets,
                                    TextDrawer::Sizes,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div()
                            .debug_selector(|| "text-size-mm".into())
                            .text_color(rgb(palette().text_muted))
                            .child(t!("pt · {a}", a = text_creation_ui::size_mm_label(points))),
                    ),
            )
            .when(self.text_panel.is_open(TextDrawer::Sizes), |section| {
                section.child(self.text_size_list(cx))
            })
    }

    pub(super) fn text_size_list(&self, cx: &mut Context<Self>) -> Div {
        let mut choices = div().flex().flex_wrap().gap(px(4.));
        for size in [
            8, 10, 12, 14, 18, 24, 36, 48, 60, 72, 96, 120, 160, 240, 320, 500, 1000,
        ] {
            choices = choices.child(
                text_button(format!("text-size-{size}"), format!("{size}"), false).on_click(
                    cx.listener(move |this, _, window, cx| {
                        let value = size.to_string();
                        if this.tool_options_shown() {
                            this.new_text.size_pt = f64::from(size);
                        } else if this.text_creation.replace(1, &value)
                            && let Some(inputs) = &this.text_inputs
                        {
                            inputs[0].update(cx, |state, cx| state.set_value(value, window, cx));
                        }
                        this.text_panel.close(TextDrawer::Sizes);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ),
            );
        }
        choices
    }

    /// Buttons for one setting: the current one is marked, and a click sets it.
    fn text_choices<T: Copy + PartialEq + 'static>(
        &self,
        current: T,
        choices: &[(T, &'static str, &'static str)],
        set: fn(&mut TextCreationUi, T),
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = div().flex().flex_wrap().gap(px(4.));
        for (choice, label, name) in choices.iter().copied() {
            row = row.child(
                text_button(name, label, current == choice).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.edit_text(|draft| set(draft, choice));
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        row
    }

    fn text_align_choices(&self, draft: &TextCreationUi, cx: &mut Context<Self>) -> Div {
        self.text_choices(
            draft.align,
            &[
                (TextAlign::Left, "Left", "text-align-left"),
                (TextAlign::Center, "Center", "text-align-center"),
                (TextAlign::Right, "Right", "text-align-right"),
            ],
            TextCreationUi::set_align,
            cx,
        )
    }

    fn text_case_choices(&self, draft: &TextCreationUi, cx: &mut Context<Self>) -> Div {
        self.text_choices(
            draft.uppercase,
            &[
                (false, "Original", "text-case-original"),
                (true, "Uppercase", "text-case-upper"),
            ],
            TextCreationUi::set_uppercase,
            cx,
        )
    }

    /// Vertical lines run down, right to left.
    fn text_orientation_choices(&self, draft: &TextCreationUi, cx: &mut Context<Self>) -> Div {
        self.text_choices(
            draft.orientation,
            &[
                (
                    TextOrientation::Horizontal,
                    "Horizontal",
                    "text-orientation-horizontal",
                ),
                (
                    TextOrientation::VerticalMixed,
                    "Vertical (Auto)",
                    "text-orientation-mixed",
                ),
                (
                    TextOrientation::VerticalSideways,
                    "Vertical (Rotated)",
                    "text-orientation-sideways",
                ),
                (
                    TextOrientation::VerticalUpright,
                    "Vertical (Upright)",
                    "text-orientation-upright",
                ),
            ],
            TextCreationUi::set_orientation,
            cx,
        )
    }

    /// A fixed width or box takes the size of the text box as drawn now.
    fn text_layout_choices(
        &self,
        draft: &TextCreationUi,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let drawn = if live {
            self.text_preview_layout
                .as_ref()
                .and_then(|(layout, _)| layout.box_mm())
        } else {
            self.document.shapes.iter().find_map(|shape| match shape {
                Shape::Text { id, layout, .. } if *id == self.selected => layout.box_mm(),
                _ => None,
            })
        };
        let mut row = div().flex().flex_wrap().gap(px(4.));
        for (choice, chosen, label, name) in [
            (
                Some(TextBox::AutoWidth),
                matches!(draft.text_box, TextBox::AutoWidth),
                "Auto width",
                "text-box-auto-width",
            ),
            (
                drawn.map(|(width_mm, _)| TextBox::MaxWidth {
                    width_mm,
                    width_only: false,
                }),
                matches!(draft.text_box, TextBox::MaxWidth { .. }),
                "Maximum width",
                "text-box-max-width",
            ),
            (
                drawn.map(|(width_mm, _)| TextBox::AutoHeight { width_mm }),
                matches!(draft.text_box, TextBox::AutoHeight { .. }),
                "Auto height",
                "text-box-auto-height",
            ),
            (
                drawn.map(|(width_mm, height_mm)| TextBox::AutoFit {
                    width_mm,
                    height_mm,
                }),
                matches!(draft.text_box, TextBox::AutoFit { .. }),
                "Auto fit",
                "text-box-auto-fit",
            ),
        ] {
            row = row.child(text_button(name, label, chosen).on_click(cx.listener(
                move |this, _, _, cx| {
                    // The one in use keeps its size.
                    if let Some(choice) = choice.filter(|_| !chosen) {
                        this.edit_text(|draft| draft.set_text_box(choice));
                    }
                    cx.stop_propagation();
                    cx.notify();
                },
            )));
        }
        row
    }

    /// The maximum width, how longer text shrinks, and whether it does now.
    fn text_max_width_controls(
        &self,
        draft: &TextCreationUi,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let TextBox::MaxWidth {
            width_mm,
            width_only,
        } = draft.text_box
        else {
            return None;
        };
        let shrunk = if live {
            (self.text_preview_layout.as_ref()).and_then(|(layout, _)| layout.shrunk_percent())
        } else {
            self.document.shapes.iter().find_map(|shape| match shape {
                Shape::Text { id, layout, .. } if *id == self.selected => layout.shrunk_percent(),
                _ => None,
            })
        };
        let mut ways = div().flex().flex_wrap().gap(px(4.));
        for (only, label, name) in [
            (false, "Whole text", "text-shrink-whole"),
            (true, "Width only", "text-shrink-width"),
        ] {
            ways = ways.child(
                text_button(name, label, width_only == only).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if width_only != only {
                            this.edit_text(|draft| {
                                // What is typed in the field stays.
                                let typed = draft.values[9].clone();
                                draft.set_text_box(TextBox::MaxWidth {
                                    width_mm,
                                    width_only: only,
                                });
                                draft.values[9] = typed;
                            });
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(option_row(
                    "At most",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(self.text_field(draft, 9, live, cx))
                        .child(tr(self.display_units.label())),
                ))
                .child(option_block("Shrink longer text", ways))
                .child(
                    div()
                        .debug_selector(move || {
                            format!(
                                "text-shrunk-{}",
                                if shrunk.is_some() { "now" } else { "no" }
                            )
                        })
                        .whitespace_normal()
                        .text_color(rgb(if shrunk.is_some() {
                            palette().warning_text
                        } else {
                            palette().text_muted
                        }))
                        .child(match shrunk {
                            Some(percent) => t!(
                                "Shrunk to {percent} % to stay within the maximum width.",
                                percent = percent.floor()
                            ),
                            None => tr("It fits, so it is not shrunk.").to_string(),
                        }),
                ),
        )
    }

    /// Bends the text along an arc in 15° steps; ∪ bends the ends up.
    fn text_curve_control(&self, draft: &TextCreationUi, cx: &mut Context<Self>) -> Div {
        let step = |name: &'static str, label: &'static str, by: f64| {
            text_button(name, label, false).on_click(cx.listener(move |this, _, _, cx| {
                this.edit_text(|draft| draft.set_curve((draft.curve + by).clamp(-360., 360.)));
                cx.stop_propagation();
                cx.notify();
            }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(step("text-curve-down", "∩", -15.))
            .child(
                div()
                    .w(px(40.))
                    .flex()
                    .justify_center()
                    .child(format!("{}°", draft.curve)),
            )
            .child(step("text-curve-up", "∪", 15.))
    }

    /// Joins overlapping letters while the text stays text.
    fn text_weld_control(&self, welded: bool, cx: &mut Context<Self>) -> Div {
        div().flex().child(
            text_button(
                "text-weld",
                if welded { "Cancel welding" } else { "Weld" },
                welded,
            )
            .on_hover(Studio::hint("Join overlapping letters into one shape", cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit_text(|draft| draft.set_weld(!welded));
                cx.stop_propagation();
                cx.notify();
            })),
        )
    }

    /// Attaches the selected text to the path or shape selected with it.
    pub(super) fn text_attach_control(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.text_path_pair()?;
        Some(
            text_button("text-path-attach", "Attach text to path", false).on_click(cx.listener(
                |this, _, _, cx| {
                    this.attach_selected_text(true);
                    cx.stop_propagation();
                    cx.notify();
                },
            )),
        )
    }

    /// The other side of the path, or off it. The place along the path is
    /// dragged with the anchor handle on the canvas.
    fn text_path_controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(4.))
            .child(
                text_button("text-path-flip", "Flip side", false)
                    .on_hover(Studio::hint(
                        "Put the text on the other side of its path",
                        cx,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.flip_text_side();
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
            .child(
                text_button("text-path-detach", "Detach", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.attach_selected_text(false);
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            )
    }

    fn flip_text_side(&mut self) {
        self.edit_text(|draft| {
            if let TextIntent::Edit { original, .. } = &mut draft.intent
                && let Some(path) = &mut original.path
            {
                path.flip = !path.flip;
            }
        });
    }

    /// Fields a text fills in per copy. Each button adds its field to the end
    /// of the content; the serial number's start, step and digits are below.
    fn text_variable_section(
        &self,
        draft: &TextCreationUi,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let insert = |name: String, label: String, field: String| {
            text_button(name, label, false).on_click(cx.listener(move |this, _, window, cx| {
                let mut content = None;
                this.edit_text(|draft| content = draft.insert_field(&field));
                if this.text_creation.active
                    && let Some(content) = content
                    && let Some(input) = &this.text_content_input
                {
                    input.update(cx, |state, cx| state.set_value(content, window, cx));
                }
                cx.stop_propagation();
                cx.notify();
            }))
        };
        let mut fields = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(insert(
                "text-var-serial".into(),
                tr("Serial").into(),
                "{serial}".into(),
            ))
            .child(insert(
                "text-var-date".into(),
                tr("Date").into(),
                "{date:%Y-%m-%d}".into(),
            ))
            .child(
                text_button("text-var-csv-import", "Import CSV…", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.choose_text_csv(cx);
                        cx.stop_propagation();
                    },
                )),
            );
        let variables = draft.variables.as_deref();
        for (index, column) in variables
            .and_then(|variables| variables.csv.as_ref())
            .map_or(&[][..], |csv| &csv.columns)
            .iter()
            .enumerate()
        {
            fields = fields.child(insert(
                format!("text-var-column-{index}"),
                column.clone(),
                format!("{{csv:{column}}}"),
            ));
        }
        let mut section = option_block("Variable", fields).gap(px(4.));
        if let Some(variables) = variables {
            section = section.child(self.text_copy_control(variables.index, cx));
            for (label, field) in [
                ("Serial start", 6),
                ("Serial step", 7),
                ("Serial digits", 8),
            ] {
                section = section.child(option_row(label, self.text_field(draft, field, live, cx)));
            }
        }
        section
    }

    fn choose_text_csv(&mut self, cx: &mut Context<Self>) {
        let folder = file_dialog_ui::start_folder(self.metadata.path.as_deref());
        // The rows go to the text that asked for them, or nowhere.
        let asked = (self.selected, self.text_creation.generation);
        cx.spawn(async move |view, cx| {
            let chosen =
                file_dialog_ui::choose(file_dialog_ui::Chooser::ImportCsv, folder, None, cx).await;
            let _ = view.update(cx, |studio, cx| {
                match chosen {
                    Ok(Some(_)) if asked != (studio.selected, studio.text_creation.generation) => {
                        studio.message =
                            Notice::info("The text changed while choosing a file; import it again");
                    }
                    Ok(Some(path)) => studio.load_text_csv(&path),
                    Ok(None) => {}
                    Err(error) => studio.text_problem(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn text_problem(&mut self, error: String) {
        if self.text_creation.active {
            self.text_creation.error = Some(error);
        } else {
            self.message = Notice::error(error);
        }
    }

    /// Gives the text a CSV file's rows for its CSV fields.
    pub(super) fn load_text_csv(&mut self, path: &std::path::Path) {
        let table = lasercraft::io::read_document(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                String::from_utf8(bytes).map_err(|_| "The CSV file isn't UTF-8 text".to_string())
            })
            .and_then(|source| {
                lasercraft::text_variables::CsvTable::parse(&source)
                    .map_err(|error| error.to_string())
            });
        match table {
            Ok(table) => self.edit_text(|draft| draft.set_csv(table)),
            Err(error) => self.text_problem(error),
        }
    }

    /// Which copy a variable text shows, with Prev and Next: in a draft they
    /// preview other copies; on a selected text they move every variable text
    /// in the document, as after a job.
    fn text_copy_control(&self, index: u32, cx: &mut Context<Self>) -> Div {
        let step = |name: &'static str, label: &'static str, by: i64| {
            text_button(name, label, false).on_click(cx.listener(move |this, _, _, cx| {
                if this.text_creation.active {
                    this.text_creation.step_copy(by);
                } else {
                    this.dispatch_selection(
                        "advance_text_variables",
                        json!({ "by": by }),
                        Transition::Composed,
                    );
                }
                cx.stop_propagation();
                cx.notify();
            }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(step("text-copy-prev", "‹", -1))
            .child(
                div()
                    .debug_selector(|| "text-copy-index".into())
                    .child(t!("Copy {a}", a = u64::from(index) + 1)),
            )
            .child(step("text-copy-next", "Next ›", 1))
    }
}

pub(super) fn text_button(
    name: impl Into<SharedString>,
    label: impl Into<SharedString>,
    chosen: bool,
) -> Stateful<Div> {
    let name = name.into();
    div()
        .id(name.clone())
        .debug_selector(move || name.to_string())
        .px(px(6.))
        .py(px(3.))
        .border_1()
        .border_color(rgb(palette().border))
        .rounded(px(4.))
        .cursor_pointer()
        .when(chosen, |button| {
            button
                .bg(rgb(palette().accent_soft))
                .border_color(rgb(palette().accent))
        })
        .child(tr_text(&label.into()))
}

/// A button showing the current choice of a list.
pub(super) fn drop_button(name: &'static str, label: String) -> Stateful<Div> {
    div()
        .id(name)
        .debug_selector(move || name.into())
        .cursor_pointer()
        .h(px(28.))
        .px(px(5.))
        .border_1()
        .border_color(rgb(palette().border))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_between()
        .child(tr(label))
        .child("▾")
}

pub(super) fn option_row(label: &'static str, control: Div) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(tr(label))
        .child(control)
}

fn option_block(label: &'static str, control: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(tr(label))
        .child(control)
}
