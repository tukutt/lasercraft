//! What an object on an Inkjet layer prints: the colours of a shape or a text
//! in the Object tab, and whether an image is printed or engraved in the Layer
//! tab. See `docs/design/print-artwork.md`.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::NumberStep;
use crate::shape_options_ui::line_input;
use lasercraft::print_style::{MAX_LINE_MM, MIN_LINE_MM, PrintChoice, PrintColour, PrintPaint};

/// The colours offered next to the field. White is not one: it is not printed.
const COLOURS: [u32; 10] = [
    0x000000, 0x7f7f7f, 0xe02020, 0xf08020, 0xf0d020, 0x30a040, 0x20b0d0, 0x2050d0, 0x8040c0,
    0xe040a0,
];

/// What a colour is for: the name of its field in the command, and its label.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Fill,
    Line,
}
impl Part {
    const ALL: [Self; 2] = [Self::Fill, Self::Line];
    fn name(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Line => "line",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Fill => "Inside",
            Self::Line => "Outline",
        }
    }
    fn of(self, paint: &PrintPaint) -> PrintChoice {
        PrintChoice::from(match self {
            Self::Fill => paint.fill,
            Self::Line => paint.line,
        })
    }
}

pub(super) struct PrintFields {
    colours: [Entity<InputState>; 2],
    /// What each colour field last showed.
    shown: [Option<String>; 2],
    width: LengthField,
    _subscriptions: Vec<Subscription>,
}
impl PrintFields {
    pub fn inputs(&self) -> impl Iterator<Item = &Entity<InputState>> {
        self.colours.iter().chain([&self.width.input])
    }
}

impl Studio {
    fn selected_ids(&self) -> Vec<u64> {
        lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .unwrap_or_default()
    }

    /// What each selected shape and text prints; empty unless all are printed.
    fn selected_paints(&self) -> Vec<PrintPaint> {
        if !self.selection_tool().is_some_and(SheetTool::prints) {
            return Vec::new();
        }
        let ids = self.selected_ids();
        (self.document.shapes.iter())
            .filter(|shape| ids.contains(&shape.id()) && !matches!(shape, Shape::Bitmap { .. }))
            .map(|shape| self.document.print_paint(shape))
            .collect()
    }

