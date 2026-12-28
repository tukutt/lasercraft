//! Warping shapes and images: presets, a custom envelope or a four-corner
//! perspective, over one box round everything warped together.
//!
//! A warped object is drawn and processed as an ordinary outline or image.
//! The document keeps its original beside it, so the warp can be changed or
//! released later. Moving, scaling or turning the warped object only changes
//! its transform; releasing gives the original the same move. An edit of its
//! geometry, such as moving a node, makes it an object of its own.
use crate::compound::CompoundOutline;
use crate::curves::CurveTransform;
use crate::model::{Document, DocumentError, Point, Shape};
use crate::raster::{RasterAssetRef, RasterError};
use crate::warp::{ENVELOPE_LIMIT, InkBox, Warp, WarpStyle, deform};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Most pixels a warped image is made of.
pub const MAX_WARPED_PIXELS: f64 = (1u32 << 24) as f64;
/// Corners this close to a line (share of the box's area) have no inside.
const FLAT: f64 = 1e-3;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShapeWarp {
    /// A preset or custom envelope, for shapes only.
    Bend(Warp),
    /// The box's four corners moved, for shapes and images. Straight lines stay straight.
    Perspective(Perspective),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Perspective {
    /// How far the top left, top right, bottom right and bottom left corners move, as [x, y]
    /// in half box sizes (-2 to 2, y down).
    pub corners: [[f64; 2]; 4],
}

/// The box warped, in the place of the originals.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a warped object was made from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarpedShape {
    pub shape_id: u64,
    pub original: Shape,
    pub frame: Frame,
    pub warp: ShapeWarp,
    /// The transform the warped object was made with; what was done to it
    /// since is the difference.
    pub placed: CurveTransform,
}

fn invalid(message: impl Into<String>) -> DocumentError {
    DocumentError::Invalid(message.into())
}

impl Frame {
    fn half(&self) -> (f64, f64) {
        let least = self.width.hypot(self.height).max(1e-6) * 1e-3;
        ((self.width / 2.).max(least), (self.height / 2.).max(least))
    }
    /// The point at (s, t), -1 to 1 across and down the box.
    fn at(&self, s: f64, t: f64) -> Point {
        let (a, c) = self.half();
        Point {
            x: self.x + self.width / 2. + s * a,
            y: self.y + self.height / 2. + t * c,
        }
    }
    fn place_of(&self, p: Point) -> [f64; 2] {
        let (a, c) = self.half();
        [
            (p.x - self.x - self.width / 2.) / a,
            (p.y - self.y - self.height / 2.) / c,
        ]
    }
    fn ink_box(&self, warp: Warp) -> InkBox {
        let (a, c) = self.half();
        let center = self.at(0., 0.);
        InkBox::new(warp, center, a, c)
    }
    fn valid(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
            && self.width >= 0.
            && self.height >= 0.
    }
}

/// The corners of the box, clockwise from the top left.
const CORNERS: [(f64, f64); 4] = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)];

/// A projective map, row by row.
type Matrix = [[f64; 3]; 3];

fn project(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    let [u, v, w] = m.map(|r| r[0] * x + r[1] * y + r[2]);
    (u / w, v / w)
}

/// The inverse up to a factor, which a projective map doesn't mind.
fn inverse(m: &Matrix) -> Matrix {
    std::array::from_fn(|r| {
        std::array::from_fn(|c| {
            let (a, b) = ((c + 1) % 3, (c + 2) % 3);
            let (d, e) = ((r + 1) % 3, (r + 2) % 3);
            m[a][d] * m[b][e] - m[a][e] * m[b][d]
        })
    })
}

