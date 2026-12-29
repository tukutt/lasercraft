//! How an object is printed: the colours of a shape or a text, and the colour
//! layer an image is printed with. It belongs to the object and is kept apart
//! from the layer's colour, which only says which tool makes the layer.
use crate::layers::validate_layer_number;
use crate::model::{Document, DocumentError, Shape};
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
        // The layer goes with its last image.
        let prev = d.clone();
        d.set_print_style(&[4], None);
        d.sync_layers(&prev);
        assert!(d.layer(7).is_none());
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
