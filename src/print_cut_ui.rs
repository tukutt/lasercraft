//! Print and Cut: pick two marks in the design, find both on the material with
//! the crosshair (a Line in Mark area), and move the design onto them. The fit
//! and its checks live in `lasercraft::print_and_cut`.
use super::pen_ui::{near, to_mm, to_px};
use super::*;
use lasercraft::model::Point;
use lasercraft::print_and_cut::{self, MarkFit};

/// Pointer reach of a mark, in pixels.
const REACH_PX: f32 = 10.;

pub(super) struct PrintCut {
    /// Up to two points of the design, in order.
    design: Vec<Point>,
    /// The points were marked on the material in the other order.
    swapped: bool,
    scale: bool,
    /// The marks an export of this sheet prints.
    printed: Vec<Point>,
    printed_revision: u64,
}

fn mark_colour(index: usize) -> u32 {
    if index == 0 {
        palette().accent
    } else {
        palette().success
    }
}

impl Studio {
    pub(super) fn open_print_cut(&mut self) {
        if self.scene != Scene::Editor {
            self.message = Notice::info("Return to the editor to use Print and cut");
            return;
        }
        self.change_draw_tool(Tool::Select);
        self.export_dialog = None;
        self.construction_panel = None;
        self.print_cut = Some(PrintCut {
            design: Vec::new(),
            swapped: false,
            scale: false,
            printed: self.document.registration_marks().unwrap_or_default(),
            printed_revision: self.metadata.revision,
        });
    }

    /// The two points marked on the material: the selected line of Mark area,
    /// or its last one.
    fn measured_marks(&self) -> Option<[Point; 2]> {
        let lines = || {
            let areas = self.marking.areas.iter();
            areas.filter(|area| area.shape == MarkingShape::Line)
        };
        let line = lines()
            .find(|area| self.marking.selected_area.as_ref() == Some(&area.id))
            .or_else(|| lines().next_back())?;
        let [a, b] = line.points.as_slice() else {
            return None;
        };
        let swapped = self.print_cut.as_ref().is_some_and(|p| p.swapped);
        let (a, b) = if swapped { (b, a) } else { (a, b) };
        Some([a, b].map(|p| Point { x: p.x, y: p.y }))
    }

    fn mark_fit(&self) -> Option<Result<MarkFit, String>> {
        let print_cut = self.print_cut.as_ref()?;
        let design = <[Point; 2]>::try_from(print_cut.design.as_slice()).ok()?;
        let measured = self.measured_marks()?;
        let fit = print_and_cut::fit(design, measured, print_cut.scale);
        Some(fit.map_err(|error| error.to_string()))
    }

    /// The nearest point worth marking within reach: a printed registration
    /// mark, the centre of an object, a node or the end of a line.
    fn mark_near(&self, position: (f32, f32), layout: drawing_ui::Layout) -> Point {
        let at = to_mm(layout, position);
        let distance = |p: &Point| (p.x - at.x).hypot(p.y - at.y);
        let printed = self.print_cut.iter().flat_map(|p| p.printed.clone());
        let drawn = self
            .document
            .shapes
            .iter()
            .filter(|shape| !self.document.is_hidden(shape.id()))
            .flat_map(|shape| {
                let (x, y, width, height) = shape.bounds();
                let centre = Point {
                    x: x + width / 2.,
                    y: y + height / 2.,
                };
                let nodes = lasercraft::node_edit::editable(shape).unwrap_or_default();
                let nodes = nodes.into_iter().flat_map(|contour| contour.nodes);
                std::iter::once(centre).chain(nodes.map(|node| node.point))
            });
        printed
            .chain(drawn)
            .filter(|p| near(to_px(layout, *p), position, REACH_PX))
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .unwrap_or(at)
    }

    /// A press on the bed; true while the panel is open. It picks the first
    /// and the second mark, or removes the one pressed.
    pub(crate) fn print_cut_mouse_down(
        &mut self,
        position: (f32, f32),
        layout: drawing_ui::Layout,
    ) -> bool {
        let Some(picked) = self.print_cut.as_ref().map(|p| p.design.clone()) else {
            return false;
        };
        let hit = picked
            .iter()
            .position(|&mark| near(to_px(layout, mark), position, REACH_PX));
        let mark = self.mark_near(position, layout);
        let Some(print_cut) = self.print_cut.as_mut() else {
            return false;
        };
        match hit {
            Some(hit) => {
                print_cut.design.remove(hit);
            }
            None if picked.len() < 2 => print_cut.design.push(mark),
            None => {
                self.message = Notice::info("Both marks are picked; click one to remove it");
            }
        }
        true
    }