impl Perspective {
    fn moved(&self, frame: &Frame) -> [Point; 4] {
        std::array::from_fn(|i| {
            let ((s, t), [ds, dt]) = (CORNERS[i], self.corners[i]);
            frame.at(s + ds, t + dt)
        })
    }
    /// From the unit square over the box to the moved corners.
    fn matrix(&self, frame: &Frame) -> Result<Matrix, DocumentError> {
        let q = self.moved(frame);
        let (a, c) = frame.half();
        for i in 0..4 {
            let (p, n, m) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
            let cross = (n.x - p.x) * (m.y - n.y) - (n.y - p.y) * (m.x - n.x);
            if cross.is_nan() || cross <= FLAT * 4. * a * c {
                return Err(invalid(
                    "The four corners must keep their order and bulge outwards",
                ));
            }
        }
        let (d1, d2) = (
            (q[1].x - q[2].x, q[1].y - q[2].y),
            (q[3].x - q[2].x, q[3].y - q[2].y),
        );
        let sum = (
            q[0].x - q[1].x + q[2].x - q[3].x,
            q[0].y - q[1].y + q[2].y - q[3].y,
        );
        let det = d1.0 * d2.1 - d2.0 * d1.1;
        let g = (sum.0 * d2.1 - d2.0 * sum.1) / det;
        let h = (d1.0 * sum.1 - sum.0 * d1.1) / det;
        Ok([
            [
                q[1].x - q[0].x + g * q[1].x,
                q[3].x - q[0].x + h * q[3].x,
                q[0].x,
            ],
            [
                q[1].y - q[0].y + g * q[1].y,
                q[3].y - q[0].y + h * q[3].y,
                q[0].y,
            ],
            [g, h, 1.],
        ])
    }
}

impl ShapeWarp {
    pub fn validate(&self) -> Result<(), DocumentError> {
        match self {
            Self::Bend(warp) => warp.validate().map_err(invalid),
            Self::Perspective(p) => p
                .corners
                .iter()
                .flatten()
                .all(|v| v.is_finite() && v.abs() <= ENVELOPE_LIMIT)
                .then_some(())
                .ok_or_else(|| invalid("The corners must stay within two box sizes")),
        }
    }
    /// The handles that shape a custom envelope or a perspective, on `frame`.
    pub fn handles(&self, frame: &Frame) -> Vec<Point> {
        match self {
            Self::Bend(warp) if warp.style == WarpStyle::Custom => {
                frame.ink_box(*warp).handles().to_vec()
            }
            Self::Bend(_) => Vec::new(),
            Self::Perspective(p) => p.moved(frame).to_vec(),
        }
    }
    /// This warp with handle `index` moved to `at`, as far as it may go.
    pub fn with_handle_at(mut self, frame: &Frame, index: usize, at: Point) -> Self {
        match &mut self {
            Self::Bend(warp) => *warp = frame.ink_box(*warp).with_handle_at(index, at),
            Self::Perspective(p) => {
                let ([s, t], (cs, ct)) = (frame.place_of(at), CORNERS[index]);
                p.corners[index] =
                    [s - cs, t - ct].map(|v| v.clamp(-ENVELOPE_LIMIT, ENVELOPE_LIMIT));
            }
        }
        self
    }

    fn outline(
        &self,
        outline: &CompoundOutline,
        frame: &Frame,
    ) -> Result<CompoundOutline, DocumentError> {
        let diagonal = frame.width.hypot(frame.height).max(1e-6);
        match self {
            Self::Bend(warp) => {
                let b = frame.ink_box(*warp);
                deform(outline, diagonal, b.scale(), false, |p| b.map(p))
            }
            Self::Perspective(p) => {
                let matrix = p.matrix(frame)?;
                let (a, c) = frame.half();
                deform(outline, diagonal, a.max(c), true, |p| {
                    let [s, t] = frame.place_of(p);
                    let (x, y) = project(&matrix, (s + 1.) / 2., (t + 1.) / 2.);
                    Point { x, y }
                })
            }
        }
        .map_err(|e| invalid(format!("That warp doesn't work on this shape: {e}")))
    }

