//! How an object is printed: the colours of a shape or a text, and the colour
//! layer an image is printed with. It belongs to the object and is kept apart
//! from the layer's colour, which only says which tool makes the layer.
use crate::layers::{DEFAULT_LAYER, LAYER_COUNT, Layer, validate_layer_number};
use crate::model::{Document, DocumentError, Shape};
use crate::tool::Tool;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// An sRGB colour, 0xRRGGBB; `#RRGGBB` in files and commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PrintColour(u32);
impl PrintColour {
    pub const BLACK: Self = Self(0);
    pub fn new(rgb: u32) -> Self {
        Self(rgb & 0xff_ffff)
    }
    pub fn rgb(self) -> u32 {
        self.0
    }
}
impl std::fmt::Display for PrintColour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:06X}", self.0)
    }
}
impl From<PrintColour> for String {
    fn from(colour: PrintColour) -> Self {
        colour.to_string()
    }
}
impl TryFrom<String> for PrintColour {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        (text.strip_prefix('#'))
            .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map(Self)
            .ok_or("A print colour is written #RRGGBB")
    }
}
impl schemars::JsonSchema for PrintColour {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PrintColour".into()
    }
    fn inline_schema() -> bool {
        true
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$"})
    }
}

/// A colour, or `none` to print nothing there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum PrintChoice {
    None,
    Colour(PrintColour),
}
impl From<Option<PrintColour>> for PrintChoice {
    fn from(colour: Option<PrintColour>) -> Self {
        colour.map_or(Self::None, Self::Colour)
    }
}
impl From<PrintChoice> for Option<PrintColour> {
    fn from(choice: PrintChoice) -> Self {
        match choice {
            PrintChoice::None => None,
            PrintChoice::Colour(colour) => Some(colour),
        }
    }
}
impl From<PrintChoice> for String {
    fn from(choice: PrintChoice) -> Self {
        Option::from(choice).map_or_else(|| "none".into(), PrintColour::into)
    }
}
impl TryFrom<String> for PrintChoice {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text == "none" {
            return Ok(Self::None);
        }
        PrintColour::try_from(text).map(Self::Colour)
    }
}
impl schemars::JsonSchema for PrintChoice {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PrintChoice".into()
    }
    fn inline_schema() -> bool {
        true
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "pattern": "^(none|#[0-9A-Fa-f]{6})$"})
    }
}

/// A change of print colours; what is left out stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PrintColoursEdit {
    pub fill: Option<PrintChoice>,
    pub line: Option<PrintChoice>,
    pub line_width_mm: Option<f64>,
}

pub const MIN_LINE_MM: f64 = 0.05;
pub const MAX_LINE_MM: f64 = 20.;
/// The printed width of a line that was given none.
pub const DEFAULT_LINE_MM: f64 = 0.3;

fn default_line() -> f64 {
    DEFAULT_LINE_MM
}

/// What a shape or a text prints: its inside, its outline or both.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintPaint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<PrintColour>,
    /// The colour of the outline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<PrintColour>,
    #[serde(default = "default_line")]
    pub line_width_mm: f64,
}
impl PrintPaint {
    /// Black: the inside of a closed shape, the line of an open one.
    pub fn default_for(shape: &Shape) -> Self {
        let closed = crate::path_ops::world_path(shape).is_ok();
        Self {
            fill: closed.then_some(PrintColour::BLACK),
            line: (!closed).then_some(PrintColour::BLACK),
            line_width_mm: DEFAULT_LINE_MM,
        }
    }
    fn validate(&self) -> Result<(), DocumentError> {
        if (MIN_LINE_MM..=MAX_LINE_MM).contains(&self.line_width_mm) {
            Ok(())
        } else {
            Err(format!("A printed line must be {MIN_LINE_MM} to {MAX_LINE_MM} mm wide").into())
        }
    }
}

/// How one object prints, when that was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintStyle {
    pub shape_id: u64,
    /// Images only: the colour layer it is on. An image without one is laser
    /// work, and so is one on a layer whose tool does not print.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u8>,
    /// Shapes and texts only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paint: Option<PrintPaint>,
}

