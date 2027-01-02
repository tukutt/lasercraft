//! Construction lines on the bed: dragged out of the rulers, moved, drawn, and
//! listed in a panel where their position and angle are typed. The lines live
//! in `lasercraft::construction`; every change is one `set_construction_lines`.
use super::*;
use lasercraft::construction::{ConstructionLine, MAX_LINES};

const LINE: u32 = 0x2f9bd8;

/// A line under the pointer: a new one from a ruler, or the `index`th.
pub(super) struct LineDrag {
    line: ConstructionLine,
    index: Option<usize>,
    moved: bool,
}

pub(super) struct ConstructionPanel {
    /// The line in the fields, by place and value: once it is changed
    /// elsewhere the fields no longer speak of it.
    editing: Option<(usize, ConstructionLine)>,
    /// Angle, X and Y.
    pub fields: [Entity<InputState>; 3],
    _enter: Vec<Subscription>,
}

fn title(line: &ConstructionLine, units: DisplayUnits) -> String {
    let length = |mm: f64| units.format_length((mm * 1000.).round() / 1000.);
    match line.angle_degrees {
        0. => t!("Horizontal · Y {a}", a = length(line.y)),
        90. => t!("Vertical · X {a}", a = length(line.x)),
        angle => t!(
            "{a}° · X {b} Y {c}",
            a = (angle * 1000.).round() / 1000.,
            b = length(line.x),
            c = length(line.y)
        ),
    }
}

impl Studio {
    fn set_construction_lines(&mut self, lines: Vec<ConstructionLine>, done: &'static str) {
        self.pen_command(
            "set_construction_lines",
            json!({"lines": lines}),
            move |studio| studio.message = Notice::done(done),
        );
    }

    /// Remove the line the menu was opened on, or every line.
    pub(super) fn remove_construction_lines(&mut self, all: bool) {
        let target = self.construction_menu.take();
        let mut lines = self.document.construction.lines.clone();
        match target {
            _ if all => lines.clear(),
            Some(index) if index < lines.len() => {
                lines.remove(index);
            }
            _ => return,
        }
        self.set_construction_lines(
            lines,
            if all {
                "Construction lines removed"
            } else {
                "Construction line removed"
            },
        );
    }

    /// Start dragging a new line out of a ruler.
    pub(super) fn begin_ruler_drag(&mut self, line: ConstructionLine, position: (f32, f32)) {
        self.line_drag = Some(LineDrag {
            line,
            index: None,
            moved: false,
        });
        self.move_line_drag(position);
    }
    /// Start moving the line at a window position, if there is one to move.
    pub(super) fn begin_line_drag(&mut self, position: (f32, f32)) -> bool {
        let Some(index) = self.construction_line_at(position) else {
            return false;
        };
        if self.document.construction.locked {
            return false;
        }
        self.line_drag = Some(LineDrag {
            line: self.document.construction.lines[index],
            index: Some(index),
            moved: false,
        });
        true
    }
    pub(super) fn move_line_drag(&mut self, (x, y): (f32, f32)) {
        let (Some(layout), Some(drag)) = (
            current_layout(&self.drawing_layout),
            self.line_drag.as_mut(),
        ) else {
            return;
        };
        let line = &mut drag.line;
        if line.angle_degrees != 0. {
            line.x = f64::from((x - layout.origin.0) / layout.scale);
        }
        if line.angle_degrees != 90. {
            line.y = f64::from((y - layout.origin.1) / layout.scale);
        }
        drag.moved = true;
    }
    /// Drop the dragged line; off the bed, as on a ruler, it is removed.
    pub(super) fn finish_line_drag(&mut self, position: (f32, f32)) {
        if self.line_drag.as_ref().is_some_and(|drag| drag.moved) {
            self.move_line_drag(position);
        }
        let Some(drag) = self.line_drag.take().filter(|drag| drag.moved) else {
            return;
        };
        let line = drag.line;
        // A horizontal line's X says nothing about where it was dropped.
        let on_bed = (line.angle_degrees == 0. || (0. ..=self.document.width_mm).contains(&line.x))
            && (line.angle_degrees == 90. || (0. ..=self.document.height_mm).contains(&line.y));
        let mut lines = self.document.construction.lines.clone();
        let done = match drag.index {
            Some(index) if index < lines.len() => {
                if on_bed {
                    lines[index] = line;
                    "Construction line moved"
                } else {
                    lines.remove(index);
                    "Construction line removed"
                }
            }
            None if on_bed && self.can_add_line() => {
                lines.push(line);
                "Construction line added"
            }
            _ => return,
        };
        self.set_construction_lines(lines, done);
    }
    /// Says why a line cannot be added.
    fn can_add_line(&mut self) -> bool {
        let construction = &self.document.construction;
        let refusal = if construction.locked {
            "Construction lines are locked; unlock them in View > Construction lines"
        } else if construction.hidden {
            "Construction lines are hidden; show them in View > Construction lines"
        } else if construction.lines.len() >= MAX_LINES {
            "This sheet has all the construction lines it can hold"
        } else {
            return true;
        };
        self.message = Notice::info(refusal);
        false
    }
    /// The visible line within 3 pixels of a window position on the bed.
    pub(super) fn construction_line_at(&self, (x, y): (f32, f32)) -> Option<usize> {
        let layout = current_layout(&self.drawing_layout)?;
        let mm = |at: f32, origin: f32| f64::from((at - origin) / layout.scale);
        let at = lasercraft::model::Point {
            x: mm(x, layout.origin.0),
            y: mm(y, layout.origin.1),
        };
        let lines = self.document.construction.visible();
        lines.iter().position(|line| {
            let (dx, dy) = line.offset_from(at);
            dx.hypot(dy) * f64::from(layout.scale) <= 3.
        })
    }