    /// The image in perspective, made of at most `max_pixels`.
    fn image(
        &self,
        asset: &RasterAssetRef,
        transform: CurveTransform,
        frame: &Frame,
        max_pixels: f64,
    ) -> Result<(RasterAssetRef, CurveTransform), DocumentError> {
        let Self::Perspective(p) = self else {
            return Err(invalid("Images take the four-corner perspective only"));
        };
        let matrix = p.matrix(frame)?;
        let (a, c) = frame.half();
        let center = frame.at(0., 0.);
        // From the image's pixels to the unit square over the box.
        let to_square = kurbo::Affine::scale_non_uniform(0.5 / a, 0.5 / c)
            * kurbo::Affine::translate((a - center.x, c - center.y))
            * transform.affine();
        let to_pixels = to_square.inverse();
        let (w, h) = (
            f64::from(asset.info.pixel_width),
            f64::from(asset.info.pixel_height),
        );
        let corners = [(0., 0.), (w, 0.), (w, h), (0., h)].map(|corner| {
            let p = to_square * kurbo::Point::from(corner);
            project(&matrix, p.x, p.y)
        });
        let ends = |f: fn(&(f64, f64)) -> f64| {
            let v = corners.iter().map(f);
            (
                v.clone().fold(f64::INFINITY, f64::min),
                v.fold(f64::NEG_INFINITY, f64::max),
            )
        };
        let ((x0, x1), (y0, y1)) = (ends(|p| p.0), ends(|p| p.1));
        let (width_mm, height_mm) = (x1 - x0, y1 - y0);
        // As fine as the source, within the limit.
        let density = transform.affine().determinant().abs().sqrt().recip();
        let density = density.min((max_pixels / (width_mm * height_mm)).sqrt());
        if !density.is_finite() || !to_pixels.is_finite() {
            return Err(RasterError::Invalid.into());
        }
        let size = |mm: f64| (mm * density).round().max(1.) as u32;
        let (width, height) = (size(width_mm), size(height_mm));
        let pixel = (width_mm / f64::from(width), height_mm / f64::from(height));
        let back = inverse(&matrix);
        let source = asset.asset()?;
        let rgba = source.rgba_bytes();
        let columns = asset.info.pixel_width as usize;
        let mut out = vec![0; width as usize * height as usize * 4];
        for (i, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (col, row) = (i % width as usize, i / width as usize);
            let (u, v) = project(
                &back,
                x0 + (col as f64 + 0.5) * pixel.0,
                y0 + (row as f64 + 0.5) * pixel.1,
            );
            let at = to_pixels * kurbo::Point::new(u, v);
            if !(at.x >= 0. && at.y >= 0. && at.x < w && at.y < h) {
                continue;
            }
            // Bilinear between pixel centres, colours weighted by opacity.
            let (x, y) = (at.x - 0.5, at.y - 0.5);
            let (fx, fy) = (x - x.floor(), y - y.floor());
            let clamp = |v: f64, max: f64| v.clamp(0., max - 1.) as usize;
            let mut sum = [0.; 4];
            for (dx, dy, weight) in [
                (0., 0., (1. - fx) * (1. - fy)),
                (1., 0., fx * (1. - fy)),
                (0., 1., (1. - fx) * fy),
                (1., 1., fx * fy),
            ] {
                let at = clamp(y.floor() + dy, h) * columns + clamp(x.floor() + dx, w);
                let p = &rgba[at * 4..at * 4 + 4];
                let alpha = f64::from(p[3]) * weight;
                for k in 0..3 {
                    sum[k] += f64::from(p[k]) * alpha;
                }
                sum[3] += alpha;
            }
            if sum[3] > 0. {
                for k in 0..3 {
                    out[k] = (sum[k] / sum[3]).round() as u8;
                }
                out[3] = sum[3].round() as u8;
            }
        }
        let png = crate::raster::encode_png(width, height, &out)?;
        let placed =
            kurbo::Affine::translate((x0, y0)) * kurbo::Affine::scale_non_uniform(pixel.0, pixel.1);
        Ok((
            RasterAssetRef::new(crate::raster::decode_png(&png)?),
            CurveTransform::from_affine(placed).map_err(|e| invalid(e.to_string()))?,
        ))
    }

