//! Smart nesting inside a selected closed shape: the choice of sheet, the
//! number of copies, and a live preview with the share of material used. The
//! packing is the engine's `nest_in_shape`.
use super::*;
use lasercraft::app_preferences::decimal;
use lasercraft::composition::SelectionTarget;
use lasercraft::shape_nesting::{ShapeNestOptions, ShapeNestPlan, shape_nest_plan};

/// The dialog's choices while it nests inside a shape.
pub(super) struct SheetNest {
    pub sheet: u64,
    pub fill: bool,
    wanted: Option<PreviewKey>,
    preview: Option<Result<ShapeNestPlan, String>>,
}

/// What a preview was computed for.
#[derive(Clone, PartialEq)]
struct PreviewKey {
    revision: u64,
    targets: Vec<SelectionTarget>,
    options: ShapeNestOptions,
}

impl Studio {
    /// The selected closed shapes others can be nested in, largest first.
    fn nesting_sheets(&self) -> Vec<u64> {
        let targets = &self.selection.observed.targets;
        if targets.len() < 2 {
            return Vec::new();
        }
        let mut sheets: Vec<(f64, u64)> = (self.document.shapes.iter())
            .filter(|s| targets.contains(&SelectionTarget::Shape { id: s.id() }))
            .filter(|s| !matches!(s, Shape::Text { .. } | Shape::Code { .. }))
            .filter(|s| lasercraft::path_ops::world_path(s).is_ok())
            .map(|s| {
                let (_, _, w, h) = s.bounds();
                (w * h, s.id())
            })
            .collect();
        sheets.sort_by(|a, b| b.0.total_cmp(&a.0));
        sheets.into_iter().map(|(_, id)| id).collect()
    }

    /// Nest inside the largest selected shape, or the next one when the
    /// dialog already does.
    fn choose_nesting_sheet(&mut self) {
        let sheets = self.nesting_sheets();
        let Some(dialog) = self.nesting.as_mut() else {
            return;
        };
        dialog.error = None;
        let Some(first) = sheets.first() else {
            dialog.error =
                Some("Select a closed shape as the sheet together with the parts".into());
            return;
        };
        match dialog.sheet.as_mut() {
            Some(nest) => {
                let next = sheets.iter().position(|id| *id == nest.sheet);
                nest.sheet = sheets[next.map_or(0, |i| (i + 1) % sheets.len())];
            }
            None => {
                dialog.sheet = Some(SheetNest {
                    sheet: *first,
                    fill: false,
                    wanted: None,
                    preview: None,
                });
            }
        }
    }

    /// The options typed, or what is missing from them.
    pub(super) fn sheet_nest_options(&self, cx: &App) -> Result<ShapeNestOptions, String> {
        let dialog = self.nesting.as_ref().ok_or("The dialog is closed")?;
        let nest = dialog.sheet.as_ref().ok_or("Choose a sheet")?;
        let number = |index: usize| -> Option<f64> {
            decimal(dialog.inputs[index].read(cx).value().trim())
                .parse()
                .ok()
        };
        let copies = if nest.fill {
            None
        } else {
            let typed = number(5).filter(|n| n.fract() == 0. && (1. ..=1e6).contains(n));
            Some(typed.ok_or("Enter a whole number of copies")? as u32)
        };
        Ok(ShapeNestOptions {
            sheet: nest.sheet,
            spacing_mm: number(4).ok_or("Enter the spacing as a number")?,
            rotate: dialog.rotate,
            direction: dialog.direction,
            copies,
        })
    }

