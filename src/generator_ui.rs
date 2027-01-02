//! Applications menu (left rail) and the box, hexagon box, joint fit test,
//! kerf and slot tests, puzzle, tag and living hinge dialogs. Each dialog edits a `Generator`,
//! draws it as it is typed and adds it with the shared `generate` command;
//! checks and geometry live in the engine.
use super::*;
use lasercraft::app_preferences::decimal;
use lasercraft::generators::{
    BoxParams, FitTestParams, Generator, HexagonParams, HingeParams, KerfTestParams, Lid, Part,
    PuzzleParams, SlotTestParams, TagParams,
};
use lasercraft::material_context::VectorOperation;
use lasercraft::model::Point as Mm;
use serde_json::Value;

/// The lid choices: the lid, its switch's id and label.
const LIDS: [(Lid, &str, &str); 4] = [
    (Lid::Closed, "lid-closed", "Lid"),
    (Lid::Open, "lid-open", "Open top"),
    (Lid::Sliding, "lid-sliding", "Sliding lid"),
    (Lid::Hinged, "lid-hinged", "Hinged lid"),
];

/// The lid of a box or hexagon box.
fn lid_mut(generator: &mut Generator) -> Option<&mut Lid> {
    match generator {
        Generator::Box(p) => Some(&mut p.lid),
        Generator::Hexagon(p) => Some(&mut p.lid),
        _ => None,
    }
}

/// Typed fields per kind: the parameter's JSON name and its label. Lengths
/// (names ending in `_mm`) are shown and typed in the display unit.
fn fields(generator: &Generator) -> &'static [(&'static str, &'static str)] {
    match generator {
        Generator::Box(_) => &[
            ("width_mm", "Width (mm)"),
            ("depth_mm", "Depth (mm)"),
            ("height_mm", "Height (mm)"),
            ("thickness_mm", "Material thickness (mm)"),
            ("finger_mm", "Finger width (mm, blank: auto)"),
            ("kerf_mm", "Kerf (mm)"),
            ("width_dividers", "Dividers across the width"),
            ("depth_dividers", "Dividers across the depth"),
            ("sheet", "Sheet (when parts need several)"),
        ],
        Generator::Hexagon(_) => &[
            ("side_mm", "Side length (mm)"),
            ("height_mm", "Height (mm)"),
            ("thickness_mm", "Material thickness (mm)"),
            ("finger_mm", "Finger width (mm, blank: auto)"),
            ("kerf_mm", "Kerf (mm)"),
            ("sheet", "Sheet (when parts need several)"),
        ],
        Generator::FitTest(_) => &[
            ("thickness_mm", "Material thickness (mm)"),
            ("finger_mm", "Finger width (mm, blank: auto)"),
            ("kerf_from_mm", "First kerf (mm)"),
            ("kerf_step_mm", "Kerf step (mm)"),
            ("pairs", "Pairs"),
        ],
        Generator::KerfTest(_) => &[
            ("strip_mm", "Strip width (mm)"),
            ("length_mm", "Strip length (mm)"),
        ],
        Generator::SlotTest(_) => &[
            ("thickness_mm", "Material thickness (mm)"),
            ("step_mm", "Step between slots (mm)"),
            ("slots", "Slots"),
            ("kerf_mm", "Kerf (mm)"),
        ],
        Generator::Puzzle(_) => &[
            ("width_mm", "Width (mm)"),
            ("height_mm", "Height (mm)"),
            ("rows", "Rows"),
            ("columns", "Columns"),
            ("seed", "Seed"),
            ("tab_percent", "Tab size (%)"),
        ],
        Generator::Tag(_) => &[
            ("width_mm", "Width (mm)"),
            ("height_mm", "Height (mm)"),
            ("corner_radius_mm", "Corner radius (mm)"),
            ("hole_diameter_mm", "Hole diameter (mm, 0: none)"),
            ("hole_x_mm", "Hole from left (mm)"),
            ("hole_y_mm", "Hole from top (mm)"),
        ],
        Generator::Hinge(_) => &[
            ("width_mm", "Width (mm)"),
            ("height_mm", "Height (mm)"),
            ("slit_mm", "Slit length (mm)"),
            ("gap_mm", "Gap between slits (mm)"),
            ("column_mm", "Column spacing (mm)"),
        ],
    }
}