impl Document {
    pub fn print_style(&self, id: u64) -> Option<&PrintStyle> {
        self.print_styles
            .binary_search_by_key(&id, |entry| entry.shape_id)
            .ok()
            .map(|at| &self.print_styles[at])
    }
    /// Replace what `ids` have; `None` goes back to the default.
    pub fn set_print_style(&mut self, ids: &[u64], style: Option<PrintStyle>) {
        self.print_styles.retain(|e| !ids.contains(&e.shape_id));
        if let Some(style) = style {
            self.print_styles
                .extend(ids.iter().map(|&shape_id| PrintStyle { shape_id, ..style }));
            self.print_styles.sort_by_key(|entry| entry.shape_id);
        }
    }
    /// What a shape or a text prints.
    pub fn print_paint(&self, shape: &Shape) -> PrintPaint {
        self.print_style(shape.id())
            .and_then(|style| style.paint)
            .unwrap_or_else(|| PrintPaint::default_for(shape))
    }
    /// Change the colours the shapes and texts among `ids` print in.
    pub fn edit_print_colours(
        &mut self,
        ids: &[u64],
        edit: &PrintColoursEdit,
    ) -> Result<(), DocumentError> {
        let mut found = false;
        for at in 0..self.shapes.len() {
            let shape = &self.shapes[at];
            let id = shape.id();
            if !ids.contains(&id) || matches!(shape, Shape::Bitmap { .. }) {
                continue;
            }
            found = true;
            let mut paint = self.print_paint(shape);
            if let Some(fill) = edit.fill {
                paint.fill = fill.into();
            }
            if let Some(line) = edit.line {
                paint.line = line.into();
            }
            if let Some(width) = edit.line_width_mm {
                paint.line_width_mm = width;
            }
            paint.validate()?;
            let style = (paint != PrintPaint::default_for(shape)).then_some(PrintStyle {
                shape_id: id,
                layer: None,
                paint: Some(paint),
            });
            self.set_print_style(&[id], style);
        }
        if found {
            Ok(())
        } else {
            Err("Select a shape or a text to choose its print colours".into())
        }
    }

    fn images_in(&self, ids: &[u64]) -> Result<Vec<u64>, DocumentError> {
        let images: Vec<u64> = (self.shapes.iter())
            .filter(|shape| matches!(shape, Shape::Bitmap { .. }) && ids.contains(&shape.id()))
            .map(Shape::id)
            .collect();
        if images.is_empty() {
            return Err("Select an image".into());
        }
        Ok(images)
    }

    /// Put the images among `ids` on a layer that prints: `layer`, or the first
    /// one there is. A colour not in use yet becomes an Inkjet layer, first in
    /// the list, since a print has to come before the cut that frees it. It is
    /// not the first colour while another is free: new shapes go there, and an
    /// outline to cut would be printed.
    pub fn print_images(&mut self, ids: &[u64], layer: Option<u8>) -> Result<(), DocumentError> {
        let images = self.images_in(ids)?;
        self.list_layers();
        let prints = |entry: &&Layer| entry.tool.prints();
        let used = |layer: u8| self.layers.iter().any(|entry| entry.layer == layer);
        let layer = match layer {
            Some(layer) => layer,
            None => (self.layers.iter().find(prints).map(|entry| entry.layer))
                .or_else(|| {
                    (1..=LAYER_COUNT)
                        .filter(|layer| *layer != DEFAULT_LAYER)
                        .chain([DEFAULT_LAYER])
                        .find(|layer| !used(*layer))
                })
                .ok_or("No colour is free for a print layer")?,
        };
        validate_layer_number(layer)?;
        let new = !used(layer);
        if !new && !self.layer_tool(layer).prints() {
            return Err("An image goes only on a layer with the Inkjet tool".into());
        }
        let style = PrintStyle {
            shape_id: 0,
            layer: Some(layer),
            paint: None,
        };
        self.set_print_style(&images, Some(style));
        self.list_layers();
        if new && let Some(at) = self.layers.iter().position(|entry| entry.layer == layer) {
            let mut entry = self.layers.remove(at);
            entry.tool = Tool::Inkjet;
            self.layers.insert(0, entry);
        }
        Ok(())
    }

