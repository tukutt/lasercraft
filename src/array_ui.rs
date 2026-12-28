//! Array dialogs (Arrange ▸ Grid array / Circular array / Array along path):
//! Studio's fields and defaults, a live preview of the copies on the canvas,
//! and Confirm, which sends `array_targets` for the current selection.
use super::*;
use crate::number_step_ui::{NumberStep, stepped_input};
use lasercraft::arrays::{
    ArrayLayout, CircularArray, GridArray, GridSpacing, PathArray, array_copies, circular_step,
    default_circle_center, is_array_path,
};
use lasercraft::composition::SelectionTarget;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ArrayKind {
    Grid,
    Circular,
    Path,
}

pub(super) struct ArrayDialog {
    /// The shape the copies follow, and whether their spacing is typed rather
    /// than their number (along a path only).
    path: u64,
    by_spacing: bool,
    kind: ArrayKind,
    /// The unit the spacing and centre fields are in: the display unit when it opened.
    units: DisplayUnits,
    spacing: GridSpacing,
    rotate: bool,
    /// Grid: columns, X spacing, rows, Y spacing. Circular: centre X, centre Y,
    /// start, end, copies. Path: copies, spacing.
    pub fields: Vec<Entity<InputState>>,
    /// Each field's opening text and value: untouched, it keeps the exact value.
    defaults: Vec<(String, f64)>,
    _redraw: Vec<Subscription>,
}

/// Label, selector and whether the field is a length in the display unit.
const GRID_FIELDS: [(&str, &str, bool); 4] = [
    ("Columns (X)", "array-columns", false),
    ("X spacing", "array-x-spacing", true),
    ("Rows (Y)", "array-rows", false),
    ("Y spacing", "array-y-spacing", true),
];
const CIRCLE_FIELDS: [(&str, &str, bool); 5] = [
    ("Centre X", "array-center-x", true),
    ("Centre Y", "array-center-y", true),
    ("Start °", "array-start", false),
    ("End °", "array-end", false),
    ("Copies", "array-copies", false),
];
const PATH_FIELDS: [(&str, &str, bool); 2] = [
    ("Copies", "array-copies", false),
    ("Spacing", "array-spacing", true),
];

impl Studio {
    pub(super) fn array_enabled(&self) -> bool {
        self.composition_enabled(CompositionAction::Duplicate)
    }

    /// The selected shapes the others can be arrayed along, front-most first.
    fn array_path_choices(&self) -> Vec<u64> {
        let targets = &self.selection.observed.targets;
        if targets.len() < 2 {
            return Vec::new();
        }
        (self.document.shapes.iter().rev().map(Shape::id))
            .filter(|id| targets.contains(&SelectionTarget::Shape { id: *id }))
            .filter(|id| is_array_path(&self.document, *id))
            .collect()
    }

    pub(super) fn path_array_enabled(&self) -> bool {
        self.array_enabled() && !self.array_path_choices().is_empty()
    }

    /// Follow the next selected shape instead.
    fn next_array_path(&mut self) {
        let choices = self.array_path_choices();
        if let Some(dialog) = &mut self.array_dialog {
            let next = choices.iter().position(|id| *id == dialog.path);
            let next = next.map_or(0, |index| (index + 1) % choices.len());
            if let Some(id) = choices.get(next) {
                dialog.path = *id;
            }
        }
    }

    /// What the open dialog copies: the selection, without the path.
    fn array_sources(&self) -> Vec<SelectionTarget> {
        let path = (self.array_dialog.as_ref())
            .filter(|dialog| dialog.kind == ArrayKind::Path)
            .map(|dialog| SelectionTarget::Shape { id: dialog.path });
        (self.selection.observed.targets.iter().copied())
            .filter(|target| Some(*target) != path)
            .collect()
    }

