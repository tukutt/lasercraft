//! File ▸ Export: the format, what to export, a PNG's resolution and
//! registration marks, then the file chooser and `export_file`.
use super::*;
use lasercraft::export::{DEFAULT_DPI, DPI_RANGE, ExportFormat};

/// What the panel last asked for; it opens with it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExportChoice {
    pub format: ExportFormat,
    pub selection_only: bool,
    pub dpi: u32,
    pub registration_marks: bool,
}
impl Default for ExportChoice {
    fn default() -> Self {
        Self {
            format: ExportFormat::Svg,
            selection_only: false,
            dpi: DEFAULT_DPI,
            registration_marks: false,
        }
    }
}
impl ExportChoice {
    pub fn arguments(self, path: String) -> cmd::ExportFileArgs {
        cmd::ExportFileArgs {
            path,
            selection_only: self.selection_only,
            dpi: (self.format == ExportFormat::Png).then_some(self.dpi),
            registration_marks: self.registration_marks,
        }
    }
}

pub(super) struct ExportDialog {
    dpi: Entity<InputState>,
    _redraw: Subscription,
}

impl Studio {
    pub(super) fn open_export_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = self.file_action_blocker(FileAction::Export) {
            self.message = Notice::info(reason);
            return;
        }
        let dpi = cx.new(|cx| {
            InputState::new(window, cx)
                .validate(|value, _| value.chars().all(|c| c.is_ascii_digit()))
                .default_value(self.export_choice.dpi.to_string())
        });
        let redraw = cx.observe(&dpi, |_, _, cx| cx.notify());
        self.export_choice.selection_only &= self.has_selection();
        self.export_dialog = Some(ExportDialog {
            dpi,
            _redraw: redraw,
        });
    }

    fn has_selection(&self) -> bool {
        !self.selection.observed.targets.is_empty()
    }

    /// Whether keys go to the resolution field rather than the canvas.
    pub(super) fn typing_export_resolution(&self, window: &Window, cx: &App) -> bool {
        (self.export_dialog.as_ref())
            .is_some_and(|dialog| dialog.dpi.read(cx).focus_handle(cx).is_focused(window))
    }

    /// The panel's choice, if its fields read.
    pub(super) fn read_export_choice(&self, cx: &App) -> Option<ExportChoice> {
        let dialog = self.export_dialog.as_ref()?;
        let mut choice = self.export_choice;
        if choice.format == ExportFormat::Png {
            choice.dpi = dialog.dpi.read(cx).value().trim().parse().ok()?;
            if !DPI_RANGE.contains(&choice.dpi) {
                return None;
            }
        }
        (!choice.selection_only || self.has_selection()).then_some(choice)
    }

    fn confirm_export(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.read_export_choice(cx) else {
            return;
        };
        self.export_choice = choice;
        self.export_dialog = None;
        self.file_request(FileAction::Export, cx);
    }

    /// The status line after an export: what was left out and where the
    /// registration marks are on the sheet.
    pub(super) fn export_notice(&self, result: Option<&serde_json::Value>) -> Notice {
        let format = self.export_choice.format.label();
        let mut text = message!(
            "{format} exported; text is outlines, project unchanged",
            format = format
        );
        let centre = |index: usize| {
            let mark = &result?["registration_marks"][index];
            let length = |axis: &str| Some(self.display_units.format_length(mark[axis].as_f64()?));
            Some(format!("X {} Y {}", length("x")?, length("y")?))
        };
        if let (Some(first), Some(last)) = (centre(0), centre(2)) {
            text.push(message!(
                " · Registration marks from {first} to {last} {a} on the sheet",
                first = first,
                last = last,
                a = self.display_units.label()
            ));
        }
        let warnings = result.and_then(|result| result["warnings"].as_array());
        let warnings: Vec<_> = (warnings.into_iter().flatten())
            .filter_map(|warning| warning.as_str())
            .collect();
        if warnings.is_empty() {
            Notice::done(text)
        } else {
            text.push(" · ");
            text.push(warnings.join(" · "));
            Notice::warning(text)
        }
    }

    pub(super) fn export_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.export_dialog.as_ref().expect("open export dialog");
        let choice = self.export_choice;
        let button = |name: SharedString, label: &'static str, chosen: bool, enabled: bool| {
            div()
                .id(name.clone())
                .debug_selector(move || name.to_string())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .when(enabled, |button| button.cursor_pointer())
                .when(!enabled, |button| {
                    button.text_color(rgb(palette().text_muted))
                })
                .when(chosen, |button| {
                    button
                        .bg(rgb(palette().accent_soft))
                        .border_color(rgb(palette().accent))
                })
                .child(tr(label))
        };
        let row = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(tr(label))
        };
        let muted = |text: String| {
            div()
                .text_color(rgb(palette().text_muted))
                .whitespace_normal()
                .child(tr(text))
        };
        let mut formats = div().flex().gap(px(4.));
        for format in ExportFormat::ALL {
            formats = formats.child(
                button(
                    format!("export-{}", format.extension()).into(),
                    format.label(),
                    choice.format == format,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.export_choice.format = format;
                    cx.notify();
                })),
            );
        }
        let mut scopes = div().flex().gap(px(4.));
        for (name, label, selection_only) in [
            ("export-sheet", "Whole sheet", false),
            ("export-selection", "Selection", true),
        ] {
            let enabled = !selection_only || self.has_selection();
            scopes = scopes.child(
                button(
                    name.into(),
                    label,
                    choice.selection_only == selection_only,
                    enabled,
                )
                .when(enabled, |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        this.export_choice.selection_only = selection_only;
                        cx.notify();
                    }))
                }),
            );
        }
        let ready = self.read_export_choice(cx).is_some();
        let moving = MovingWindow::new("export-panel");
        div()
            .id("export-panel")
            .debug_selector(|| "export-panel".into())
            .absolute()
            .top(px(30.))
            .left(px(40.))
            .w(px(270.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(7.))
            .text_size(px(11.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(moving.title(8., div().child(tr("Export"))))
            .child(row("Format").child(formats))
            .child(row("Export").child(scopes))
            .when(choice.format == ExportFormat::Png, |panel| {
                panel.child(
                    row("Resolution (DPI)").child(
                        div()
                            .id("export-dpi")
                            .debug_selector(|| "export-dpi".into())
                            .w(px(80.))
                            .child(Input::new(&dialog.dpi)),
                    ),
                )
            })
            .child(
                row("Registration marks").child(
                    button(
                        "export-marks".into(),
                        if choice.registration_marks {
                            "On"
                        } else {
                            "Off"
                        },
                        choice.registration_marks,
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.export_choice.registration_marks ^= true;
                        cx.notify();
                    })),
                ),
            )
            .child(muted(match choice.format {
                ExportFormat::Dxf => {
                    "Real size, in mm. Text becomes outlines; images are left out.".into()
                }
                ExportFormat::Png if !ready => t!(
                    "Enter a resolution from {a} to {b} DPI",
                    a = DPI_RANGE.start(),
                    b = DPI_RANGE.end()
                ),
                _ => {
                    "Real size. Text becomes outlines; save the project to keep it editable.".into()
                }
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .child(
                        button("export-cancel".into(), "Cancel", false, true).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.export_dialog = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button("export-confirm".into(), "Export…", ready, ready).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirm_export(cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .map(|window| moving.window(window))
    }
}
