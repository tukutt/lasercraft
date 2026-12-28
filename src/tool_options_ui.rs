//! The Object tab with nothing selected and a drawing tool in hand: the
//! options the next object takes, kept from one object to the next.
use super::*;
use crate::length_field_ui::LengthField;
use crate::number_step_ui::NumberStep;
use crate::text_creation_ui::{DEFAULT_FONT, TextCreationUi};
use crate::text_options_ui::{drop_button, option_row};
use lasercraft::primitives::{MAX_COUNT, POLYGON_MIN_COUNT, STAR_MIN_COUNT};

/// The font and size the next text starts with.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NewText {
    /// `None` is the bundled default font.
    pub font: Option<FontRef>,
    pub size_pt: f64,
}
impl Default for NewText {
    fn default() -> Self {
        Self {
            font: None,
            size_pt: 72.,
        }
    }
}

/// The number fields of the Polygon and Star tools.
pub(super) struct ToolFields {
    sides: LengthField,
    points: LengthField,
    inner: LengthField,
}

/// A typed count, rounded and kept within what the shape can have.
fn typed_count(text: &str, min: u8) -> Option<u8> {
    let count = DisplayUnits::Mm.parse_length(text)?;
    Some(count.round().clamp(f64::from(min), f64::from(MAX_COUNT)) as u8)
}

impl Studio {
    /// Nothing is selected and a tool is ready to make an object.
    pub(super) fn tool_options_shown(&self) -> bool {
        self.scene == Scene::Editor
            && self.selection.observed.targets.is_empty()
            && !self.text_creation.active
            && (self.text_armed.is_some()
                || self.drawing.tool.kind().is_some()
                || self.arc_tool()
                || self.drawing.tool == Tool::Vector)
    }