/// A field's label in the display unit.
fn field_label(label: &str, units: DisplayUnits) -> String {
    label.replace("(mm", &format!("({}", units.label()))
}

pub(super) struct GeneratorDialog {
    /// The values as last read; the box's switches change it directly.
    pub generator: Generator,
    inputs: Vec<Entity<InputState>>,
    /// Each field's opening text and value: untouched, it keeps the exact value.
    defaults: Vec<(String, Value)>,
    /// The unit the lengths are in: the display unit when it opened.
    units: DisplayUnits,
    /// The middle of the rectangle a hinge fills.
    center: Option<Mm>,
    focus: FocusHandle,
    pub error: Option<String>,
    /// Create was sent and its reply hasn't arrived yet.
    pub pending: bool,
    /// How many sheets the parts need, as last created.
    sheets: usize,
    /// The measuring half of a kerf test.
    pub kerf: Option<kerf_test_ui::KerfReading>,
    _redraw: Vec<Subscription>,
}

impl GeneratorDialog {
    pub(super) fn units(&self) -> DisplayUnits {
        self.units
    }
    /// The generator as typed, or which field isn't a number.
    fn read(&self, cx: &App) -> Result<Generator, String> {
        let mut value = serde_json::to_value(&self.generator).map_err(|e| e.to_string())?;
        for (((key, label), input), (shown, default)) in fields(&self.generator)
            .iter()
            .zip(&self.inputs)
            .zip(&self.defaults)
        {
            let text = input.read(cx).value().trim().to_string();
            let missing = || {
                t!(
                    "Enter a number for {a}",
                    a = field_label(tr(label), self.units)
                )
            };
            value[*key] = if text == *shown {
                default.clone()
            } else if text.is_empty() && *key == "finger_mm" {
                Value::Null
            } else if key.ends_with("_mm") {
                json!(self.units.parse_length(&text).ok_or_else(missing)?)
            } else if let Ok(whole) = text.parse::<u64>() {
                json!(whole)
            } else {
                json!(decimal(&text).parse::<f64>().map_err(|_| missing())?)
            };
        }
        serde_json::from_value(value).map_err(|_| {
            "Enter whole numbers for rows, columns, seed, dividers, sheet, pairs and slots (up to 30 rows \
             and columns, 255 dividers, sheets or pairs)"
                .into()
        })
    }
}