    fn apply(
        &self,
        original: &Shape,
        frame: &Frame,
        max_pixels: f64,
    ) -> Result<Shape, DocumentError> {
        let id = original.id();
        if let Shape::Bitmap {
            asset,
            transform,
            engrave,
            ..
        } = original
        {
            let (asset, transform) = self.image(asset, *transform, frame, max_pixels)?;
            return Ok(Shape::Bitmap {
                id,
                asset,
                transform,
                engrave: *engrave,
            });
        }
        let outline = crate::node_edit::outline(&crate::node_edit::editable(original)?)?;
        Ok(Shape::Outline {
            id,
            outline: self.outline(&outline, frame)?,
            transform: CurveTransform::default(),
        })
    }
}

/// What was done to an object with `transform` since it was `placed`.
fn since(placed: CurveTransform, transform: CurveTransform) -> kurbo::Affine {
    if placed == transform {
        kurbo::Affine::IDENTITY
    } else {
        transform.affine() * placed.affine().inverse()
    }
}

/// Whether two shapes differ by no more than their transform and settings.
fn same_geometry(a: &Shape, b: &Shape) -> bool {
    match (a, b) {
        (Shape::Outline { outline: a, .. }, Shape::Outline { outline: b, .. }) => a == b,
        (Shape::Bitmap { asset: a, .. }, Shape::Bitmap { asset: b, .. }) => a == b,
        _ => false,
    }
}

impl Document {
    pub fn warped_shape(&self, id: u64) -> Option<&WarpedShape> {
        self.warped_shapes.iter().find(|w| w.shape_id == id)
    }

    /// The box and warp to start from for `ids`: what they were warped with
    /// together, or the box round them and no warp.
    pub fn warp_start(&self, ids: &[u64]) -> Result<(Frame, Option<ShapeWarp>), DocumentError> {
        let warped: Vec<_> = ids.iter().filter_map(|id| self.warped_shape(*id)).collect();
        if let Some(first) = warped.first() {
            if warped.len() != ids.len() || warped.iter().any(|w| w.frame != first.frame) {
                return Err(invalid(
                    "Some of these objects are already warped; release them, or select those warped together",
                ));
            }
            return Ok((first.frame, Some(first.warp)));
        }
        let mut ends: Option<[f64; 4]> = None;
        for shape in self.shapes.iter().filter(|s| ids.contains(&s.id())) {
            if matches!(shape, Shape::Text { .. } | Shape::Code { .. }) {
                return Err(invalid(
                    "Text has a Warp of its own; convert text and codes to a path to warp them with shapes",
                ));
            }
            let (x, y, w, h) = shape.bounds();
            let [l, t, r, b] = ends.unwrap_or([x, y, x + w, y + h]);
            ends = Some([l.min(x), t.min(y), r.max(x + w), b.max(y + h)]);
        }
        let [l, t, r, b] = ends.ok_or_else(|| invalid("Select shapes or images to warp"))?;
        Ok((
            Frame {
                x: l,
                y: t,
                width: r - l,
                height: b - t,
            },
            None,
        ))
    }

    /// What was done to the warped shape `id` since it was warped.
    pub fn warp_moved(&self, id: u64) -> kurbo::Affine {
        let shape = self.shapes.iter().find(|s| s.id() == id);
        (self.warped_shape(id).zip(shape)).map_or(kurbo::Affine::IDENTITY, |(record, shape)| {
            since(record.placed, shape.transform())
        })
    }

    /// Warp the shapes `ids` as one, from their originals when they are
    /// warped already. Images are made of at most `max_pixels`.
    pub fn warp_shapes(
        &mut self,
        ids: &[u64],
        warp: ShapeWarp,
        max_pixels: f64,
    ) -> Result<(), DocumentError> {
        warp.validate()?;
        let (frame, _) = self.warp_start(ids)?;
        for shape in self.shapes.iter_mut().filter(|s| ids.contains(&s.id())) {
            let id = shape.id();
            let record = self.warped_shapes.iter().position(|w| w.shape_id == id);
            let (original, moved) = match record {
                Some(at) => {
                    let old = self.warped_shapes.remove(at);
                    let moved = since(old.placed, shape.transform());
                    (with_settings(old.original, shape), moved)
                }
                None => (shape.clone(), kurbo::Affine::IDENTITY),
            };
            let mut warped = warp.apply(&original, &frame, max_pixels)?;
            let placed = warped.transform();
            if moved != kurbo::Affine::IDENTITY {
                warped.retransform(moved)?;
            }
            *shape = warped;
            self.warped_shapes.push(WarpedShape {
                shape_id: id,
                original,
                frame,
                warp,
                placed,
            });
        }
        self.warped_shapes.sort_by_key(|w| w.shape_id);
        Ok(())
    }