    /// The picked marks, and small crosses where an export prints marks.
    pub(crate) fn print_cut_overlay(&self) -> Option<impl IntoElement + use<>> {
        let print_cut = self.print_cut.as_ref()?;
        let layout = current_layout(&self.drawing_layout)?;
        let picked = print_cut.design.clone();
        let printed = if print_cut.printed_revision == self.metadata.revision {
            print_cut.printed.clone()
        } else {
            Vec::new()
        };
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let mut block = |p: Point, width: f32, height: f32, colour: u32| {
                        let (x, y) = to_px(layout, p);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(x - width / 2.), px(y - height / 2.)),
                                size(px(width), px(height)),
                            ),
                            rgb(colour),
                        ));
                    };
                    for &mark in &printed {
                        block(mark, 11., 1., palette().text_muted);
                        block(mark, 1., 11., palette().text_muted);
                    }
                    for (index, &mark) in picked.iter().enumerate() {
                        block(mark, 21., 3., mark_colour(index));
                        block(mark, 3., 21., mark_colour(index));
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }

    fn apply_print_cut(&mut self) {
        let Some(Ok(fit)) = self.mark_fit() else {
            return;
        };
        let (Some(print_cut), Some(measured)) = (&self.print_cut, self.measured_marks()) else {
            return;
        };
        let arguments = json!({
            "design": print_cut.design,
            "measured": measured,
            "scale": print_cut.scale,
        });
        let units = self.display_units;
        self.pen_command("align_to_marks", arguments, move |studio| {
            studio.print_cut = None;
            studio.message = Notice::done(message!(
                "Design aligned: turned {a}°, marks {b} {c} off · Undo puts it back",
                a = format!("{:.2}", fit.rotation_degrees),
                b = units.format_length(fit.error_mm),
                c = units.label()
            ));
        });
    }

    pub(super) fn print_cut_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let print_cut = self.print_cut.as_ref()?;
        let units = self.display_units;
        let length = |mm: f64| units.format_length((mm * 100.).round() / 100.);
        let place = |p: Point| format!("X {} Y {}", length(p.x), length(p.y));
        let muted = |text: String| {
            div()
                .text_color(rgb(palette().text_muted))
                .whitespace_normal()
                .child(tr(text))
        };
        let button = |id: &'static str, label: &'static str, enabled: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .when(enabled, |button| button.cursor_pointer())
                .when(!enabled, |button| {
                    button.text_color(rgb(palette().text_muted))
                })
                .child(tr(label))
        };
        let marks = |points: &[Point], missing: &str| {
            let rows = (0..2).map(|index| {
                let text = points.get(index).map_or(tr_text(missing), |&p| place(p));
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(8.)).bg(rgb(mark_colour(index))))
                    .child(t!("Mark {a}", a = index + 1))
                    .child(muted(text))
            });
            div().flex().flex_col().gap(px(2.)).children(rows)
        };
        let measured = self.measured_marks();
        let fit = self.mark_fit();
        let ready = matches!(fit, Some(Ok(_)));
        let result = fit.map(|fit| match fit {
            Err(error) => div()
                .debug_selector(|| "print-cut-refused".into())
                .p(px(6.))
                .rounded(px(4.))
                .bg(rgb(palette().danger_soft))
                .whitespace_normal()
                .child(tr(error)),
            Ok(fit) => {
                let difference = fit.measured_distance_mm - fit.design_distance_mm;
                let left = if print_cut.scale {
                    t!("Scaled to {a}%", a = format!("{:.2}", fit.scale * 100.))
                } else {
                    t!(
                        "{a} {b} off at each mark",
                        a = length(fit.error_mm),
                        b = units.label()
                    )
                };
                div()
                    .debug_selector(|| "print-cut-result".into())
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(t!(
                        "Distance {a} {b} in the design, {c} measured ({d}{e})",
                        a = length(fit.design_distance_mm),
                        b = units.label(),
                        c = length(fit.measured_distance_mm),
                        d = if difference < 0. { "-" } else { "+" },
                        e = length(difference.abs())
                    ))
                    .child(t!("Turn {a}°", a = format!("{:.2}", fit.rotation_degrees)))
                    .child(left)
            }
        });
        let scale = print_cut.scale;
        let both = measured.is_some();
        let moving = MovingWindow::new("print-cut-panel");
        div()
            .debug_selector(|| "print-cut-panel".into())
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
            .child(moving.title(8., div().child(tr("Print and cut"))))
            .child(muted(
                "1. Click two marks of the design, far apart. Small crosses are the registration marks an export prints. Scroll to move the bed from under this panel."
                    .into(),
            ))
            .child(marks(&print_cut.design, "click it on the bed"))
            .child(muted(
                "2. Mark the same two points on the material with the crosshair, in the same order."
                    .into(),
            ))
            .child(marks(
                measured.as_ref().map_or(&[], |marks| marks.as_slice()),
                "not marked yet",
            ))
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(button("print-cut-mark", "Mark with the crosshair", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.marking.selected_shape = MarkingShape::Line;
                            this.open_mark_area(cx);
                            cx.notify();
                        }),
                    ))
                    .child(button("print-cut-swap", "Swap", both).when(both, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| {
                            if let Some(print_cut) = this.print_cut.as_mut() {
                                print_cut.swapped ^= true;
                            }
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr("Scale to the measured distance"))
                    .child(
                        button("print-cut-scale", if scale { "On" } else { "Off" }, true).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(print_cut) = this.print_cut.as_mut() {
                                    print_cut.scale ^= true;
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .children(result)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .child(button("print-cut-cancel", "Cancel", true).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.print_cut = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        button("print-cut-align", "Align the design", ready).when(ready, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| {
                                this.apply_print_cut();
                                cx.notify();
                            }))
                        }),
                    ),
            )
            .map(|window| Some(moving.window(window)))
    }
}