    /// Compute the preview away from the interface when the choices changed.
    pub(super) fn ensure_sheet_preview(&mut self, cx: &mut Context<Self>) {
        if self.nesting.as_ref().is_none_or(|d| d.sheet.is_none()) {
            return;
        }
        let options = self.sheet_nest_options(cx);
        let key = options.as_ref().ok().map(|options| PreviewKey {
            revision: self.metadata.revision,
            targets: self.selection.observed.targets.clone(),
            options: *options,
        });
        let document = self.document.clone();
        let Some(nest) = self.nesting.as_mut().and_then(|d| d.sheet.as_mut()) else {
            return;
        };
        let key = match (key, options) {
            (Some(key), _) => key,
            (None, options) => {
                nest.wanted = None;
                nest.preview = options.err().map(Err);
                return;
            }
        };
        if nest.wanted.as_ref() == Some(&key) {
            return;
        }
        nest.wanted = Some(key.clone());
        nest.preview = None;
        cx.spawn(async move |view, cx| {
            let work = key.clone();
            let plan = cx
                .background_executor()
                .spawn(async move { shape_nest_plan(&document, &work.targets, &work.options) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let nest = studio.nesting.as_mut().and_then(|d| d.sheet.as_mut());
                // Older choices: a newer preview is on its way.
                if let Some(nest) = nest.filter(|n| n.wanted.as_ref() == Some(&key)) {
                    nest.preview = Some(plan.map_err(|error| error.to_string()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The parts where they will go, over the canvas.
    pub(super) fn sheet_preview_overlay(&self) -> Option<impl IntoElement + use<>> {
        let nest = self.nesting.as_ref()?.sheet.as_ref()?;
        let plan = nest.preview.as_ref()?.as_ref().ok()?;
        let layout = current_layout(&self.drawing_layout)?;
        let mut lines: Vec<Vec<lasercraft::model::Point>> = Vec::new();
        for placement in &plan.placements {
            let ids = lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &[placement.target],
            )
            .unwrap_or_default();
            let affine = placement.affine();
            for outline in (self.geometry.outlines.iter()).filter(|o| ids.contains(&o.id)) {
                lines.extend(outline.contours.iter().map(|contour| {
                    (contour.iter())
                        .map(|p| affine * kurbo::Point::new(p.x, p.y))
                        .map(|p| lasercraft::model::Point { x: p.x, y: p.y })
                        .collect()
                }));
            }
        }
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let mut stroke = PathBuilder::stroke(px(1.5));
                    for line in &lines {
                        for (i, p) in line.iter().enumerate() {
                            let (x, y) = pen_ui::to_px(layout, *p);
                            let at = point(px(x), px(y));
                            if i == 0 {
                                stroke.move_to(at);
                            } else {
                                stroke.line_to(at);
                            }
                        }
                    }
                    if let Ok(stroke) = stroke.build() {
                        window.paint_path(stroke, rgb(palette().accent));
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }

    /// What the preview says: parts, material used and what is missing.
    pub(super) fn sheet_preview_note(&self) -> Option<Result<String, String>> {
        let nest = self.nesting.as_ref()?.sheet.as_ref()?;
        Some(match &nest.preview {
            None => Ok("Working out the preview…".into()),
            Some(Err(reason)) => Err(reason.clone()),
            Some(Ok(plan)) => {
                let count = plan.placements.len();
                let mut note = t!(
                    "{count} {parts}, {b}% of the sheet used",
                    count = count,
                    parts = if count == 1 { "part" } else { "parts" },
                    b = format!("{:.0}", plan.used_percent)
                );
                let missing: u32 = plan.missing.iter().map(|m| m.count).sum();
                if missing > 0 {
                    note.push_str(&t!("; no room for {missing}", missing = missing));
                }
                Ok(note)
            }
        })
    }

    /// The dialog's rows for where to nest and how many copies.
    pub(super) fn sheet_nest_rows(
        &self,
        button: impl Fn(&'static str, &'static str, bool) -> Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let dialog = self.nesting.as_ref().expect("open dialog");
        let nest = dialog.sheet.as_ref();
        let place = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(tr("Fill"))
            .child(
                button("nesting-in-box", "A box", nest.is_none()).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(dialog) = &mut this.nesting {
                            dialog.sheet = None;
                            dialog.error = None;
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                button("nesting-in-shape", "A selected shape", nest.is_some()).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.choose_nesting_sheet();
                        cx.notify();
                    }),
                ),
            );
        let mut rows = div().flex().flex_col().gap(px(8.)).child(place);
        let Some(nest) = nest else { return rows };
        let shape = (self.document.shapes.iter()).find(|shape| shape.id() == nest.sheet);
        let more = self.nesting_sheets().len() > 1;
        rows =
            rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(shape.map(|s| t!("Sheet: {a}", a = objects_ui::name(s))))
                    .when(more, |row| {
                        row.child(button("nesting-next-sheet", "Change", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.choose_nesting_sheet();
                                cx.notify();
                            }),
                        ))
                    }),
            );
        let mut amount = div().flex().items_center().gap(px(6.)).child(tr("Copies"));
        for (fill, id, label) in [
            (false, "nesting-number", "Number of each"),
            (true, "nesting-fill", "Fill the sheet"),
        ] {
            amount = amount.child(button(id, label, nest.fill == fill).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(nest) = this.nesting.as_mut().and_then(|d| d.sheet.as_mut()) {
                        nest.fill = fill;
                    }
                    cx.notify();
                },
            )));
        }
        rows.child(amount)
    }
}