    /// How many copies `layout` adds, or why it can't.
    fn array_note(&self, layout: &ArrayLayout) -> String {
        lasercraft::controller::targets_bounds_in(&self.document, &self.array_sources())
            .and_then(|bounds| array_copies(layout, bounds, &self.document))
            .map_or_else(
                |error| error.to_string(),
                |copies| match copies.len() {
                    1 => "Adds 1 copy".into(),
                    n => format!("Adds {n} copies"),
                },
            )
    }

    /// The path followed, and the choice between a number and a spacing.
    fn array_path_rows(
        &self,
        dialog: &ArrayDialog,
        button: impl Fn(&'static str, String, bool) -> Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut modes = div().flex().gap(px(4.));
        for (by_spacing, label, name) in [
            (false, "Number", "array-by-number"),
            (true, "Spacing", "array-by-spacing"),
        ] {
            modes = modes.child(
                button(name, label.into(), dialog.by_spacing == by_spacing).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(dialog) = &mut this.array_dialog {
                            dialog.by_spacing = by_spacing;
                        }
                        cx.notify();
                    },
                )),
            );
        }
        let path = self.document.shapes.iter().find(|s| s.id() == dialog.path);
        let follows = path.map(|shape| format!("Follows {}", objects_ui::name(shape)));
        let several = self.array_path_choices().len() > 1;
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children(follows)
                    .when(several, |row| {
                        row.child(button("array-next-path", "Change".into(), false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.next_array_path();
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .child(modes)
    }

    pub(super) fn open_array_dialog(
        &mut self,
        kind: ArrayKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slots_dialog = None;
        let Ok(bounds) = lasercraft::controller::targets_bounds_in(
            &self.document,
            &self.selection.observed.targets,
        ) else {
            self.message = Notice::info("Select artwork to array");
            return;
        };
        let choices = self.array_path_choices();
        // An open line is rarely what gets copied.
        let open = choices.iter().copied().find(|id| {
            let shape = self.document.shapes.iter().find(|shape| shape.id() == *id);
            shape.is_some_and(|shape| lasercraft::path_ops::world_path(shape).is_err())
        });
        let path = open.or(choices.first().copied());
        if kind == ArrayKind::Path && path.is_none() {
            self.message = Notice::info("Select what to copy together with the path to follow");
            return;
        }
        let values: Vec<f64> = match kind {
            ArrayKind::Circular => {
                let circle = CircularArray::default();
                let center = default_circle_center(bounds);
                vec![
                    center.x,
                    center.y,
                    circle.start_degrees,
                    circle.end_degrees,
                    f64::from(circle.copies),
                ]
            }
            ArrayKind::Grid => {
                let grid = GridArray::default();
                vec![
                    f64::from(grid.columns),
                    grid.x_spacing,
                    f64::from(grid.rows),
                    grid.y_spacing,
                ]
            }
            ArrayKind::Path => vec![8., 20.],
        };
        let units = self.display_units;
        let defaults: Vec<_> = values
            .into_iter()
            .zip(Self::array_fields(kind))
            .map(|(value, &(.., length))| {
                let text = if length { units } else { DisplayUnits::Mm }.format_length(value);
                (text, value)
            })
            .collect();
        let fields: Vec<_> = defaults
            .iter()
            .map(|(text, _)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .validate(|value, _| accept_native_draft(value))
                        .default_value(text.clone())
                })
            })
            .collect();
        // Redraw the canvas preview as the fields change.
        let redraw = fields
            .iter()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        self.array_dialog = Some(ArrayDialog {
            kind,
            path: path.unwrap_or_default(),
            by_spacing: false,
            units,
            defaults,
            spacing: GridSpacing::BetweenEdges,
            rotate: true,
            fields,
            _redraw: redraw,
        });
    }

    fn array_fields(kind: ArrayKind) -> &'static [(&'static str, &'static str, bool)] {
        match kind {
            ArrayKind::Grid => &GRID_FIELDS,
            ArrayKind::Circular => &CIRCLE_FIELDS,
            ArrayKind::Path => &PATH_FIELDS,
        }
    }

    /// The layout the open dialog describes, if every field it uses reads. Lengths
    /// are typed in the dialog's unit; counts and angles are plain numbers.
    fn array_layout(&self, cx: &App) -> Option<ArrayLayout> {
        let dialog = self.array_dialog.as_ref()?;
        let values = dialog
            .fields
            .iter()
            .zip(Self::array_fields(dialog.kind))
            .zip(&dialog.defaults)
            .map(|((field, &(.., length)), (shown, value))| {
                let text = field.read(cx).value();
                if text.trim() == shown.as_str() {
                    Some(*value)
                } else {
                    if length {
                        dialog.units
                    } else {
                        DisplayUnits::Mm
                    }
                    .parse_length(&text)
                }
            })
            .collect::<Vec<_>>();
        let count = |v: f64| (v.fract() == 0. && (1. ..=1e6).contains(&v)).then_some(v as u32);
        if dialog.kind == ArrayKind::Path {
            let (copies, spacing_mm) = if dialog.by_spacing {
                (None, Some(values[1]?))
            } else {
                (Some(count(values[0]?)?), None)
            };
            return Some(ArrayLayout::Path(PathArray {
                path: dialog.path,
                copies,
                spacing_mm,
                rotate_copies: dialog.rotate,
            }));
        }
        let values = values.into_iter().collect::<Option<Vec<_>>>()?;
        Some(if dialog.kind == ArrayKind::Circular {
            ArrayLayout::Circular(CircularArray {
                center: Some(lasercraft::model::Point {
                    x: values[0],
                    y: values[1],
                }),
                start_degrees: values[2],
                end_degrees: values[3],
                copies: count(values[4])?,
                rotate_copies: dialog.rotate,
            })
        } else {
            ArrayLayout::Grid(GridArray {
                columns: count(values[0])?,
                x_spacing: values[1],
                rows: count(values[2])?,
                y_spacing: values[3],
                spacing: dialog.spacing,
            })
        })
    }

    /// The selected outlines placed where each copy will go, for the canvas.
    pub(super) fn array_preview(
        &self,
        outlines: &[geometry::Outline],
        cx: &App,
    ) -> Vec<geometry::Outline> {
        let targets = self.array_sources();
        let (Some(layout), Ok(bounds)) = (
            self.array_layout(cx),
            lasercraft::controller::targets_bounds_in(&self.document, &targets),
        ) else {
            return Vec::new();
        };
        let Ok(copies) = array_copies(&layout, bounds, &self.document) else {
            return Vec::new();
        };
        let center = lasercraft::arrays::bounds_center(bounds);
        let copied = lasercraft::controller::resolve_target_leaf_ids(&self.document, &targets)
            .unwrap_or_default();
        let selected: Vec<_> = outlines
            .iter()
            .filter(|outline| copied.contains(&outline.id))
            .collect();
        let mut preview = Vec::new();
        for copy in copies {
            let (sin, cos) = copy.degrees.to_radians().sin_cos();
            let map = |(x, y): (f64, f64)| {
                let (rx, ry) = (x - center.x, y - center.y);
                (
                    center.x + rx * cos - ry * sin + copy.dx,
                    center.y + rx * sin + ry * cos + copy.dy,
                )
            };
            for outline in &selected {
                let mut placed = (*outline).clone();
                // Id 0 is never a shape, so copies draw unselected.
                placed.id = 0;
                placed.image = None;
                for point in placed.contours.iter_mut().flatten() {
                    (point.x, point.y) = map((point.x, point.y));
                }
                let (x, y, w, h) = outline.bounds;
                let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(map);
                let (mut min, mut max) = (corners[0], corners[0]);
                for (cx, cy) in corners {
                    (min.0, min.1) = (min.0.min(cx), min.1.min(cy));
                    (max.0, max.1) = (max.0.max(cx), max.1.max(cy));
                }
                placed.bounds = (min.0, min.1, max.0 - min.0, max.1 - min.1);
                preview.push(placed);
            }
        }
        preview
    }

    fn confirm_array(&mut self, cx: &App) {
        let Some(layout) = self.array_layout(cx) else {
            self.message =
                Notice::info("Enter whole numbers of copies and numeric spacing and angles");
            return;
        };
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.array_enabled() {
            self.message = Notice::info("Select artwork to array");
            return;
        }
        self.array_dialog = None;
        self.dispatch_selection(
            "array_targets",
            json!({
                "targets": self.selection.observed.targets,
                "layout": layout,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Duplicated,
        );
    }

    pub(super) fn array_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.array_dialog.as_ref().expect("open array dialog");
        let button = |name: &'static str, label: String, chosen: bool| {
            div()
                .id(name)
                .debug_selector(move || name.into())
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
                .child(label)
        };
        let mut panel = div()
            .id("array-panel")
            .debug_selector(|| "array-panel".into())
            .absolute()
            .top(px(30.))
            .left(px(40.))
            .w(px(250.))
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
            .child(match dialog.kind {
                ArrayKind::Grid => "Grid array",
                ArrayKind::Circular => "Circular array",
                ArrayKind::Path => "Array along path",
            })
            .when(dialog.kind == ArrayKind::Path, |panel| {
                panel.child(self.array_path_rows(dialog, button, cx))
            });
        for (&(label, name, length), field) in Self::array_fields(dialog.kind)
            .iter()
            .zip(&dialog.fields)
            // Along a path, either the number of copies or their spacing.
            .filter(|((.., length), _)| {
                dialog.kind != ArrayKind::Path || *length == dialog.by_spacing
            })
        {
            let label = if length {
                format!("{label} ({})", dialog.units.label())
            } else {
                label.into()
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label)
                    .child(
                        div()
                            .id(name)
                            .debug_selector(move || name.into())
                            .w(px(80.))
                            .child(stepped_input(
                                format!("{name}-step"),
                                field,
                                if length {
                                    NumberStep::length(dialog.units, -1e4, 1e4)
                                } else {
                                    NumberStep::number(-360., 1e3)
                                }
                                .live(),
                                cx,
                            )),
                    ),
            );
        }
        let layout = self.array_layout(cx);
        let options = if dialog.kind != ArrayKind::Grid {
            let step = match layout {
                Some(ArrayLayout::Circular(c)) => {
                    format!(
                        "Step {:.1}°",
                        circular_step(c.start_degrees, c.end_degrees, c.copies)
                    )
                }
                Some(ref layout @ ArrayLayout::Path(_)) => self.array_note(layout),
                _ if dialog.kind == ArrayKind::Path => "Enter a number".into(),
                _ => "Step –".into(),
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(div().min_w_0().child(step))
                .child(
                    button("array-rotate", "Rotate copies".into(), dialog.rotate).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(dialog) = &mut this.array_dialog {
                                dialog.rotate = !dialog.rotate;
                            }
                            cx.notify();
                        }),
                    ),
                )
        } else {
            let mut row = div().flex().gap(px(4.));
            for (spacing, label, name) in [
                (
                    GridSpacing::BetweenEdges,
                    "Between edges",
                    "array-between-edges",
                ),
                (
                    GridSpacing::CenterToCenter,
                    "Centre to centre",
                    "array-center-to-center",
                ),
            ] {
                row = row.child(
                    button(name, label.into(), dialog.spacing == spacing).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(dialog) = &mut this.array_dialog {
                                dialog.spacing = spacing;
                            }
                            cx.notify();
                        },
                    )),
                );
            }
            row
        };
        panel.child(options).child(
            div()
                .flex()
                .justify_end()
                .gap(px(4.))
                .child(
                    button("array-cancel", "Cancel".into(), false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.array_dialog = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button("array-confirm", "Confirm".into(), layout.is_some()).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.confirm_array(cx);
                            cx.notify();
                        }),
                    ),
                ),
        )
    }
}