    pub(super) fn ensure_print_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paints = self.selected_paints();
        let Some(first) = paints.first().copied() else {
            return;
        };
        let fields = self.print_fields.get_or_insert_with(|| {
            let colours = [(); 2].map(|()| cx.new(|cx| InputState::new(window, cx)));
            let subscriptions = (Part::ALL.iter().zip(&colours))
                .map(|(&part, input)| {
                    cx.subscribe_in(
                        input,
                        window,
                        move |this: &mut Studio, input, event, _, cx| {
                            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                                let text = input.read(cx).value().to_string();
                                this.commit_print_colour(part, &text);
                                cx.notify();
                            }
                        },
                    )
                })
                .collect();
            PrintFields {
                colours,
                shown: [None, None],
                width: LengthField::new(
                    false,
                    |this, mm, text| this.commit_print_width(mm, text),
                    window,
                    cx,
                ),
                _subscriptions: subscriptions,
            }
        });
        for part in Part::ALL {
            let at = part as usize;
            let same = paints.iter().all(|paint| part.of(paint) == part.of(&first));
            let text = match part.of(&first) {
                PrintChoice::Colour(colour) if same => colour.to_string(),
                _ => String::new(),
            };
            if fields.shown[at].as_ref() != Some(&text) {
                fields.shown[at] = Some(text.clone());
                fields.colours[at].update(cx, |state, cx| state.set_value(text, window, cx));
            }
        }
        let same = (paints.iter()).all(|paint| paint.line_width_mm == first.line_width_mm);
        let width = same.then_some(first.line_width_mm);
        fields.width.show(width, self.display_units, window, cx);
    }

    fn set_print_colours(&mut self, mut change: serde_json::Value) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        change["targets"] = json!(self.selection.observed.targets);
        change["expected_selection_epoch"] = json!(self.selection.observed.epoch);
        self.dispatch_selection("set_print_colours", change, Transition::Composed);
    }

    fn commit_print_colour(&mut self, part: Part, text: &str) {
        let text = text.trim();
        let Some(fields) = self.print_fields.as_mut() else {
            return;
        };
        // The text as shown is not an edit.
        if text.is_empty() || fields.shown[part as usize].as_deref() == Some(text) {
            return;
        }
        fields.shown[part as usize] = None;
        let colour = PrintColour::try_from(format!("#{}", text.trim_start_matches('#')));
        match colour {
            Ok(colour) => self.set_print_colours(json!({part.name(): colour})),
            Err(_) => {
                self.message = Notice::error("Write a colour as # and six digits, such as #FF8000");
            }
        }
    }

    fn commit_print_width(&mut self, mm: Option<f64>, text: &str) {
        let paints = self.selected_paints();
        match mm {
            _ if paints.is_empty() || text.trim().is_empty() => {}
            Some(mm) if paints.iter().all(|paint| paint.line_width_mm == mm) => {}
            Some(mm) if (MIN_LINE_MM..=MAX_LINE_MM).contains(&mm) => {
                self.set_print_colours(json!({"line_width_mm": mm}));
            }
            _ => {
                if let Some(fields) = self.print_fields.as_mut() {
                    fields.width.forget();
                }
                self.message = Notice::error(t!(
                    "A printed line must be {a} to {b} wide",
                    a = self.display_units.format_length(MIN_LINE_MM),
                    b = self.display_units.format_length(MAX_LINE_MM)
                ));
            }
        }
    }

    /// The colours the selected shapes and texts print in, on an Inkjet layer.
    pub(super) fn print_colour_rows(&self, cx: &mut Context<Self>) -> Option<Div> {
        let paints = self.selected_paints();
        let first = paints.first()?;
        let fields = self.print_fields.as_ref()?;
        let mut rows = div()
            .debug_selector(|| "print-colours".into())
            .px(px(16.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.));
        for part in Part::ALL {
            let common = (paints.iter())
                .all(|paint| part.of(paint) == part.of(first))
                .then(|| part.of(first));
            let choices = std::iter::once(PrintChoice::None)
                .chain(COLOURS.map(|rgb| PrintChoice::Colour(PrintColour::new(rgb))));
            let mut swatches = div().flex().flex_wrap().gap(px(3.));
            for (at, choice) in choices.enumerate() {
                let id = format!("print-{}-{at}", part.name());
                let selector = id.clone();
                swatches = swatches.child(
                    div()
                        .id(SharedString::from(id))
                        .debug_selector(move || selector.clone())
                        .p(px(2.))
                        .border_1()
                        .border_color(rgb(if common == Some(choice) {
                            palette().text
                        } else {
                            palette().panel
                        }))
                        .rounded(px(3.))
                        .cursor_pointer()
                        .on_hover(Studio::hint(
                            match choice {
                                PrintChoice::None => "Print nothing here",
                                PrintChoice::Colour(_) => "Print in this colour",
                            },
                            cx,
                        ))
                        .child(Self::print_swatch(choice))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_print_colours(json!({part.name(): choice}));
                            cx.notify();
                        })),
                );
            }
            let input = fields.colours[part as usize].clone();
            let focus = input.clone();
            rows = rows
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(tr(part.label()))
                        .when(common.is_none(), |row| {
                            row.child(
                                div()
                                    .text_color(rgb(palette().text_muted))
                                    .child(tr("Mixed")),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("print-{}-text", part.name())))
                                .debug_selector(move || format!("print-{}-text", part.name()))
                                .w(px(92.))
                                .h(px(28.))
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
                                    }),
                                )
                                .on_hover(Studio::hint(
                                    "Any colour, written as # and six digits · Enter to apply",
                                    cx,
                                ))
                                .child(Input::new(&input)),
                        ),
                )
                .child(swatches);
        }
        if paints.iter().any(|paint| paint.line.is_some()) {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(tr("Outline width"))
                    .child(line_input(
                        "print-line-width",
                        "Width of the printed outline · Enter to apply",
                        &fields.width,
                        match self.display_units {
                            DisplayUnits::Mm => NumberStep::tenths(MIN_LINE_MM, MAX_LINE_MM),
                            units => NumberStep::length(units, MIN_LINE_MM, MAX_LINE_MM),
                        },
                        cx,
                    ))
                    .child(self.display_units.label()),
            );
        }
        Some(rows)
    }

    fn print_swatch(choice: PrintChoice) -> Div {
        let square = div()
            .size(px(14.))
            .rounded(px(2.))
            .border_1()
            .border_color(rgb(palette().border));
        match choice {
            PrintChoice::Colour(colour) => square.bg(rgb(colour.rgb())),
            PrintChoice::None => square
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.))
                .text_color(rgb(palette().text_muted))
                .child("×"),
        }
    }

    /// Whether the selected images are printed or engraved, and the other way.
    pub(super) fn image_print_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ids = self.selected_ids();
        let images = (self.document.shapes.iter())
            .filter(|shape| matches!(shape, Shape::Bitmap { .. }) && ids.contains(&shape.id()));
        if ids.is_empty() || images.count() != ids.len() {
            return None;
        }
        let printed = (ids.iter()).all(|id| self.document.image_print_layer(*id).is_some());
        let (label, hint) = if printed {
            (
                "Engrave with the laser",
                "Take the picture off the Inkjet layer and engrave it",
            )
        } else {
            (
                "Print in colour",
                "Put the picture on an Inkjet layer, with its own colours",
            )
        };
        Some(
            div().px(px(16.)).py(px(6.)).child(
                div()
                    .id("image-print")
                    .debug_selector(|| "image-print".into())
                    .h(px(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|style| style.border_color(rgb(palette().accent)))
                    .on_hover(Studio::hint(hint, cx))
                    .child(tr(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(reason) = this.selection_blocker() {
                            this.message = Notice::info(reason);
                        } else {
                            let arguments = json!({
                                "targets": this.selection.observed.targets,
                                "printed": !printed,
                                "expected_selection_epoch": this.selection.observed.epoch,
                            });
                            this.dispatch_selection(
                                "set_images_printed",
                                arguments,
                                Transition::Composed,
                            );
                        }
                        cx.notify();
                    })),
            ),
        )
    }

    /// What the canvas shows for each shape and text that is printed.
    pub(super) fn printed_looks(&self) -> HashMap<u64, PrintPaint> {
        if !(self.document.layers.iter()).any(|layer| layer.tool.prints()) {
            return HashMap::new();
        }
        (self.document.shapes.iter())
            .filter(|shape| !matches!(shape, Shape::Bitmap { .. }))
            .filter(|shape| self.document.shape_tool(shape.id()).prints())
            .map(|shape| (shape.id(), self.document.print_paint(shape)))
            .collect()
    }
}