    pub(super) fn ensure_tool_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.new_shapes;
        let fields = self.tool_fields.get_or_insert_with(|| ToolFields {
            sides: LengthField::new(
                false,
                |this, _, text| {
                    let sides = typed_count(text, POLYGON_MIN_COUNT);
                    this.set_new_shape(sides, |options, sides| options.polygon_sides = sides);
                },
                window,
                cx,
            ),
            points: LengthField::new(
                false,
                |this, _, text| {
                    let points = typed_count(text, STAR_MIN_COUNT);
                    this.set_new_shape(points, |options, points| options.star_points = points);
                },
                window,
                cx,
            ),
            inner: LengthField::new(
                false,
                |this, _, text| {
                    let inner = DisplayUnits::Mm
                        .parse_length(text)
                        .map(|percent| percent.clamp(0.1, 100.) / 100.);
                    this.set_new_shape(inner, |options, inner| options.star_inner_scale = inner);
                },
                window,
                cx,
            ),
        });
        for (field, value) in [
            (&mut fields.sides, f64::from(options.polygon_sides)),
            (&mut fields.points, f64::from(options.star_points)),
            (&mut fields.inner, options.star_inner_scale * 100.),
        ] {
            field.show(Some(value), DisplayUnits::Mm, window, cx);
        }
    }

    /// Keeps a typed value for the next shape; the field shows what was kept.
    fn set_new_shape<T>(
        &mut self,
        value: Option<T>,
        set: impl FnOnce(&mut lasercraft::session::NewShapeOptions, T),
    ) {
        match value {
            Some(value) => set(&mut self.new_shapes, value),
            None => self.message = Notice::error("Enter a number"),
        }
        if let Some(fields) = self.tool_fields.as_mut() {
            fields.sides.forget();
            fields.points.forget();
            fields.inner.forget();
        }
    }

    /// The layer the next object goes on.
    pub(super) fn new_object_layer(&self) -> u8 {
        self.new_shapes
            .layer
            .unwrap_or_else(|| self.handle.editor().new_object_layer)
    }

    /// Colour of the next object, with the colour picker when open.
    pub(super) fn new_object_layer_row(&self, cx: &mut Context<Self>) -> Div {
        let layer = self.new_object_layer();
        div()
            .child(
                div()
                    .h(px(45.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(self.layer_button(Some(layer), cx))
                    .child(
                        crate::text_options_ui::text_button(
                            "new-layer-automatic",
                            "Automatic",
                            self.new_shapes.layer.is_none(),
                        )
                        .on_hover(Studio::hint(
                            "Use the layer that has the last settings used",
                            cx,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.new_shapes.layer = None;
                            this.layer_menu_open = false;
                            cx.notify();
                        })),
                    ),
            )
            .when(self.layer_menu_open, |row| {
                row.child(self.layer_picker(Some(layer), cx))
            })
    }

    /// Heading and options of the tool in hand.
    pub(super) fn tool_options(&self, cx: &mut Context<Self>) -> (&'static str, Div) {
        let mut options = div().px(px(16.)).py(px(6.)).flex().flex_col().gap(px(8.));
        let number = |id: &'static str, field: &LengthField, step, cx: &mut Context<Self>| {
            shape_options_ui::line_input(
                id,
                "Kept for the next shape · Enter to apply",
                field,
                step,
                cx,
            )
        };
        let count = |min: u8| NumberStep::whole(f64::from(min), f64::from(MAX_COUNT));
        const DRAG: &str = "Drag to draw · Ctrl switches snapping";
        let (title, hints): (_, &[&str]) = if self.text_armed.is_some() {
            options = options.children(self.new_text_options(cx));
            (
                "New text",
                &["Click the canvas to place it · Escape to cancel"],
            )
        } else {
            match self.drawing.tool {
                Tool::Rectangle => {
                    options = options.children(self.corner_controls(cx));
                    ("New rectangle", &[DRAG, "Shift makes it square"])
                }
                Tool::Polygon => {
                    if let Some(fields) = &self.tool_fields {
                        options = options.child(option_row(
                            "Polygon sides",
                            div().child(number(
                                "new-polygon-sides",
                                &fields.sides,
                                count(POLYGON_MIN_COUNT),
                                cx,
                            )),
                        ));
                    }
                    (
                        "New polygon",
                        &[DRAG, "Shift makes it as wide as it is high"],
                    )
                }
                Tool::Star => {
                    if let Some(fields) = &self.tool_fields {
                        options = options
                            .child(option_row(
                                "Star points",
                                div().child(number(
                                    "new-star-points",
                                    &fields.points,
                                    count(STAR_MIN_COUNT),
                                    cx,
                                )),
                            ))
                            .child(option_row(
                                "Inner %",
                                div().child(number(
                                    "new-star-inner",
                                    &fields.inner,
                                    NumberStep::number(0.1, 100.),
                                    cx,
                                )),
                            ));
                    }
                    ("New star", &[DRAG, "Shift makes it as wide as it is high"])
                }
                Tool::Arc | Tool::ArcCenter => ("New arc", &["Ctrl switches snapping"]),
                Tool::Circle => ("New circle", &[DRAG, "Shift makes it round"]),
                Tool::Line => ("New line", &[DRAG, "Shift keeps it horizontal or vertical"]),
                _ => (
                    "New path",
                    &[
                        "Click for a corner, drag for a curve",
                        "Click the first point to close · Enter to finish",
                    ],
                ),
            }
        };
        let mut hint = div()
            .debug_selector(|| "tool-hint".into())
            .flex()
            .flex_col()
            .text_color(rgb(palette().text_muted));
        for line in hints.iter().copied() {
            hint = hint.child(tr(line));
        }
        (title, options.child(hint))
    }

    /// Font, style and size of the next text, before it is placed.
    fn new_text_options(&self, cx: &mut Context<Self>) -> Option<Div> {
        let mut draft = TextCreationUi::default();
        draft.fonts.clone_from(self.text_font_inventory.as_ref()?);
        draft.font_index = self.text_font_index();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(self.text_font_section(&draft, true, cx))
                .child(option_row(
                    "Size",
                    div().child(
                        drop_button("new-text-size", format!("{} pt", self.new_text.size_pt))
                            .w(px(92.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_text_drawer(
                                    TextEntryControl::SizePresets,
                                    TextDrawer::Sizes,
                                    cx,
                                );
                            })),
                    ),
                ))
                .when(self.text_panel.is_open(TextDrawer::Sizes), |section| {
                    section.child(self.text_size_list(cx))
                }),
        )
    }

    /// The fonts the open list chooses from.
    pub(super) fn text_fonts(&self) -> &[FontRef] {
        if self.text_creation.active {
            &self.text_creation.fonts
        } else {
            self.text_font_inventory.as_deref().unwrap_or_default()
        }
    }

    /// The font in use among [`Self::text_fonts`]: the draft's, or the next
    /// text's.
    pub(super) fn text_font_index(&self) -> Option<usize> {
        if self.text_creation.active {
            return self.text_creation.font_index;
        }
        let fonts = self.text_fonts();
        match &self.new_text.font {
            Some(font) => font.find_in(fonts.iter()),
            None => fonts
                .iter()
                .position(|font| font.sha256 == DEFAULT_FONT && font.face_index == 0),
        }
    }

    /// Gives the draft, or the next text, a font from [`Self::text_fonts`].
    pub(super) fn pick_text_font(&mut self, index: usize) {
        if !self.text_creation.active {
            self.new_text.font = self.text_fonts().get(index).cloned();
        } else if !self.text_creation.busy {
            self.text_creation.font_index = Some(index);
            self.text_creation.error = None;
        }
    }

    /// A new text starts with the last font and size used.
    pub(super) fn apply_new_text_options(&mut self) {
        let font = self
            .new_text
            .font
            .as_ref()
            .and_then(|font| font.find_in(self.text_creation.fonts.iter()));
        if font.is_some() {
            self.text_creation.font_index = font;
        }
        self.text_creation.values[1] = self.new_text.size_pt.to_string();
    }

    /// Keeps an accepted text's font and size for the next one.
    pub(super) fn remember_text_options(&mut self) {
        let draft = &self.text_creation;
        if let Some(font) = draft.font_index.and_then(|index| draft.fonts.get(index)) {
            self.new_text.font = Some(font.clone());
        }
        if let Ok(size) = draft.values[1].trim().parse() {
            self.new_text.size_pt = size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::typed_count;

    #[test]
    fn counts_are_rounded_and_kept_in_range() {
        assert_eq!(typed_count("6", 3), Some(6));
        assert_eq!(typed_count(" 6.6 ", 3), Some(7));
        assert_eq!(typed_count("1", 3), Some(3));
        assert_eq!(typed_count("999", 5), Some(60));
        assert_eq!(typed_count("six", 3), None);
        assert_eq!(typed_count("", 3), None);
    }
}