    /// Give the warped shapes among `ids` their originals back, where they
    /// are now. Returns the ids released.
    pub fn release_warps(&mut self, ids: &[u64]) -> Result<Vec<u64>, DocumentError> {
        let mut released = Vec::new();
        for shape in self.shapes.iter_mut().filter(|s| ids.contains(&s.id())) {
            let id = shape.id();
            let Some(at) = self.warped_shapes.iter().position(|w| w.shape_id == id) else {
                continue;
            };
            let record = self.warped_shapes.remove(at);
            let moved = since(record.placed, shape.transform());
            let mut original = with_settings(record.original, shape);
            if moved != kurbo::Affine::IDENTITY {
                original.retransform(moved)?;
            }
            *shape = original;
            released.push(id);
        }
        Ok(released)
    }

    /// Forget the original of a warped shape whose geometry an edit changed,
    /// so releasing never undoes that edit.
    pub fn keep_warps(&mut self, previous: &Self) {
        if self.warped_shapes.is_empty() {
            return;
        }
        let shapes: HashMap<u64, &Shape> = self.shapes.iter().map(|s| (s.id(), s)).collect();
        self.warped_shapes.retain(|record| {
            let Some(now) = shapes.get(&record.shape_id) else {
                return false;
            };
            // A new or changed warp comes with its geometry.
            previous.warped_shape(record.shape_id) != Some(record)
                || (previous.shapes.iter())
                    .find(|s| s.id() == record.shape_id)
                    .is_some_and(|before| before == *now || same_geometry(before, now))
        });
    }

    /// Give copies the originals of the warped shapes they copy.
    pub fn copy_warps(&mut self, source: &Self, map: &HashMap<u64, u64>) {
        for record in &source.warped_shapes {
            if let Some(&id) = map.get(&record.shape_id) {
                let mut record = record.clone();
                record.shape_id = id;
                record.original.set_id(id);
                self.warped_shapes.push(record);
            }
        }
        self.warped_shapes.sort_by_key(|w| w.shape_id);
    }

    /// The images kept as originals of warped ones.
    pub(crate) fn warped_images(&self) -> impl Iterator<Item = &RasterAssetRef> {
        self.warped_shapes.iter().filter_map(|w| match &w.original {
            Shape::Bitmap { asset, .. } => Some(asset),
            _ => None,
        })
    }

    pub(crate) fn validate_warps(&self) -> Result<(), DocumentError> {
        let shapes: HashMap<u64, &Shape> = self.shapes.iter().map(|s| (s.id(), s)).collect();
        let mut last = 0;
        for record in &self.warped_shapes {
            let id = record.shape_id;
            let matches = match (shapes.get(&id), &record.original) {
                (Some(Shape::Bitmap { .. }), Shape::Bitmap { .. }) => true,
                (Some(Shape::Outline { .. }), original) => !matches!(
                    original,
                    Shape::Bitmap { .. } | Shape::Text { .. } | Shape::Code { .. }
                ),
                _ => false,
            };
            if id <= last || !matches || record.original.id() != id {
                return Err(invalid(
                    "A warped object doesn't match the original kept with it",
                ));
            }
            last = id;
            record.warp.validate()?;
            record
                .placed
                .validate()
                .and_then(|()| record.original.transform().validate())
                .map_err(|e| invalid(e.to_string()))?;
            if !record.frame.valid() {
                return Err(invalid("A warped object's box is invalid"));
            }
        }
        Ok(())
    }
}