    /// The visible lines and the one being dragged, over the bed.
    pub(super) fn construction_overlay(
        &self,
        viewport: Viewport,
    ) -> Option<impl IntoElement + use<>> {
        let dragged = self.line_drag.as_ref();
        let editing = self.edited_line().map(|(index, _)| index);
        let lines: Vec<(ConstructionLine, bool)> = self
            .document
            .construction
            .visible()
            .iter()
            .enumerate()
            .filter(|(index, _)| dragged.and_then(|drag| drag.index) != Some(*index))
            .map(|(index, line)| (*line, editing == Some(index)))
            .chain(dragged.map(|drag| (drag.line, true)))
            .collect();
        if lines.is_empty() {
            return None;
        }
        let (width, height) = (self.document.width_mm, self.document.height_mm);
        Some(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    for (line, strong) in &lines {
                        let Some((from, to)) = line.within(width, height) else {
                            continue;
                        };
                        let at = |p: lasercraft::model::Point| {
                            bounds.origin + point(px(viewport.x(p.x)), px(viewport.x(p.y)))
                        };
                        let mut path = PathBuilder::stroke(px(if *strong { 2. } else { 1. }));
                        path.move_to(at(from));
                        path.line_to(at(to));
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(LINE));
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }

    pub(super) fn toggle_construction_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.construction_panel.take().is_some() {
            return;
        }
        self.export_dialog = None;
        self.print_cut = None;
        let fields = std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx)));
        let enter = fields.iter().map(|field| {
            cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.apply_line_fields(cx);
                    cx.notify();
                }
            })
        });
        self.construction_panel = Some(ConstructionPanel {
            editing: None,
            _enter: enter.collect(),
            fields,
        });
    }
    /// Open the panel on the line the menu was opened on.
    pub(super) fn edit_construction_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.construction_menu.take();
        if self.construction_panel.is_none() {
            self.toggle_construction_panel(window, cx);
        }
        if let Some((index, line)) =
            index.and_then(|index| Some((index, *self.document.construction.lines.get(index)?)))
        {
            self.show_line_fields(index, line, window, cx);
        }
    }
    fn show_line_fields(
        &mut self,
        index: usize,
        line: ConstructionLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let units = self.display_units;
        let Some(panel) = self.construction_panel.as_mut() else {
            return;
        };
        panel.editing = Some((index, line));
        let angle = (line.angle_degrees * 1000.).round() / 1000.;
        let texts = [
            angle.to_string(),
            units.format_length(line.x),
            units.format_length(line.y),
        ];
        for (field, text) in panel.fields.iter().zip(texts) {
            field.update(cx, |state, cx| state.set_value(text, window, cx));
        }
    }
    /// The line the fields speak of, while it is still as they showed it.
    fn edited_line(&self) -> Option<(usize, ConstructionLine)> {
        let (index, line) = self.construction_panel.as_ref()?.editing?;
        (self.document.construction.lines.get(index) == Some(&line)).then_some((index, line))
    }
    fn add_construction_line(
        &mut self,
        angle_degrees: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_add_line() {
            return;
        }
        let line = ConstructionLine {
            x: self.document.width_mm / 2.,
            y: self.document.height_mm / 2.,
            angle_degrees,
        };
        let mut lines = self.document.construction.lines.clone();
        lines.push(line);
        self.show_line_fields(lines.len() - 1, line, window, cx);
        self.set_construction_lines(lines, "Construction line added");
    }
    fn apply_line_fields(&mut self, cx: &mut Context<Self>) {
        let Some((index, _)) = self.edited_line() else {
            return;
        };
        let units = self.display_units;
        let Some(panel) = self.construction_panel.as_mut() else {
            return;
        };
        let text = |at: usize| panel.fields[at].read(cx).value().trim().to_string();
        let angle = text(0).replace(',', ".").parse::<f64>().ok();
        let (Some(angle_degrees), Some(x), Some(y)) = (
            angle.filter(|angle| angle.is_finite()),
            units.parse_length(&text(1)),
            units.parse_length(&text(2)),
        ) else {
            self.message = Notice::error("Enter numbers for the angle, X and Y");
            return;
        };
        let line = ConstructionLine {
            x,
            y,
            angle_degrees,
        }
        .normalized();
        panel.editing = Some((index, line));
        let mut lines = self.document.construction.lines.clone();
        lines[index] = line;
        self.set_construction_lines(lines, "Construction line changed");
    }
    pub(super) fn typing_construction_line(&self, window: &Window, cx: &App) -> bool {
        self.construction_panel.as_ref().is_some_and(|panel| {
            let mut fields = panel.fields.iter();
            fields.any(|field| field.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    pub(super) fn construction_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let panel = self.construction_panel.as_ref()?;
        let units = self.display_units;
        let construction = &self.document.construction;
        let (hidden, locked) = (construction.hidden, construction.locked);
        let editing = self.edited_line().map(|(index, _)| index);
        let button = |id: String, label: &'static str| {
            let selector = id.clone();
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .cursor_pointer()
                .child(tr(label))
        };
        let add = |id: &str, label, angle: f64| {
            button(format!("construction-add-{id}"), label).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.add_construction_line(angle, window, cx);
                    cx.notify();
                },
            ))
        };
        let toggle = |id: &str, label, on: bool, field: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(tr(label))
                .child(
                    button(format!("construction-{id}"), if on { "On" } else { "Off" }).on_click(
                        cx.listener(move |this, _, _, cx| {
                            // "Show" is on while `hidden` is off.
                            let value = if field == "hidden" { on } else { !on };
                            this.pen_command(
                                "set_construction_lines",
                                json!({field: value}),
                                |_| {},
                            );
                            cx.notify();
                        }),
                    ),
                )
        };
        let rows = construction.lines.iter().enumerate().map(|(index, line)| {
            let line = *line;
            let selector = format!("construction-line-{index}");
            div()
                .flex()
                .items_center()
                .justify_between()
                .rounded(px(4.))
                .when(editing == Some(index), |row| {
                    row.bg(rgb(palette().accent_soft))
                })
                .child(
                    div()
                        .id(("construction-line", index))
                        .debug_selector(move || selector.clone())
                        .flex_1()
                        .p(px(3.))
                        .cursor_pointer()
                        .child(title(&line, units))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_line_fields(index, line, window, cx);
                            cx.notify();
                        })),
                )
                .when(!locked, |row| {
                    row.child(
                        button(format!("construction-remove-{index}"), "×").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.construction_menu = Some(index);
                                this.remove_construction_lines(false);
                                cx.notify();
                            },
                        )),
                    )
                })
        });
        let fields = (editing.is_some() && !locked).then(|| {
            let field = |at: usize, label: String| {
                div()
                    .flex_1()
                    .debug_selector(move || format!("construction-field-{at}"))
                    .child(tr(label))
                    .child(Input::new(&panel.fields[at]))
            };
            div()
                .flex()
                .items_end()
                .gap(px(4.))
                .child(field(0, "Angle °".into()))
                .child(field(1, format!("X {}", units.label())))
                .child(field(2, format!("Y {}", units.label())))
                .child(
                    button("construction-apply".into(), "Set").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.apply_line_fields(cx);
                            cx.notify();
                        },
                    )),
                )
        });
        let moving = MovingWindow::new("construction-panel");
        div()
            .debug_selector(|| "construction-panel".into())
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr("Construction lines"))
                    .child(
                        button("construction-close".into(), "Close")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.construction_panel = None;
                                cx.notify();
                            })),
                    )
                    .map(|title| moving.title(8., title)),
            )
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .whitespace_normal()
                    .child(tr("Lines to draw against. Objects snap to them; they are never processed or exported. You can also drag one out of a ruler.")),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(add("horizontal", "Horizontal", 0.))
                    .child(add("vertical", "Vertical", 90.))
                    .child(add("angled", "At an angle", 45.)),
            )
            .child(
                div()
                    .id("construction-list")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(rows),
            )
            .children(fields)
            .child(toggle("show", "Show and snap to them", !hidden, "hidden"))
            .child(toggle("lock", "Lock them", locked, "locked"))
            .map(|window| Some(moving.window(window)))
    }
}
