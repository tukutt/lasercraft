//! Smart nesting dialog (Applications ▸ Smart nesting): the area (the whole
//! bed by default, or a box dragged on the canvas with "Select nesting area"),
//! spacing, mode, direction and Auto-Rotate for the current selection. Packing
//! lives in the engine's `nest_targets`.
use super::*;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::app_preferences::decimal;
use lasercraft::composition::TargetBounds;
use lasercraft::model::Point as BedPoint;
use lasercraft::nesting::{NestDirection, NestMode};

/// A dragged area smaller than this (mm) either way is a click, not an area.
const MIN_AREA_MM: f64 = 1.;

const FIELDS: [&str; 6] = [
    "Area X (mm)",
    "Area Y (mm)",
    "Area width (mm)",
    "Area height (mm)",
    "Spacing (mm)",
    "Number of each",
];

pub(super) struct NestingDialog {
    /// Area X, Y, width, height, then spacing, then copies.
    pub inputs: Vec<Entity<InputState>>,
    pub direction: NestDirection,
    pub mode: NestMode,
    pub rotate: bool,
    /// Set while nesting inside a selected shape instead of a box.
    pub sheet: Option<sheet_nesting_ui::SheetNest>,
    /// The dialog is hidden while the area is dragged on the canvas: `Some`
    /// with the drag's ends in bed millimetres once it has started.
    pub picking: Option<Option<(BedPoint, BedPoint)>>,
    focus: FocusHandle,
    pub error: Option<String>,
    /// Nest was sent and its reply hasn't arrived yet.
    pub pending: bool,
}

