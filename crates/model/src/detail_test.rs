//! Detail and image mode tests: what a material can show at one power, speed
//! and line spacing, before a real design is engraved. Fine detail engraves
//! text, holes and line pairs of decreasing size; Image modes engraves the
//! same gradient in every bitmap mode. The labels are scored like those of
//! the material test grid. The layout is pure; the controller adds it.
use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::{CurveSegment, CurveTransform};
use crate::material_context::{ProfileOrigin, VectorAssignment, VectorOperation};
use crate::material_test::{LABEL_SETTINGS, MaterialTestGrid, TestPiece};
use crate::model::{DocumentError, Point, Shape};
use crate::path_ops::{BooleanOperation, combine};
use crate::raster::{BitmapMode, EngraveSettings, Halftone, RasterAssetRef};
use crate::text::{FontRef, TextPlacement, TextSpec};
use kurbo::Shape as _;
use serde::{Deserialize, Serialize};

const TEXT_PT: [f64; 7] = [10., 8., 6., 5., 4., 3., 2.];
const HOLES_MM: [f64; 7] = [3., 2., 1.5, 1., 0.7, 0.5, 0.3];
const LINES_MM: [f64; 7] = [1., 0.7, 0.5, 0.4, 0.3, 0.2, 0.1];
/// Bars in a group of line pairs; the gaps are as wide as the bars.
const BARS: usize = 5;
/// From one sample to the next, and the space its row leaves for it.
const COLUMN_MM: f64 = 16.;
const ROW_MM: f64 = 15.;
const LABEL_PT: f64 = 8.;
const NAME_MM: f64 = 30.;
/// A square with a hole, and the length of the bars.
const SQUARE_MM: f64 = 8.;
const GRADIENT_MM: (f64, f64) = (50., 8.);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DetailTestKind {
    FineDetail,
    ImageModes,
}

/// What to engrave and how.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DetailTest {
    pub kind: DetailTestKind,
    #[schemars(range(min = 1, max = 100))]
    pub power_percent: f64,
    #[schemars(range(min = 1, max = 400))]
    pub speed_mm_s: f64,
    #[schemars(range(min = 10, max = 300))]
    pub density_lines_per_cm: u16,
}
impl Default for DetailTest {
    fn default() -> Self {
        Self {
            kind: DetailTestKind::FineDetail,
            power_percent: LABEL_SETTINGS.power_percent,
            speed_mm_s: LABEL_SETTINGS.speed_mm_s,
            density_lines_per_cm: 100,
        }
    }
}

type Piece = (TestPiece, Option<VectorAssignment>);

impl DetailTest {
    pub fn validate(&self) -> Result<(), DocumentError> {
        for (name, value, low, high) in [
            ("Power (%)", self.power_percent, 1., 100.),
            ("Speed (mm/s)", self.speed_mm_s, 1., 400.),
            (
                "Lines per cm",
                f64::from(self.density_lines_per_cm),
                10.,
                300.,
            ),
        ] {
            if !(low..=high).contains(&value) {
                return Err(format!("{name} must be between {low} and {high}").into());
            }
        }
        Ok(())
    }

    /// The samples and their labels, each with its processing; pictures carry
    /// theirs in the shape.
    pub fn layout(&self, font: &FontRef) -> Result<Vec<Piece>, DocumentError> {
        self.validate()?;
        match self.kind {
            DetailTestKind::FineDetail => self.fine_detail(font),
            DetailTestKind::ImageModes => self.image_modes(font),
        }
    }

    /// Engrave with the test's settings.
    fn engraved(&self) -> Option<VectorAssignment> {
        let mut binding = VectorAssignment::defaults(0);
        binding.active_operation = VectorOperation::Fill;
        binding.fill.origin = ProfileOrigin::Custom;
        let fill = &mut binding.fill.settings;
        fill.power_percent = self.power_percent;
        fill.speed_mm_s = self.speed_mm_s;
        fill.passes = 1;
        fill.density_lines_per_cm = self.density_lines_per_cm;
        Some(binding)
    }