/// `original` with the engraving settings its warped image has now.
fn with_settings(mut original: Shape, now: &Shape) -> Shape {
    if let (Shape::Bitmap { engrave, .. }, Shape::Bitmap { engrave: now, .. }) =
        (&mut original, now)
    {
        *engrave = *now;
    }
    original
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::{EngraveSettings, decode_png};

    fn square(id: u64, x: f64, y: f64, side: f64) -> Shape {
        Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x,
            y,
            width: side,
            height: side,
            transform: Default::default(),
        }
    }
    /// 40 × 40 px at 0.5 mm, white with a black left half, at (10, 10).
    fn image(id: u64) -> Shape {
        let image = image::RgbaImage::from_fn(40, 40, |x, _| {
            let v = if x < 20 { 0 } else { 255 };
            image::Rgba([v, v, v, 255])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        Shape::Bitmap {
            id,
            asset: RasterAssetRef::new(decode_png(png.get_ref()).unwrap()),
            transform: CurveTransform {
                scale_x: 0.5,
                scale_y: 0.5,
                translate_x: 10.,
                translate_y: 10.,
                ..Default::default()
            },
            engrave: EngraveSettings::default(),
        }
    }
    fn document(shapes: Vec<Shape>) -> Document {
        Document {
            shapes,
            ..Default::default()
        }
        .with_vector_bindings()
    }
    /// The top edge half as long, centred.
    fn tapered() -> ShapeWarp {
        ShapeWarp::Perspective(Perspective {
            corners: [[0.5, 0.], [-0.5, 0.], [0., 0.], [0., 0.]],
        })
    }
    fn close(a: (f64, f64, f64, f64), b: [f64; 4]) -> bool {
        [a.0 - b[0], a.1 - b[1], a.2 - b[2], a.3 - b[3]]
            .iter()
            .all(|d| d.abs() < 1e-3)
    }

    #[test]
    fn a_perspective_moves_corners_exactly_and_keeps_lines_straight() {
        let mut d = document(vec![square(1, 10., 10., 20.), square(2, 10., 10., 10.)]);
        d.warp_shapes(&[1, 2], tapered(), 1e6).unwrap();
        d.validate().unwrap();
        let corners = |index: usize| {
            let Shape::Outline { outline, .. } = &d.shapes[index] else {
                panic!("an outline")
            };
            assert!(
                (outline.contours[0].segments.iter())
                    .all(|s| matches!(s, crate::curves::CurveSegment::Line { .. }))
            );
            let c = &outline.contours[0];
            let mut points = vec![c.start];
            points.extend(c.segments.iter().map(|s| s.to()));
            points
        };
        let has = |points: &[Point], x: f64, y: f64| {
            assert!(
                (points.iter()).any(|p| (p.x - x).hypot(p.y - y) < 1e-9),
                "{x} {y}: {points:?}"
            );
        };
        for (x, y) in [(15., 10.), (25., 10.), (30., 30.), (10., 30.)] {
            has(&corners(0), x, y);
        }
        // The centre of the box goes to where the diagonals cross: a third
        // of the way down, by the ratio of the parallel sides.
        has(&corners(1), 20., 10. + 20. / 3.);
    }

    #[test]
    fn an_image_tapers_with_its_pixels_and_comes_back_whole() {
        let mut d = document(vec![image(1)]);
        let before = d.clone();
        d.warp_shapes(&[1], tapered(), 1e6).unwrap();
        d.validate().unwrap();
        assert!(close(d.shapes[0].bounds(), [10., 10., 20., 20.]));
        let Shape::Bitmap {
            asset, transform, ..
        } = &d.shapes[0]
        else {
            panic!("an image")
        };
        let pixel = |x: f64, y: f64| {
            let p = transform.affine().inverse() * kurbo::Point::new(x, y);
            let at = (p.y as usize * asset.info.pixel_width as usize + p.x as usize) * 4;
            let rgba = asset.asset().unwrap().rgba_bytes();
            (rgba[at], rgba[at + 3])
        };
        // Beside the short top edge nothing is left; the halves still meet
        // in the middle.
        assert_eq!(pixel(11., 11.).1, 0);
        assert_eq!(pixel(29., 11.).1, 0);
        for y in [11., 20., 29.] {
            assert_eq!(pixel(19., y), (0, 255));
            assert_eq!(pixel(21., y), (255, 255));
        }
        // Both images are saved with the project.
        assert_eq!(crate::raster::assets(&d).unwrap().len(), 2);
        assert_eq!(d.release_warps(&[1]).unwrap(), [1]);
        assert_eq!(d, before);
    }

    #[test]
    fn a_warp_is_changed_from_the_original_and_released_where_the_object_is_now() {
        let bend = |value| {
            ShapeWarp::Bend(Warp {
                value,
                ..Default::default()
            })
        };
        let mut d = document(vec![square(1, 10., 10., 20.), square(2, 40., 10., 20.)]);
        let original = d.clone();
        d.warp_shapes(&[1, 2], bend(40.), 1e6).unwrap();
        let once = d.clone();
        d.warp_shapes(&[1, 2], bend(-70.), 1e6).unwrap();
        assert_ne!(d, once);
        d.warp_shapes(&[1, 2], bend(40.), 1e6).unwrap();
        assert_eq!(d, once, "bends never add up");
        let before = d.clone();
        let double = kurbo::Affine::translate((5., 7.)) * kurbo::Affine::scale(2.);
        for shape in &mut d.shapes {
            shape.retransform(double).unwrap();
        }
        d.keep_warps(&before);
        d.warp_shapes(&[1, 2], bend(10.), 1e6).unwrap();
        assert_eq!(d.release_warps(&[1, 2]).unwrap(), [1, 2]);
        assert!(close(d.shapes[0].bounds(), [25., 27., 40., 40.]));
        assert!(close(d.shapes[1].bounds(), [85., 27., 40., 40.]));
        assert!(d.warped_shapes.is_empty() && original.warped_shapes.is_empty());
        // Editing the outline itself makes it an object of its own.
        let mut edited = once.clone();
        let Shape::Outline { outline, .. } = &mut edited.shapes[0] else {
            panic!("an outline")
        };
        outline.contours[0].start.x += 1.;
        edited.keep_warps(&once);
        assert!(edited.warped_shape(1).is_none() && edited.warped_shape(2).is_some());
    }

    #[test]
    fn a_warped_project_reopens_with_its_originals() {
        let mut d = document(vec![image(1), square(2, 50., 10., 20.)]);
        d.warp_shapes(&[1, 2], tapered(), 1e6).unwrap();
        let bytes = crate::project::encode_project(&d).unwrap();
        let mut opened =
            crate::project::decode_project(&bytes, &crate::text::FontRegistry::bundled()).unwrap();
        assert_eq!(opened, d);
        opened.release_warps(&[1, 2]).unwrap();
        assert!(opened.shapes[0].bounds() == (10., 10., 20., 20.));
        crate::project::encode_project(&opened).unwrap();
    }

    #[test]
    fn what_can_t_be_warped_says_why_and_stays() {
        let mut d = document(vec![image(1), square(2, 50., 10., 20.)]);
        let before = d.clone();
        let crossed = ShapeWarp::Perspective(Perspective {
            corners: [[2., 0.], [-2., 0.], [0., 0.], [0., 0.]],
        });
        let far = ShapeWarp::Perspective(Perspective {
            corners: [[-3., 0.], [0., 0.], [0., 0.], [0., 0.]],
        });
        for (ids, warp, reason) in [
            (vec![1], ShapeWarp::Bend(Warp::default()), "four-corner"),
            (vec![2], crossed, "keep their order"),
            (vec![2], far, "two box sizes"),
            (vec![], tapered(), "Select"),
        ] {
            let mut next = d.clone();
            let error = next.warp_shapes(&ids, warp, 1e6).unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
        }
        assert_eq!(d, before);
        d.warp_shapes(&[2], tapered(), 1e6).unwrap();
        let error = d.warp_shapes(&[1, 2], tapered(), 1e6).unwrap_err();
        assert!(error.to_string().contains("already warped"));
    }
}