impl Studio {
    pub(super) fn open_nesting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.composition_enabled(CompositionAction::Duplicate) {
            self.message = Notice::info("Select the artwork to nest first");
            return;
        }
        let inputs = [
            0.,
            0.,
            self.document.width_mm,
            self.document.height_mm,
            1.,
            1.,
        ]
        .map(|value| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(format!("{value}"), window, cx);
                state
            })
        })
        .to_vec();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.nesting = Some(NestingDialog {
            inputs,
            direction: NestDirection::Horizontal,
            mode: NestMode::Standard,
            rotate: false,
            sheet: None,
            picking: None,
            focus,
            error: None,
            pending: false,
        });
    }

    /// The command the dialog's choices make, and its arguments.
    fn nesting_command(&self, cx: &App) -> Result<(&'static str, serde_json::Value), String> {
        let dialog = self.nesting.as_ref().ok_or("The dialog is closed")?;
        if dialog.sheet.is_some() {
            let options = self.sheet_nest_options(cx)?;
            return Ok((
                "nest_in_shape",
                json!({
                    "targets": self.selection.observed.targets,
                    "sheet": options.sheet,
                    "spacing_mm": options.spacing_mm,
                    "rotate": options.rotate,
                    "direction": options.direction,
                    "copies": options.copies.unwrap_or(1),
                    "fill": options.copies.is_none(),
                    "expected_selection_epoch": self.selection.observed.epoch,
                }),
            ));
        }
        let area = self.nesting_area(cx);
        let spacing: Option<f64> = decimal(dialog.inputs[4].read(cx).value().trim())
            .parse()
            .ok();
        let (Some(area), Some(spacing)) = (area, spacing) else {
            return Err("Enter numbers for the area and spacing".into());
        };
        Ok((
            "nest_targets",
            json!({
                "targets": self.selection.observed.targets,
                "area": {"x": area.x, "y": area.y, "width": area.width, "height": area.height},
                "spacing_mm": spacing,
                "rotate": dialog.rotate,
                "direction": dialog.direction,
                "mode": dialog.mode,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
        ))
    }

    fn start_nesting(&mut self, cx: &mut Context<Self>) {
        let command = self.nesting_command(cx);
        let Some(dialog) = self.nesting.as_mut().filter(|d| !d.pending) else {
            return;
        };
        let (action, arguments) = match command {
            Ok(command) => command,
            Err(reason) => {
                dialog.error = Some(reason);
                return;
            }
        };
        if self.queued_selection.is_some() || self.queued_history.is_some() {
            dialog.error = Some("Wait for the current edit to finish, then Start again".into());
            return;
        }
        dialog.error = None;
        dialog.pending = true;
        // The reply may arrive later; `finish_nesting` closes the dialog.
        self.dispatch_selection(action, arguments, Transition::Aligned);
        let queued = self
            .queued_selection
            .as_ref()
            .is_some_and(|queued| queued.dialog_create());
        if !queued && let Some(dialog) = self.nesting.as_mut().filter(|d| d.pending) {
            dialog.pending = false;
            dialog.error = Some(std::mem::take(&mut self.message).shown);
        }
    }

    /// Applies the nest command's reply (ok, result): `None` when it was cancelled.
    pub(super) fn finish_nesting(&mut self, reply: Option<(bool, Option<serde_json::Value>)>) {
        let Some(dialog) = self.nesting.as_mut().filter(|d| d.pending) else {
            return;
        };
        dialog.pending = false;
        match reply {
            Some((true, result)) => {
                let result = result.unwrap_or_default();
                let count = |key: &str| result[key].as_array().map_or(0, Vec::len);
                let objects = |n: usize| {
                    if n == 1 {
                        "1 object".to_string()
                    } else {
                        format!("{n} objects")
                    }
                };
                let mut message = message!(
                    "Nested {a} using {b}% of the area",
                    a = objects(count("placed")),
                    b = format!(
                        "{:.0}",
                        result["utilisation_percent"].as_f64().unwrap_or(0.)
                    )
                );
                match count("unplaced") {
                    0 => {}
                    1 => message.push("; 1 object did not fit and stayed where it was"),
                    n => message.push(message!(
                        "; {n} objects did not fit and stayed where they were",
                        n = n
                    )),
                }
                let missing: u64 = (result["missing"].as_array().into_iter().flatten())
                    .filter_map(|part| part["count"].as_u64())
                    .sum();
                if missing > 0 {
                    message.push(message!("; no room for {missing} more", missing = missing));
                }
                self.message = Notice::done(message);
                self.nesting = None;
            }
            Some((false, _)) => dialog.error = Some(std::mem::take(&mut self.message).shown),
            None => {}
        }
    }

    /// The area fields as a box, when all four read as numbers.
    fn nesting_area(&self, cx: &App) -> Option<TargetBounds> {
        let dialog = self.nesting.as_ref()?;
        let v: Vec<f64> = dialog.inputs[..4]
            .iter()
            .map(|input| decimal(input.read(cx).value().trim()).parse().ok())
            .collect::<Option<_>>()?;
        Some(TargetBounds {
            x: v[0],
            y: v[1],
            width: v[2],
            height: v[3],
        })
    }

    fn set_nesting_area(&mut self, area: [f64; 4], window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = &self.nesting {
            for (input, value) in dialog.inputs.iter().zip(area) {
                input.update(cx, |state, cx| {
                    state.set_value(format!("{value}"), window, cx)
                });
            }
        }
    }

    /// One left-button event while the area is dragged on the canvas: the
    /// press starts the box, moves follow it, and the release fills the area
    /// fields (to 0.1 mm, inside the bed) and brings the dialog back.
    fn nesting_pick(
        &mut self,
        phase: measure_ui::Pointer,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (bed_w, bed_h) = (self.document.width_mm, self.document.height_mm);
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return;
        };
        let Some(picking) = self.nesting.as_mut().and_then(|d| d.picking.as_mut()) else {
            return;
        };
        let at = BedPoint {
            x: f64::from((f32::from(position.x) - layout.origin.0) / layout.scale).clamp(0., bed_w),
            y: f64::from((f32::from(position.y) - layout.origin.1) / layout.scale).clamp(0., bed_h),
        };
        match (phase, picking.as_mut()) {
            (measure_ui::Pointer::Down, _) => *picking = Some((at, at)),
            (measure_ui::Pointer::Move, Some((_, end))) => *end = at,
            (measure_ui::Pointer::Up, Some(&mut (start, _))) => {
                let tenth = |v: f64| (v * 10.).round() / 10.;
                let (x0, y0) = (tenth(start.x.min(at.x)), tenth(start.y.min(at.y)));
                let (x1, y1) = (
                    tenth(start.x.max(at.x)).min(bed_w),
                    tenth(start.y.max(at.y)).min(bed_h),
                );
                if x1 - x0 < MIN_AREA_MM || y1 - y0 < MIN_AREA_MM {
                    *picking = None;
                    self.message = Notice::info("Drag a box on the canvas for the nesting area");
                    return;
                }
                let dialog = self.nesting.as_mut().unwrap();
                dialog.picking = None;
                dialog.error = None;
                dialog.focus.focus(window, cx);
                self.set_nesting_area([x0, y0, tenth(x1 - x0), tenth(y1 - y0)], window, cx);
            }
            _ => {}
        }
    }

    /// The nesting area's outline on the canvas, in window pixels.
    fn nesting_area_outline(&self, area: Option<TargetBounds>) -> Option<impl IntoElement> {
        let layout = current_layout(&self.drawing_layout)?;
        let a = area.filter(|a| a.width > 0. && a.height > 0.)?;
        let corner = |x: f64, y: f64| {
            point(
                px(layout.origin.0 + x as f32 * layout.scale),
                px(layout.origin.1 + y as f32 * layout.scale),
            )
        };
        let corners = [
            corner(a.x, a.y),
            corner(a.x + a.width, a.y),
            corner(a.x + a.width, a.y + a.height),
            corner(a.x, a.y + a.height),
        ];
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let mut path = PathBuilder::stroke(px(1.5));
                    path.move_to(corners[0]);
                    for &c in &corners[1..] {
                        path.line_to(c);
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(palette().accent));
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }

    /// While the area is picked the dialog steps aside: the canvas shows the
    /// area being dragged under a hint, Escape or Cancel goes back.
    fn nesting_pick_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let dialog = self.nesting.as_ref().unwrap();
        let dragged = dialog.picking.flatten().map(|(a, b)| TargetBounds {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            width: (a.x - b.x).abs(),
            height: (a.y - b.y).abs(),
        });
        let back = |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(dialog) = &mut this.nesting {
                dialog.picking = None;
            }
            cx.stop_propagation();
            cx.notify();
        };
        let pointer = |phase| {
            move |this: &mut Self,
                  position: Point<Pixels>,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                this.nesting_pick(phase, position, window, cx);
                cx.stop_propagation();
                cx.notify();
            }
        };
        let (down, moved, up) = (
            pointer(measure_ui::Pointer::Down),
            pointer(measure_ui::Pointer::Move),
            pointer(measure_ui::Pointer::Up),
        );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .cursor_crosshair()
            // The window's own id, so that it comes back where it was moved.
            .id("nesting-backdrop")
            .child(MovingWindow::new("nesting-panel").window(div()))
            .debug_selector(|| "nesting-pick".into())
            .track_focus(&dialog.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, w, cx| down(this, e.position, w, cx)),
            )
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, w, cx| {
                if e.pressed_button == Some(MouseButton::Left) {
                    moved(this, e.position, w, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseUpEvent, w, cx| up(this, e.position, w, cx)),
            )
            .capture_action::<InputEscape>(cx.listener(move |this, _, _, cx| back(this, cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    back(this, cx);
                }
            }))
            .children(self.nesting_area_outline(dragged))
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(rgb(palette().panel))
                            .border_1()
                            .border_color(rgb(palette().accent))
                            .text_size(px(12.))
                            .child(tr("Drag a box on the canvas for the nesting area"))
                            .child(
                                div()
                                    .id("nesting-pick-cancel")
                                    .debug_selector(|| "nesting-pick-cancel".into())
                                    .text_color(rgb(palette().accent))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| back(this, cx)))
                                    .child(tr("Cancel")),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn nesting_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let dialog = self.nesting.as_ref().unwrap();
        if dialog.picking.is_some() {
            return self.nesting_pick_overlay(cx);
        }
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.nesting = None;
            cx.stop_propagation();
            cx.notify();
        };
        let button = |id: &'static str, label: &'static str, chosen: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(12.))
                .py(px(4.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(if chosen {
                    palette().accent
                } else {
                    palette().border
                }))
                .when(chosen, |b| b.bg(rgb(palette().accent_soft)))
                .cursor_pointer()
                .child(tr(label))
        };
        let mut grid = div().flex().flex_wrap().gap(px(8.));
        let in_shape = dialog.sheet.is_some();
        let fill = dialog.sheet.as_ref().is_some_and(|nest| nest.fill);
        for (index, (label, input)) in FIELDS.iter().zip(&dialog.inputs).enumerate() {
            let shown = match index {
                0..=3 => !in_shape,
                5 => in_shape && !fill,
                _ => true,
            };
            if !shown {
                continue;
            }
            grid = grid.child(
                div()
                    .w(px(150.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(tr(*label)),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("nesting-field-{index}"))
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(stepped_input(
                                format!("nesting-step-{index}"),
                                input,
                                NumberStep::number(0., 1e4).live(),
                                cx,
                            )),
                    ),
            );
        }
        let mut options = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(tr("Direction"));
        for (direction, id, label) in [
            (
                NestDirection::Horizontal,
                "nesting-horizontal",
                "Horizontal",
            ),
            (NestDirection::Vertical, "nesting-vertical", "Vertical"),
        ] {
            options = options.child(button(id, label, dialog.direction == direction).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(dialog) = &mut this.nesting {
                        dialog.direction = direction;
                    }
                    cx.notify();
                }),
            ));
        }
        let mut modes = div().flex().items_center().gap(px(6.)).child(tr("Mode"));
        for (mode, id, label) in [
            (NestMode::Standard, "nesting-standard", "Standard"),
            (NestMode::Compact, "nesting-compact", "Compact"),
            (NestMode::Matrix, "nesting-matrix", "Matrix"),
        ] {
            modes = modes.child(button(id, label, dialog.mode == mode).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(dialog) = &mut this.nesting {
                        dialog.mode = mode;
                    }
                    cx.notify();
                },
            )));
        }
        let area = div()
            .flex()
            .gap(px(8.))
            .child(
                button("nesting-pick-area", "Select nesting area", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(dialog) = &mut this.nesting {
                            dialog.picking = Some(None);
                            dialog.error = None;
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                button("nesting-whole-bed", "Whole bed", false).on_click(cx.listener(
                    |this, _, window, cx| {
                        let bed = [0., 0., this.document.width_mm, this.document.height_mm];
                        this.set_nesting_area(bed, window, cx);
                        cx.notify();
                    },
                )),
            );
        options = options.child(
            button("nesting-rotate", "Auto-Rotate", dialog.rotate).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(dialog) = &mut this.nesting {
                        dialog.rotate = !dialog.rotate;
                    }
                    cx.notify();
                },
            )),
        );
        let moving = MovingWindow::new("nesting-panel");
        let panel = div()
            .w(px(340.))
            .p(px(18.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(12.))
            .id("nesting-panel")
            // Its buttons can be reached in a small window too.
            .max_h_full()
            .overflow_y_scroll()
            .track_focus(&dialog.focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(moving.title(18., div().text_size(px(14.)).child(tr("Smart nesting"))))
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Packs the selected objects into the area, the whole bed by default. Standard packs their boxes, Compact their outlines so they fit into each other's gaps, Matrix lines them up in rows. Objects that don't fit stay where they are. A selected closed shape can be filled instead, with copies.")),
            )
            .child(self.sheet_nest_rows(button, cx))
            .child(grid)
            .when(!in_shape, |panel| panel.child(area).child(modes))
            .child(options)
            .when_some(self.sheet_preview_note(), |panel, note| {
                let (color, note) = match note {
                    Ok(note) => (palette().text_muted, note),
                    Err(reason) => (palette().danger, reason),
                };
                panel.child(div().text_color(rgb(color)).child(tr(note)))
            })
            .when_some(dialog.error.clone(), |panel, error| {
                panel.child(div().text_color(rgb(palette().danger)).child(tr(error)))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button("nesting-cancel", "Cancel", false)
                            .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                    )
                    .child(if dialog.pending {
                        button("nesting-start", "Nesting…", false).opacity(0.5)
                    } else {
                        button("nesting-start", "Start nesting", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.start_nesting(cx);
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
            // Beside the canvas, so the preview stays in sight.
            .when(in_shape, |el| el.justify_end().pr(px(12.)))
            .occlude()
            .id("nesting-backdrop")
            .capture_action::<InputEscape>(cx.listener(move |this, _, _, cx| close(this, cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    close(this, cx);
                }
            }))
            .children(self.nesting_area_outline(self.nesting_area(cx).filter(|_| !in_shape)))
            .children(self.sheet_preview_overlay())
            .child(moving.window(panel))
            .into_any_element()
    }
}