    fn fine_detail(&self, font: &FontRef) -> Result<Vec<Piece>, DocumentError> {
        let mut pieces = Vec::new();
        let rows: [(&str, [f64; 7]); 4] = [
            ("Text (pt)", TEXT_PT),
            ("Holes (mm)", HOLES_MM),
            ("Upright lines (mm)", LINES_MM),
            ("Flat lines (mm)", LINES_MM),
        ];
        for (row, (name, sizes)) in rows.into_iter().enumerate() {
            let top = row as f64 * ROW_MM;
            pieces.push(label(
                name,
                font,
                TextPlacement::TopLeft {
                    left_x_mm: -NAME_MM,
                    top_y_mm: top + 3.,
                },
            ));
            for (column, size) in sizes.into_iter().enumerate() {
                let middle = (column as f64 + 0.5) * COLUMN_MM;
                pieces.push(label(&size.to_string(), font, centred(middle, top - 1.5)));
                let sample = if row == 0 {
                    TestPiece::Text(
                        TextSpec::new("Abc 12", font.clone(), size),
                        centred(middle, top + 5.),
                    )
                } else {
                    TestPiece::Shape(Shape::Outline {
                        id: 0,
                        outline: match row {
                            1 => square_with_hole(size)?,
                            2 => bars(size, true),
                            _ => bars(size, false),
                        },
                        transform: CurveTransform {
                            translate_x: middle,
                            translate_y: top + SQUARE_MM / 2.,
                            ..Default::default()
                        },
                    })
                };
                pieces.push((sample, self.engraved()));
            }
        }
        Ok(pieces)
    }

    fn image_modes(&self, font: &FontRef) -> Result<Vec<Piece>, DocumentError> {
        // One pixel per scan line, so no mode has to resample the gradient.
        let pixel_mm = 10. / f64::from(self.density_lines_per_cm);
        let pixels = |mm: f64| (mm / pixel_mm).round().max(2.) as u32;
        let (width, height) = (pixels(GRADIENT_MM.0), pixels(GRADIENT_MM.1));
        let rgba: Vec<u8> = (0..height)
            .flat_map(|_| 0..width)
            .flat_map(|x| {
                let gray = (f64::from(x) * 255. / f64::from(width - 1)).round() as u8;
                [gray, gray, gray, 255]
            })
            .collect();
        let gradient = crate::raster::encode_png(width, height, &rgba)
            .and_then(|png| crate::raster::decode_png(&png))
            .map(RasterAssetRef::new)?;
        let mut pieces = Vec::new();
        for (index, mode) in BitmapMode::ALL.into_iter().enumerate() {
            let left = (index % 2) as f64 * (GRADIENT_MM.0 + 6.);
            let top = (index / 2) as f64 * ROW_MM;
            let above = centred(left + GRADIENT_MM.0 / 2., top - 1.5);
            pieces.push(label(mode.label(), font, above));
            let engrave = EngraveSettings {
                power_percent: self.power_percent,
                speed_mm_s: self.speed_mm_s,
                density_lines_cm: self.density_lines_per_cm,
                mode,
                halftone: Halftone {
                    // At least two scan lines, however far apart they are.
                    spacing_mm: Halftone::default().spacing_mm.max(2. * pixel_mm),
                    ..Default::default()
                },
                ..Default::default()
            };
            engrave.validate()?;
            pieces.push((
                TestPiece::Shape(Shape::Bitmap {
                    id: 0,
                    asset: gradient.clone(),
                    transform: CurveTransform {
                        scale_x: pixel_mm,
                        scale_y: pixel_mm,
                        translate_x: left,
                        translate_y: top,
                        ..Default::default()
                    },
                    engrave,
                }),
                None,
            ));
        }
        Ok(pieces)
    }
}

fn centred(center_x_mm: f64, baseline_y_mm: f64) -> TextPlacement {
    TextPlacement::Centered {
        center_x_mm,
        baseline_y_mm,
    }
}

fn label(text: &str, font: &FontRef, placement: TextPlacement) -> Piece {
    (
        TestPiece::Text(TextSpec::new(text, font.clone(), LABEL_PT), placement),
        Some(MaterialTestGrid::label_assignment(0)),
    )
}

/// A closed box around the origin, moved by (`x`, `y`).
fn rectangle(x: f64, y: f64, width: f64, height: f64) -> OutlineContour {
    let corner = |sx: f64, sy: f64| Point {
        x: x + sx * width / 2.,
        y: y + sy * height / 2.,
    };
    let start = corner(-1., -1.);
    OutlineContour {
        start,
        segments: [corner(1., -1.), corner(1., 1.), corner(-1., 1.), start]
            .map(|to| CurveSegment::Line { to })
            .to_vec(),
        closed: true,
    }
}

/// An engraved square that leaves a round hole of this diameter bare.
fn square_with_hole(diameter: f64) -> Result<CompoundOutline, DocumentError> {
    let half = SQUARE_MM / 2.;
    let square = kurbo::Rect::new(-half, -half, half, half).to_path(1e-4);
    let hole = kurbo::Circle::new((0., 0.), diameter / 2.).to_path(1e-4);
    combine(&[square, hole], BooleanOperation::Subtract)
        .ok()
        .and_then(|mut outlines| outlines.pop())
        .ok_or_else(|| "A hole of the test can't be drawn".into())
}