    /// Give the images among `ids` back to the laser.
    pub fn engrave_images(&mut self, ids: &[u64]) -> Result<(), DocumentError> {
        let images = self.images_in(ids)?;
        self.set_print_style(&images, None);
        self.list_layers();
        Ok(())
    }

    /// The layer an image is on, if it was put on one.
    pub fn image_layer(&self, id: u64) -> Option<u8> {
        self.print_style(id).and_then(|style| style.layer)
    }
    /// The layer that prints an image; `None` while it is laser work.
    pub fn image_print_layer(&self, id: u64) -> Option<u8> {
        self.image_layer(id)
            .filter(|layer| self.layer_tool(*layer).prints())
    }
    /// The layer of every image that was put on one.
    pub(crate) fn image_layers(&self) -> impl Iterator<Item = (u64, u8)> + '_ {
        (self.print_styles.iter()).filter_map(|e| Some((e.shape_id, e.layer?)))
    }

    pub(crate) fn validate_print_styles(&self) -> Result<(), DocumentError> {
        if self.print_styles.is_empty() {
            return Ok(());
        }
        let images: HashMap<u64, bool> = (self.shapes.iter())
            .map(|shape| (shape.id(), matches!(shape, Shape::Bitmap { .. })))
            .collect();
        if !(self.print_styles).is_sorted_by(|a, b| a.shape_id < b.shape_id) {
            return Err("Print settings must be listed once for each object".into());
        }
        for style in &self.print_styles {
            match (images.get(&style.shape_id), style.layer, &style.paint) {
                (Some(true), Some(layer), None) => validate_layer_number(layer)?,
                (Some(false), None, Some(paint)) => paint.validate()?,
                (None, ..) => return Err("Print settings reference a missing object".into()),
                _ => {
                    return Err(
                        "An image takes a print layer, and any other object print colours".into(),
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material_context::VectorAssignment;

    fn square(id: u64) -> Shape {
        serde_json::from_value(serde_json::json!({
            "kind":"rectangle","id":id,"x":10. * id as f64,"y":10.,"width":5.,"height":5.
        }))
        .unwrap()
    }
    fn document() -> Document {
        Document {
            shapes: (1..=3).map(square).collect(),
            processing_settings: (1..=3).map(VectorAssignment::defaults).collect(),
            ..Document::default()
        }
    }
    fn red() -> PrintStyle {
        PrintStyle {
            shape_id: 0,
            layer: None,
            paint: Some(PrintPaint {
                fill: Some(PrintColour::new(0xff0000)),
                line: None,
                line_width_mm: DEFAULT_LINE_MM,
            }),
        }
    }

    #[test]
    fn colours_are_saved_with_the_project_and_left_out_when_none_was_chosen() {
        let mut d = document();
        let before = d.to_json().unwrap();
        assert!(!String::from_utf8_lossy(&before).contains("print"));
        assert_eq!(Document::from_json(&before).unwrap(), d);
        d.set_print_style(&[3, 1], Some(red()));
        let json = d.to_json().unwrap();
        assert!(String::from_utf8_lossy(&json).contains(r##""fill":"#FF0000""##));
        assert_eq!(Document::from_json(&json).unwrap(), d);
        assert_eq!(d.print_paint(&d.shapes[0]).fill, red().paint.unwrap().fill);
        assert_eq!(d.print_paint(&d.shapes[1]).fill, Some(PrintColour::BLACK));
        d.set_print_style(&[3, 1], None);
        assert_eq!(d.to_json().unwrap(), before);
    }

    #[test]
    fn wrong_colours_and_styles_are_refused() {
        for text in ["red", "#FFF", "FF0000", "#GG0000", "#FF00001", "#+F0000"] {
            assert!(PrintColour::try_from(text.to_owned()).is_err(), "{text}");
        }
        let mut wide = red();
        wide.paint.as_mut().unwrap().line_width_mm = f64::NAN;
        let mut layered = red();
        layered.layer = Some(2);
        let missing = PrintStyle {
            shape_id: 9,
            ..red()
        };
        let (first, again) = (
            PrintStyle {
                shape_id: 1,
                ..red()
            },
            PrintStyle {
                shape_id: 1,
                ..red()
            },
        );
        for styles in [
            vec![PrintStyle {
                shape_id: 1,
                ..wide
            }],
            vec![PrintStyle {
                shape_id: 1,
                ..layered
            }],
            vec![missing],
            vec![first, again],
        ] {
            let mut d = document();
            d.print_styles = styles;
            assert!(d.validate().is_err(), "{:?}", d.print_styles);
        }
    }

    #[test]
    fn an_image_on_a_layer_lists_it_and_stays_laser_work_until_the_tool_prints() {
        use crate::raster::{EngraveSettings, RasterAssetRef, decode_png, encode_png};
        let mut d = document();
        let png = encode_png(1, 1, &[1, 2, 3, 255]).unwrap();
        d.shapes.push(Shape::Bitmap {
            id: 4,
            asset: RasterAssetRef::new(decode_png(&png).unwrap()),
            transform: Default::default(),
            engrave: EngraveSettings::default(),
        });
        let before = d.tool_runs();
        let prev = d.clone();
        let style = PrintStyle {
            shape_id: 4,
            layer: Some(7),
            paint: None,
        };
        d.set_print_style(&[4], Some(style));
        d.sync_layers(&prev);
        d.validate().unwrap();
        let rows: Vec<_> = (d.cut_list().iter())
            .map(|r| (r.layer, r.objects))
            .collect();
        assert_eq!(rows, [(1, 3), (7, 1)]);
        assert_eq!((d.image_layer(4), d.image_print_layer(4)), (Some(7), None));
        assert_eq!(d.tool_runs(), before);
        // The layer stays when its last image leaves, until it is removed.
        let prev = d.clone();
        d.set_print_style(&[4], None);
        d.sync_layers(&prev);
        assert!(!d.layer_has_objects(7));
        d.remove_layer(7).unwrap();
        // Printed: on a new layer, first, and no longer laser work.
        d.print_images(&[1, 4], None).unwrap();
        let layer = d.image_print_layer(4).unwrap();
        assert_eq!((d.layers[0].layer, d.layers[0].tool), (layer, Tool::Inkjet));
        assert_eq!(d.tool_runs()[0].layers, [layer]);
        assert!(!d.tool_runs().iter().any(|run| run.images));
        assert!(d.print_images(&[4], Some(1)).is_err(), "a laser layer");
        assert!(d.print_images(&[1], None).is_err(), "not an image");
        // The next one joins it, and the laser takes them back.
        d.print_images(&[4], None).unwrap();
        assert_eq!(d.image_print_layer(4), Some(layer));
        d.engrave_images(&[4]).unwrap();
        assert_eq!(d.tool_runs(), before);
        d.validate().unwrap();
    }

    #[test]
    fn an_edit_changes_only_what_it_names_and_the_default_is_not_kept() {
        let mut d = document();
        let blue = PrintChoice::Colour(PrintColour::new(0x0000ff));
        let line = PrintColoursEdit {
            line: Some(blue),
            line_width_mm: Some(1.),
            ..Default::default()
        };
        d.edit_print_colours(&[1], &line).unwrap();
        let paint = d.print_paint(&d.shapes[0]);
        assert_eq!(
            (paint.fill, paint.line_width_mm),
            (Some(PrintColour::BLACK), 1.)
        );
        assert_eq!(PrintChoice::from(paint.line), blue);
        let back = PrintColoursEdit {
            line: Some(PrintChoice::None),
            line_width_mm: Some(DEFAULT_LINE_MM),
            ..Default::default()
        };
        d.edit_print_colours(&[1], &back).unwrap();
        assert_eq!(d, document());
        let wide = PrintColoursEdit {
            line_width_mm: Some(50.),
            ..Default::default()
        };
        assert!(d.edit_print_colours(&[1], &wide).is_err());
        assert!(d.edit_print_colours(&[9], &line).is_err());
        assert_eq!(
            serde_json::to_string(&PrintChoice::None).unwrap(),
            "\"none\""
        );
    }

    #[test]
    fn colours_follow_copies_and_go_with_the_object() {
        let mut d = document();
        d.set_print_style(&[1], Some(red()));
        let source = d.clone();
        d.copy_shape_state(&source, 1, &[2]);
        assert_eq!(d.print_style(2).unwrap().paint, red().paint);
        d.remove_shape_state(&[1]);
        assert_eq!(d.print_styles.len(), 1);
    }
}