impl Studio {
    pub(super) fn open_generator(
        &mut self,
        mut generator: Generator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let mut center = None;
        if let Generator::Hinge(p) = &mut generator {
            let selected = self.selected_upright_rectangle();
            if let Some((x, y, w, h)) = selected.or_else(|| self.selected_marked_rectangle()) {
                (p.width_mm, p.height_mm) = (w, h);
                // Open on slits that fit a small area.
                p.slit_mm = p.slit_mm.min(h / 2.);
                center = selected.map(|_| Mm {
                    x: x + w / 2.,
                    y: y + h / 2.,
                });
            }
        }
        if let (Generator::SlotTest(p), Some(kerf)) = (&mut generator, self.measured_kerf_mm) {
            p.kerf_mm = kerf;
        }
        let units = self.display_units;
        let value = serde_json::to_value(&generator).unwrap_or_default();
        let defaults: Vec<_> = fields(&generator)
            .iter()
            .map(|(key, _)| {
                let text = match &value[*key] {
                    Value::Null => String::new(),
                    number => match number.as_f64().filter(|_| key.ends_with("_mm")) {
                        Some(mm) => units.format_length(mm),
                        None => number.to_string(),
                    },
                };
                (text, value[*key].clone())
            })
            .collect();
        let inputs: Vec<_> = defaults
            .iter()
            .map(|(text, _)| {
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(text.clone(), window, cx);
                    state
                })
            })
            .collect();
        // Redraw the preview as the fields change.
        let mut redraw: Vec<_> = inputs
            .iter()
            .map(|input| cx.observe(input, |_, _, cx| cx.notify()))
            .collect();
        let kerf = matches!(generator, Generator::KerfTest(_)).then(|| {
            let (reading, subscription) = self.new_kerf_reading(window, cx);
            redraw.push(subscription);
            reading
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.generator = Some(GeneratorDialog {
            generator,
            inputs,
            defaults,
            units,
            center,
            focus,
            error: None,
            pending: false,
            sheets: 1,
            kerf,
            _redraw: redraw,
        });
    }

    /// The generator as typed in the open dialog, its parts and how many
    /// sheets they need, or why it can't be made.
    fn generated(&self, cx: &App) -> Result<(Generator, Vec<Part>, usize), String> {
        let dialog = self.generator.as_ref().ok_or("No generator is open")?;
        let bed = (self.document.width_mm, self.document.height_mm);
        let area = self.generator_area().map(|(_, _, w, h)| (w, h));
        let generator = dialog.read(cx)?;
        let (parts, sheets) = generator
            .parts_within(bed, area)
            .map_err(|e| e.to_string())?;
        Ok((generator, parts, sheets))
    }

    fn create_generated(&mut self, cx: &mut Context<Self>) {
        let area = self.generator_area();
        let generated = self.generated(cx);
        let Some(dialog) = self.generator.as_mut().filter(|d| !d.pending) else {
            return;
        };
        let (generator, _, sheets) = match generated {
            Ok(created) => created,
            Err(error) => {
                dialog.error = Some(error);
                return;
            }
        };
        if self.queued_selection.is_some() || self.queued_history.is_some() {
            dialog.error = Some("Wait for the current edit to finish, then Create again".into());
            return;
        }
        dialog.generator = generator.clone();
        dialog.sheets = sheets;
        dialog.error = None;
        dialog.pending = true;
        let center = dialog.center;
        let mut arguments = serde_json::to_value(&generator).unwrap_or_default();
        arguments["expected_selection_epoch"] = json!(self.selection.observed.epoch);
        if let Some((x, y, w, h)) = area {
            arguments["center"] = json!({"x": x + w / 2., "y": y + h / 2.});
            arguments["area_mm"] = json!([w, h]);
        } else if let Some(center) = center {
            arguments["center"] = json!(center);
        }
        // The reply may arrive later; `finish_generator` closes the dialog.
        self.dispatch_selection("generate", arguments, Transition::Composed);
        let queued = self
            .queued_selection
            .as_ref()
            .is_some_and(|queued| queued.dialog_create());
        if !queued && let Some(dialog) = self.generator.as_mut().filter(|d| d.pending) {
            dialog.pending = false;
            dialog.error = Some(std::mem::take(&mut self.message).shown);
        }
    }

    /// The marked area the open generator goes in: a hinge that fills a
    /// selected rectangle goes there instead.
    fn generator_area(&self) -> Option<(f64, f64, f64, f64)> {
        let fills = |dialog: &GeneratorDialog| dialog.center.is_some();
        self.selected_marked_rectangle()
            .filter(|_| !self.generator.as_ref().is_some_and(fills))
    }

    /// The one selected Rectangle's left, top, width and height mm, unless
    /// it is turned.
    fn selected_upright_rectangle(&self) -> Option<(f64, f64, f64, f64)> {
        let targets = &self.selection.observed.targets;
        let [lasercraft::composition::SelectionTarget::Shape { id }] = targets[..] else {
            return None;
        };
        let shape = self.document.shapes.iter().find(|s| s.id() == id)?;
        let Shape::Rectangle { transform, .. } = shape else {
            return None;
        };
        let bounds = lasercraft::controller::targets_bounds_in(&self.document, targets).ok()?;
        (transform.skew_x.abs() < 1e-9 && transform.skew_y.abs() < 1e-9).then_some((
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
        ))
    }

    /// The selected rectangular marked area (left, top, width, height) mm:
    /// a generator is placed inside it.
    pub(super) fn selected_marked_rectangle(&self) -> Option<(f64, f64, f64, f64)> {
        let id = self.marking.selected_area.as_deref()?;
        let area = self.marking.areas.iter().find(|area| area.id == id)?;
        let points: &[crate::marking_ui::Point; 2] = match area.shape {
            crate::marking_ui::Shape::Rectangle => area.points.as_slice().try_into().ok()?,
            _ => return None,
        };
        Some(crate::marking_ui::rectangle_mm(points))
    }

    /// Applies the generate command's reply: `None` when it was cancelled.
    pub(super) fn finish_generator(&mut self, ok: Option<bool>) {
        let Some(dialog) = self.generator.as_mut().filter(|d| d.pending) else {
            return;
        };
        dialog.pending = false;
        match ok {
            Some(true) => {
                let title = dialog.generator.title();
                let sheets = dialog.sheets;
                self.message = Notice::done(match &dialog.generator {
                    Generator::Box(p) if sheets > 1 && usize::from(p.sheet) < sheets => message!(
                        "{title} sheet {a} of {sheets} added, set to Cut. For the next one, \
                         add a sheet and open Box again",
                        title = title,
                        a = p.sheet,
                        sheets = sheets
                    ),
                    Generator::FitTest(_) => message!(
                        "{title} added: pieces set to Cut, labels to Score. Cut it in scrap and \
                         use the kerf of the pair that fits snugly",
                        title = title
                    ),
                    Generator::KerfTest(_) => message!(
                        "{title} added, set to Cut. Once it is cut, open {title} again and type the gap",
                        title = title
                    ),
                    Generator::SlotTest(_) => message!(
                        "{title} added: slots set to Cut, labels to Score. The slot a scrap of the \
                         sheet fits snugly gives the width to draw",
                        title = title
                    ),
                    _ => message!("{title} added, set to Cut; Undo removes it", title = title),
                });
                // Box opens again with these values, on the next sheet.
                if let Generator::Box(p) = &dialog.generator {
                    let next = usize::from(p.sheet) < sheets;
                    self.last_box = Some(BoxParams {
                        sheet: if next { p.sheet + 1 } else { 1 },
                        ..p.clone()
                    });
                }
                self.generator = None;
            }
            Some(false) => dialog.error = Some(std::mem::take(&mut self.message).shown),
            None => {}
        }
    }

    /// The Applications menu under the rail's Applications button.
    pub(super) fn applications_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Raised where its rows would run past the bottom of the window.
        const ROWS: f32 = 11.;
        let room = window.viewport_size().height - px(ROWS * 34. + 2. + 6.);
        let low = self.tool_top(9).is_some_and(|top| top > room);
        let mut menu = self
            .place_tool_menu(div().absolute(), 9, 158.)
            .when(low, |menu| menu.top(room.max(px(0.))))
            .w(px(158.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(5.))
            .flex()
            .flex_col()
            .id("applications-menu")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (id, label, generator) in [
            ("applications-material-test", "Material test", None),
            ("applications-nesting", "Smart nesting", None),
            ("applications-print-cut", "Print and cut", None),
            (
                "applications-box",
                "Box",
                Some(Generator::Box(self.last_box.clone().unwrap_or_default())),
            ),
            (
                "applications-hexagon",
                "Hexagon box",
                Some(Generator::Hexagon(HexagonParams::default())),
            ),
            (
                "applications-fit-test",
                "Joint fit test",
                Some(Generator::FitTest(FitTestParams::default())),
            ),
            (
                "applications-kerf-test",
                "Kerf test",
                Some(Generator::KerfTest(KerfTestParams::default())),
            ),
            (
                "applications-slot-test",
                "Slot test",
                Some(Generator::SlotTest(SlotTestParams::default())),
            ),
            (
                "applications-puzzle",
                "Puzzle",
                Some(Generator::Puzzle(PuzzleParams::default())),
            ),
            (
                "applications-tag",
                "Tag",
                Some(Generator::Tag(TagParams::default())),
            ),
            (
                "applications-hinge",
                "Living hinge",
                Some(Generator::Hinge(HingeParams::default())),
            ),
        ] {
            menu = menu.child(
                div()
                    .id(id)
                    .debug_selector(|| id.into())
                    .h(px(34.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(palette().accent_soft)))
                    .child(tr(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.applications_open = false;
                        match generator.clone() {
                            Some(generator) => this.open_generator(generator, window, cx),
                            None if id == "applications-nesting" => this.open_nesting(window, cx),
                            None if id == "applications-print-cut" => this.open_print_cut(),
                            None => this.open_material_test(false, window, cx),
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        div()
            .absolute()
            .inset_0()
            .id("applications-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.applications_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(menu)
    }

    /// The parts drawn to fit a strip of the dialog: cuts dark, labels light.
    fn generator_preview(parts: Vec<Part>) -> impl IntoElement {
        let lines: Vec<(bool, Vec<Vec<Mm>>)> = parts
            .iter()
            .filter_map(|part| {
                let contours = part.outline.world_layout_contours(Default::default());
                Some((part.operation == VectorOperation::Cut, contours.ok()?))
            })
            .collect();
        let points = || {
            lines
                .iter()
                .flat_map(|(_, contours)| contours.iter().flatten())
        };
        let (mut min, mut max) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
        for p in points() {
            (min.0, min.1) = (min.0.min(p.x), min.1.min(p.y));
            (max.0, max.1) = (max.0.max(p.x), max.1.max(p.y));
        }
        div()
            .debug_selector(|| "generator-preview".into())
            .h(px(150.))
            .border_1()
            .border_color(rgb(palette().border))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let (width, height) = (max.0 - min.0, max.1 - min.1);
                        let room = (
                            f64::from(f32::from(bounds.size.width)) - 12.,
                            f64::from(f32::from(bounds.size.height)) - 12.,
                        );
                        let scale = (room.0 / width.max(1e-6)).min(room.1 / height.max(1e-6));
                        let centre = bounds.center();
                        let at = |p: &Mm| {
                            point(
                                centre.x + px(((p.x - min.0 - width / 2.) * scale) as f32),
                                centre.y + px(((p.y - min.1 - height / 2.) * scale) as f32),
                            )
                        };
                        for (cut, contours) in &lines {
                            let mut path = PathBuilder::stroke(px(1.));
                            for contour in contours {
                                for (i, p) in contour.iter().enumerate() {
                                    match i {
                                        0 => path.move_to(at(p)),
                                        _ => path.line_to(at(p)),
                                    }
                                }
                            }
                            let colour = match cut {
                                true => palette().text,
                                false => palette().text_muted,
                            };
                            if let Ok(path) = path.build() {
                                window.paint_path(path, rgb(colour));
                            }
                        }
                    },
                )
                .size_full(),
            )
    }

    /// A switch on the box or hinge dialog, `generator-{key}`, and what a
    /// click does to the generator.
    fn generator_switch(
        &self,
        key: &'static str,
        label: &'static str,
        on: bool,
        change: impl Fn(&mut Generator) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = format!("generator-{key}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .px(px(10.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if on {
                palette().success
            } else {
                palette().border
            }))
            .cursor_pointer()
            .child(tr(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(dialog) = this.generator.as_mut() {
                    change(&mut dialog.generator);
                }
                cx.notify();
            }))
    }

    pub(super) fn generator_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.generator.as_ref().unwrap();
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.generator = None;
            cx.stop_propagation();
            cx.notify();
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(14.))
                .py(px(5.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .child(tr(label))
        };
        let (preview, refusal) = match self.generated(cx) {
            Ok((_, parts, _)) => (Some(Self::generator_preview(parts)), None),
            Err(refusal) => (None, Some(refusal)),
        };
        let mut grid = div().flex().flex_wrap().gap(px(8.));
        for (index, ((_, label), input)) in fields(&dialog.generator)
            .iter()
            .zip(&dialog.inputs)
            .enumerate()
        {
            grid = grid.child(
                div()
                    .w(px(180.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(field_label(tr(label), dialog.units)),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("generator-field-{index}"))
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(Input::new(input)),
                    ),
            );
        }
        let moving = MovingWindow::new("generator-panel");
        let panel = div()
            .w(px(420.))
            .p(px(18.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(12.))
            .id("generator-panel")
            // Its buttons can be reached in a small window too.
            .max_h_full()
            .overflow_y_scroll()
            .track_focus(&dialog.focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(14.))
                    .child(tr(dialog.generator.title()))
                    .map(|title| moving.title(18., title)),
            )
            .child(grid)
            .when_some(
                lid_mut(&mut dialog.generator.clone()).copied(),
                |panel, current| {
                    let mut row = div().flex().flex_wrap().gap(px(6.));
                    if let Generator::Box(p) = &dialog.generator {
                        let inner = |g: &mut Generator| {
                            if let Generator::Box(p) = g {
                                p.inner = !p.inner;
                            }
                        };
                        row = row.child(self.generator_switch(
                            "inner",
                            "Inside dimensions",
                            p.inner,
                            inner,
                            cx,
                        ));
                    }
                    // A hexagon box has a lid or an open top.
                    let choices = match &dialog.generator {
                        Generator::Box(_) => &LIDS[..],
                        _ => &LIDS[..2],
                    };
                    for &(lid, key, label) in choices {
                        let choose = move |g: &mut Generator| {
                            if let Some(choice) = lid_mut(g) {
                                *choice = lid;
                            }
                        };
                        row = row.child(self.generator_switch(
                            key,
                            label,
                            current == lid,
                            choose,
                            cx,
                        ));
                    }
                    panel.child(row)
                },
            )
            .when_some(
                match &dialog.generator {
                    Generator::Hinge(p) => Some(p.sideways),
                    _ => None,
                },
                |panel, current| {
                    let mut row = div().flex().gap(px(6.));
                    for (sideways, key, label) in [
                        (false, "hinge-upright", "Slits up and down"),
                        (true, "hinge-sideways", "Slits side to side"),
                    ] {
                        let choose = move |g: &mut Generator| {
                            if let Generator::Hinge(p) = g {
                                p.sideways = sideways;
                            }
                        };
                        let on = current == sideways;
                        row = row.child(self.generator_switch(key, label, on, choose, cx));
                    }
                    panel.child(row).child(
                        div()
                            .whitespace_normal()
                            .text_color(rgb(palette().text_muted))
                            .child(tr(
                                "The sheet bends around a line along the slits. Longer slits, \
                                 smaller gaps and closer columns bend more easily. If they \
                                 reach the edge of a part you also cut, put the hinge on its own \
                                 layer above the part's, so it is cut before the part comes loose.",
                            )),
                    )
                },
            )
            .children(preview)
            .children(self.kerf_section(cx))
            .when(dialog.center.is_some(), |panel| {
                panel.child(
                    div()
                        .debug_selector(|| "generator-rectangle".into())
                        .text_color(rgb(palette().text_muted))
                        .child(tr("Centred on the selected rectangle")),
                )
            })
            .when_some(self.generator_area(), |panel, (_, _, w, h)| {
                panel.child(
                    div()
                        .debug_selector(|| "generator-marked-area".into())
                        .text_color(rgb(palette().text_muted))
                        .child(t!(
                            "Fits inside the selected {w} × {h} mm marked area",
                            w = format!("{:.0}", w),
                            h = format!("{:.0}", h)
                        )),
                )
            })
            .when_some(refusal.or_else(|| dialog.error.clone()), |panel, error| {
                panel.child(div().text_color(rgb(palette().danger)).child(tr(error)))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button("generator-cancel", "Cancel")
                            .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                    )
                    .child(if dialog.pending {
                        button("generator-create", "Creating…").opacity(0.5)
                    } else {
                        button("generator-create", "Create").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.create_generated(cx);
                                cx.notify();
                            },
                        ))
                    }),
            );
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .id("generator-backdrop")
            .capture_action::<InputEscape>(cx.listener(move |this, _, _, cx| close(this, cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    close(this, cx);
                }
            }))
            .child(moving.window(panel))
    }
}