/// Bars this wide with gaps as wide between them.
fn bars(width: f64, upright: bool) -> CompoundOutline {
    let contours = (0..BARS)
        .map(|bar| {
            let offset = (bar as f64 - (BARS - 1) as f64 / 2.) * 2. * width;
            if upright {
                rectangle(offset, 0., width, SQUARE_MM)
            } else {
                rectangle(0., offset, SQUARE_MM, width)
            }
        })
        .collect();
    CompoundOutline { contours }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point as At;

    fn font() -> FontRef {
        FontRef {
            family: "Lato".into(),
            style: "Regular".into(),
            postscript_name: String::new(),
            sha256: String::new(),
            face_index: 0,
        }
    }
    fn pieces(kind: DetailTestKind) -> Vec<Piece> {
        let test = DetailTest {
            kind,
            ..Default::default()
        };
        test.layout(&font()).unwrap()
    }

    #[test]
    fn holes_and_lines_have_the_labelled_sizes() {
        let outlines: Vec<_> = pieces(DetailTestKind::FineDetail)
            .into_iter()
            .filter_map(|(piece, binding)| match piece {
                TestPiece::Shape(shape) => {
                    assert_eq!(binding.unwrap().active_operation, VectorOperation::Fill);
                    Some(crate::path_ops::world_path(&shape).unwrap())
                }
                TestPiece::Text(..) => None,
            })
            .collect();
        assert_eq!(outlines.len(), 3 * 7);
        for (hole, (path, diameter)) in outlines.iter().zip(HOLES_MM).enumerate() {
            let centre = At::new((hole as f64 + 0.5) * COLUMN_MM, ROW_MM + SQUARE_MM / 2.);
            for degrees in [0f64, 45., 90., 200.] {
                let (sin, cos) = degrees.to_radians().sin_cos();
                let at = |r: f64| centre + kurbo::Vec2::new(cos * r, sin * r);
                assert_eq!(path.winding(at(diameter / 2. - 0.01)), 0, "{diameter}");
                assert_ne!(path.winding(at(diameter / 2. + 0.01)), 0, "{diameter}");
            }
        }
        for (path, width) in outlines[7..]
            .iter()
            .zip(LINES_MM.into_iter().chain(LINES_MM))
        {
            let area = path.area().abs();
            assert!((area - BARS as f64 * width * SQUARE_MM).abs() < 1e-9);
            let bounds = path.bounding_box();
            let across = bounds.width().min(bounds.height());
            let along = bounds.width().max(bounds.height());
            let expected = (2 * BARS - 1) as f64 * width;
            assert!((across - expected.min(SQUARE_MM)).abs() < 1e-9, "{width}");
            assert!((along - expected.max(SQUARE_MM)).abs() < 1e-9, "{width}");
            assert!(along < COLUMN_MM.min(ROW_MM - 3.), "{width}");
        }
    }

    #[test]
    fn every_image_mode_engraves_the_same_gradient() {
        let pieces = pieces(DetailTestKind::ImageModes);
        let mut modes = Vec::new();
        let mut hashes = std::collections::HashSet::new();
        for pair in pieces.chunks(2) {
            let (TestPiece::Text(name, _), TestPiece::Shape(shape)) = (&pair[0].0, &pair[1].0)
            else {
                panic!("a label, then its picture");
            };
            let Shape::Bitmap { asset, engrave, .. } = shape else {
                panic!("a picture");
            };
            assert_eq!(name.text, engrave.mode.label());
            assert_eq!(asset.info.pixel_width, 500);
            assert_eq!(engrave.density_lines_cm, 100);
            hashes.insert(asset.info.sha256.clone());
            modes.push(engrave.mode);
        }
        assert_eq!(modes, BitmapMode::ALL);
        assert_eq!(hashes.len(), 1);
    }

    #[test]
    fn every_line_density_lays_out_and_bad_settings_are_refused() {
        for kind in [DetailTestKind::FineDetail, DetailTestKind::ImageModes] {
            let with = |edit: &dyn Fn(&mut DetailTest)| {
                let mut test = DetailTest {
                    kind,
                    ..Default::default()
                };
                edit(&mut test);
                test.layout(&font()).map(|pieces| pieces.len())
            };
            for density in [10, 33, 300] {
                assert!(with(&|test| test.density_lines_per_cm = density).is_ok());
            }
            assert!(with(&|test| test.density_lines_per_cm = 9).is_err());
            assert!(with(&|test| test.density_lines_per_cm = 301).is_err());
            assert!(with(&|test| test.power_percent = f64::NAN).is_err());
            assert!(with(&|test| test.power_percent = 101.).is_err());
            assert!(with(&|test| test.speed_mm_s = 0.).is_err());
        }
    }
}
