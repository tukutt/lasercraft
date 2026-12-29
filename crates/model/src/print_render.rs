//! The printed content of a layer as a colour bitmap, at the density of the
//! printer. The page is drawn in bands, so its size does not decide how much
//! memory it takes. See `docs/design/print-artwork.md`.
use crate::model::{Document, DocumentError, Shape};
use crate::output::OutputScope;
use crate::path_ops::{world_curves, world_path};
use crate::print_style::PrintColour;
use crate::raster::{self, MAX_PIXELS, RasterAsset, RasterError};
use crate::svg_picture::{self, Drawing};
use kurbo::{Affine, BezPath, Rect, Shape as _};
use std::collections::HashMap;
use std::sync::Arc;
use tiny_skia::{FillRule, FilterQuality, Mask, Paint, Pixmap, PixmapPaint, Stroke, Transform};

const MM_PER_INCH: f64 = 25.4;
pub const PRINT_DPI: std::ops::RangeInclusive<f64> = 10.0..=2400.0;
/// The pixels of one band take about this much, whatever the page's width.
const BAND_BYTES: usize = 64 * 1024 * 1024;
const MIN_ROWS: u32 = 256;

/// What some layers print and where. It keeps no borrow of the document.
pub struct PrintPage {
    /// The left edge of the first column on the bed.
    pub x_mm: f64,
    /// The top edge of the first row on the bed.
    pub y_mm: f64,
    /// Columns per inch.
    pub dpi_x: f64,
    /// Rows per inch.
    pub dpi_y: f64,
    /// Columns.
    pub width: u32,
    /// Rows.
    pub height: u32,
    items: Vec<Item>,
}

/// Some rows of a page: 8-bit sRGB with straight alpha, `width * rows * 4`
/// bytes from the top row. Alpha 0 is where nothing is printed.
pub struct PrintBand {
    pub top: u32,
    pub rows: u32,
    pub rgba: Vec<u8>,
}

struct Item {
    art: Art,
    /// The part of the bed it covers, in mm.
    bounds: Rect,
    clip: Option<Arc<Clip>>,
}
enum Art {
    /// Filled, in mm. An outline is stored as the shape its line covers.
    Path(tiny_skia::Path, FillRule, PrintColour),
    /// Pixels and their place in mm.
    Picture(Pixmap, Affine),
    /// An SVG's own drawing, and the place of its units in mm.
    Drawing(Box<Drawing>, Affine),
}
struct Clip {
    path: tiny_skia::Path,
    bounds: Rect,
    outside: bool,
}

/// A path for tiny-skia; `None` when it draws nothing.
pub(crate) fn skia_path(path: &BezPath) -> Option<tiny_skia::Path> {
    use kurbo::PathEl;
    let mut builder = tiny_skia::PathBuilder::new();
    let xy = |p: kurbo::Point| (p.x as f32, p.y as f32);
    for element in path {
        match element {
            PathEl::MoveTo(p) => builder.move_to(xy(p).0, xy(p).1),
            PathEl::LineTo(p) => builder.line_to(xy(p).0, xy(p).1),
            PathEl::QuadTo(q, p) => builder.quad_to(xy(q).0, xy(q).1, xy(p).0, xy(p).1),
            PathEl::CurveTo(a, b, p) => {
                builder.cubic_to(xy(a).0, xy(a).1, xy(b).0, xy(b).1, xy(p).0, xy(p).1);
            }
            PathEl::ClosePath => builder.close(),
        }
    }
    builder.finish()
}

pub(crate) fn skia_transform(affine: Affine) -> Transform {
    let [a, b, c, d, e, f] = affine.as_coeffs().map(|n| n as f32);
    Transform::from_row(a, b, c, d, e, f)
}

/// The picture ready to be drawn with `placed`, which maps its pixels to the
/// output's. One shrunk to half or less is averaged first, or fine detail
/// would be lost between the output's pixels.
pub(crate) fn picture(
    asset: &RasterAsset,
    placed: Affine,
) -> Result<(Pixmap, Affine), RasterError> {
    let (w, h) = (
        asset.info().pixel_width as usize,
        asset.info().pixel_height as usize,
    );
    let [a, b, c, d, ..] = placed.as_coeffs();
    let step = |scale: f64, size: usize| ((1. / scale) as usize).clamp(1, size);
    let (step_x, step_y) = (step(a.hypot(b), w), step(c.hypot(d), h));
    let (small_w, small_h) = (w.div_ceil(step_x), h.div_ceil(step_y));
    let mut pixmap =
        Pixmap::new(small_w as u32, small_h as u32).ok_or(RasterError::ResourceLimit)?;
    let source = asset.rgba_bytes().as_chunks::<4>().0;
    let rows = pixmap.data_mut().chunks_exact_mut(small_w * 4);
    for (y, row) in rows.enumerate() {
        for (x, out) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            // Weighted by alpha, which also gives the premultiplied pixel.
            let (mut sum, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
            for from in (y * step_y..((y + 1) * step_y).min(h)).map(|row| row * w) {
                let (start, end) = (x * step_x, ((x + 1) * step_x).min(w));
                for pixel in &source[from + start..from + end] {
                    let a = u64::from(pixel[3]);
                    alpha += a;
                    count += 1;
                    for (sum, channel) in sum.iter_mut().zip(pixel) {
                        *sum += u64::from(*channel) * a;
                    }
                }
            }
            let whole = 255 * count;
            for (out, sum) in out.iter_mut().zip(sum) {
                *out = ((sum + whole / 2) / whole) as u8;
            }
            out[3] = ((alpha + count / 2) / count) as u8;
        }
    }
    // The last column and row may average fewer pixels than the others; the
    // picture still covers the same place.
    let placed =
        placed * Affine::scale_non_uniform(w as f64 / small_w as f64, h as f64 / small_h as f64);
    Ok((pixmap, placed))
}

impl Document {
    /// What `layers` print, drawn in that order and each in the order of the
    /// document. `None` when they print nothing on the bed.
    ///
    /// Clipping masks are applied here, at the density of the print, so this
    /// takes the document itself and not [`Document::masked`].
    pub fn print_page(
        &self,
        layers: &[u8],
        dpi_x: f64,
        dpi_y: f64,
    ) -> Result<Option<PrintPage>, DocumentError> {
        if ![dpi_x, dpi_y].iter().all(|dpi| PRINT_DPI.contains(dpi)) {
            return Err(format!(
                "The print density must be {} to {} dpi",
                PRINT_DPI.start(),
                PRINT_DPI.end()
            )
            .into());
        }
        self.validate()?;
        let scale = [dpi_x, dpi_y].map(|dpi| dpi / MM_PER_INCH);
        let clips = self.print_clips()?;
        let vectors: HashMap<u64, u8> = (self.processing_settings.iter())
            .map(|binding| (binding.shape_id, binding.layer))
            .collect();
        // In document order: the job's own order would put layers first.
        let output: std::collections::HashSet<u64> = (self.output_shapes(OutputScope::PRIMARY))
            .map(Shape::id)
            .filter(|id| !self.clip_masks.iter().any(|clip| clip.mask == *id))
            .collect();
        let mut items = Vec::new();
        for (at, layer) in layers.iter().enumerate() {
            if layers[..at].contains(layer) {
                continue;
            }
            for shape in &self.shapes {
                let id = shape.id();
                let on = vectors.get(&id).copied().or_else(|| self.image_layer(id));
                if on == Some(*layer) && output.contains(&id) {
                    let clip = clips.get(&id);
                    self.print_items(shape, scale, clip, &mut items)?;
                }
            }
        }
        let bed = Rect::new(0., 0., self.width_mm, self.height_mm);
        items.retain(|item| overlaps(item.bounds, bed));
        let Some(all) = (items.iter()).map(|i| i.bounds).reduce(|a, b| a.union(b)) else {
            return Ok(None);
        };
        let all = all.intersect(bed);
        // Whole columns and rows counted from the bed's corner; a hair of
        // rounding does not add one.
        let first = |mm: f64, scale: f64| (mm * scale + 1e-6).floor();
        let last = |mm: f64, scale: f64| (mm * scale - 1e-6).ceil();
        let (left, top) = (first(all.x0, scale[0]), first(all.y0, scale[1]));
        let (right, bottom) = (last(all.x1, scale[0]), last(all.y1, scale[1]));
        Ok(Some(PrintPage {
            x_mm: left / scale[0],
            y_mm: top / scale[1],
            dpi_x,
            dpi_y,
            width: (right - left).max(1.) as u32,
            height: (bottom - top).max(1.) as u32,
            items,
        }))
    }

    fn print_clips(&self) -> Result<HashMap<u64, Arc<Clip>>, DocumentError> {
        let mut clips = HashMap::new();
        for clip in &self.clip_masks {
            let shape = (self.shapes.iter())
                .find(|shape| shape.id() == clip.mask)
                .ok_or("A clipping mask references a missing shape")?;
            let path = world_path(shape)
                .map_err(|_| format!("Clipping mask #{} must be a closed shape", clip.mask))?;
            let Some(skia) = skia_path(&path) else {
                continue;
            };
            let shared = Arc::new(Clip {
                path: skia,
                bounds: path.bounding_box(),
                outside: clip.outside,
            });
            clips.extend(clip.members.iter().map(|id| (*id, shared.clone())));
        }
        Ok(clips)
    }

    /// An SVG's drawing in place of the `pixels` it is shown with, which
    /// `placed` puts on the bed.
    fn print_drawing(
        &self,
        drawing: Drawing,
        placed: Affine,
        pixels: (f64, f64),
        scale: [f64; 2],
    ) -> Result<Art, DocumentError> {
        let size = drawing.tree.size();
        let units = |w: f64, h: f64| placed * Affine::scale_non_uniform(pixels.0 / w, pixels.1 / h);
        let place = units(size.width().into(), size.height().into());
        let output = Affine::scale_non_uniform(scale[0], scale[1]) * place;
        let columns = (self.width_mm * scale[0]).ceil() as u32;
        if drawing.in_bands(skia_transform(output), columns, MIN_ROWS) {
            return Ok(Art::Drawing(Box::new(drawing), place));
        }
        // Drawn once, as finely as the memory allows.
        let [a, b, c, d, ..] = output.as_coeffs();
        let whole = drawing.whole(
            f64::from(size.width()) * a.hypot(b),
            f64::from(size.height()) * c.hypot(d),
        )?;
        let place = units(whole.width().into(), whole.height().into());
        Ok(Art::Picture(whole, place))
    }

    fn print_items(
        &self,
        shape: &Shape,
        scale: [f64; 2],
        clip: Option<&Arc<Clip>>,
        items: &mut Vec<Item>,
    ) -> Result<(), DocumentError> {
        let mut add = |art: Art, mut bounds: Rect| {
            if let Some(clip) = clip.filter(|clip| !clip.outside) {
                if !overlaps(bounds, clip.bounds) {
                    return;
                }
                bounds = bounds.intersect(clip.bounds);
            }
            items.push(Item {
                art,
                bounds,
                clip: clip.cloned(),
            });
        };
        if let Shape::Bitmap {
            asset, transform, ..
        } = shape
        {
            let (x, y, w, h) = asset.bounds(*transform)?;
            let output = Affine::scale_non_uniform(scale[0], scale[1]);
            let art = match svg_picture::drawing(asset.asset()?)? {
                Some(drawing) => {
                    let info = &asset.info;
                    let pixels = (f64::from(info.pixel_width), f64::from(info.pixel_height));
                    self.print_drawing(drawing, transform.affine(), pixels, scale)?
                }
                None => {
                    let (pixels, placed) = picture(asset.asset()?, output * transform.affine())?;
                    Art::Picture(pixels, output.inverse() * placed)
                }
            };
            add(art, Rect::new(x, y, x + w, y + h));
            return Ok(());
        }
        let curves = world_curves(shape)
            .map_err(|error| format!("Object #{} can't be printed: {error}", shape.id()))?;
        let Some(path) = skia_path(&curves) else {
            return Ok(());
        };
        let paint = self.print_paint(shape);
        let line = paint.line.and_then(|colour| {
            let stroke = Stroke {
                width: paint.line_width_mm as f32,
                ..Default::default()
            };
            let covered = path.stroke(&stroke, scale[0].max(scale[1]) as f32)?;
            Some((covered, colour))
        });
        if let Some(colour) = paint.fill {
            add(
                Art::Path(path, FillRule::Winding, colour),
                curves.bounding_box(),
            );
        }
        if let Some((covered, colour)) = line {
            let b = covered.bounds();
            let bounds = Rect::new(
                b.left().into(),
                b.top().into(),
                b.right().into(),
                b.bottom().into(),
            );
            add(Art::Path(covered, FillRule::Winding, colour), bounds);
        }
        Ok(())
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

impl PrintPage {
    pub fn width_mm(&self) -> f64 {
        f64::from(self.width) * MM_PER_INCH / self.dpi_x
    }
    pub fn height_mm(&self) -> f64 {
        f64::from(self.height) * MM_PER_INCH / self.dpi_y
    }

    /// The page from its top row down, a band at a time.
    pub fn bands(&self) -> impl Iterator<Item = Result<PrintBand, DocumentError>> + '_ {
        let mut rows =
            (BAND_BYTES / (self.width as usize * 4)).clamp(MIN_ROWS as usize, 4096) as u32;
        // The layers of a drawing grow with the band; they fit at the least rows.
        for item in &self.items {
            if let Art::Drawing(drawing, placed) = &item.art {
                let at = skia_transform(self.to_pixels(0) * *placed);
                while rows > MIN_ROWS && !drawing.fits(at, self.width, rows) {
                    rows = (rows / 2).max(MIN_ROWS);
                }
            }
        }
        self.bands_of(rows)
    }
    fn bands_of(&self, rows: u32) -> impl Iterator<Item = Result<PrintBand, DocumentError>> + '_ {
        (0..self.height)
            .step_by(rows as usize)
            .map(move |top| self.band(top, rows.min(self.height - top)))
    }
    /// The whole page at once, for a preview: at most [`MAX_PIXELS`].
    pub fn rgba(&self) -> Result<Vec<u8>, DocumentError> {
        if self.width as usize * self.height as usize > MAX_PIXELS {
            return Err(RasterError::ResourceLimit.into());
        }
        let mut rgba = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for band in self.bands() {
            rgba.append(&mut band?.rgba);
        }
        Ok(rgba)
    }

    /// From mm on the bed to the pixels of the band that starts at `top`.
    fn to_pixels(&self, top: u32) -> Affine {
        let (scale_x, scale_y) = (self.dpi_x / MM_PER_INCH, self.dpi_y / MM_PER_INCH);
        Affine::translate((-self.x_mm * scale_x, -self.y_mm * scale_y - f64::from(top)))
            * Affine::scale_non_uniform(scale_x, scale_y)
    }

    fn band(&self, top: u32, rows: u32) -> Result<PrintBand, DocumentError> {
        let limit = || DocumentError::from(RasterError::ResourceLimit);
        let mut pixmap = Pixmap::new(self.width, rows).ok_or_else(limit)?;
        let to_pixels = self.to_pixels(top);
        let place = skia_transform(to_pixels);
        // A pixel around the band, for the soft edge of what ends beside it.
        let shown = (to_pixels.inverse()).transform_rect_bbox(Rect::new(
            -1.,
            -1.,
            f64::from(self.width) + 1.,
            f64::from(rows) + 1.,
        ));
        // Objects of one mask are usually next to each other.
        let mut mask: Option<(&Arc<Clip>, Mask)> = None;
        for item in self
            .items
            .iter()
            .filter(|item| overlaps(item.bounds, shown))
        {
            if let Some(clip) = &item.clip
                && !mask.as_ref().is_some_and(|(of, _)| Arc::ptr_eq(of, clip))
            {
                let mut drawn = Mask::new(self.width, rows).ok_or_else(limit)?;
                drawn.fill_path(&clip.path, FillRule::Winding, true, place);
                if clip.outside {
                    drawn.invert();
                }
                mask = Some((clip, drawn));
            }
            let mask = (item.clip.as_ref()).and(mask.as_ref().map(|(_, mask)| mask));
            match &item.art {
                Art::Path(path, rule, colour) => {
                    let [_, r, g, b] = colour.rgb().to_be_bytes();
                    let mut ink = Paint::default();
                    ink.set_color_rgba8(r, g, b, 255);
                    pixmap.fill_path(path, &ink, *rule, place, mask);
                }
                Art::Drawing(drawing, placed) => {
                    let place = to_pixels * *placed;
                    // On its own, so its blend modes stay within it, then
                    // through its page: what lies outside isn't shown.
                    let mut own = Pixmap::new(self.width, rows).ok_or_else(limit)?;
                    resvg::render(&drawing.tree, skia_transform(place), &mut own.as_mut());
                    let size = drawing.tree.size();
                    let page = Rect::new(0., 0., size.width().into(), size.height().into());
                    if let Some(page) = skia_path(&(place * page.to_path(0.1))) {
                        let ink = Paint {
                            shader: tiny_skia::Pattern::new(
                                own.as_ref(),
                                tiny_skia::SpreadMode::Pad,
                                FilterQuality::Nearest,
                                1.,
                                Transform::identity(),
                            ),
                            ..Default::default()
                        };
                        let whole = Transform::identity();
                        pixmap.fill_path(&page, &ink, FillRule::Winding, whole, mask);
                    }
                }
                Art::Picture(pixels, placed) => pixmap.draw_pixmap(
                    0,
                    0,
                    pixels.as_ref(),
                    &PixmapPaint {
                        quality: FilterQuality::Bilinear,
                        ..Default::default()
                    },
                    skia_transform(to_pixels * *placed),
                    mask,
                ),
            }
        }
        let mut rgba = pixmap.take();
        raster::straighten_alpha(&mut rgba);
        Ok(PrintBand { top, rows, rgba })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::CurveTransform;
    use crate::material_context::VectorAssignment;
    use crate::print_style::{PrintPaint, PrintStyle};
    use crate::raster::{EngraveSettings, RasterAssetRef, decode_png, encode_png};

    /// 10 pixels per mm.
    const DPI: f64 = 254.;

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
    fn image(id: u64, w: u32, h: u32, rgba: &[u8], transform: CurveTransform) -> Shape {
        Shape::Bitmap {
            id,
            asset: RasterAssetRef::new(decode_png(&encode_png(w, h, rgba).unwrap()).unwrap()),
            transform,
            engrave: EngraveSettings::default(),
        }
    }
    fn document(shapes: Vec<Shape>) -> Document {
        let bound = shapes
            .iter()
            .filter(|s| !matches!(s, Shape::Bitmap { .. }))
            .map(|s| VectorAssignment::defaults(s.id()))
            .collect();
        Document {
            shapes,
            processing_settings: bound,
            ..Default::default()
        }
    }
    fn paint(fill: Option<u32>, line: Option<u32>, line_width_mm: f64) -> Option<PrintStyle> {
        Some(PrintStyle {
            shape_id: 0,
            layer: None,
            paint: Some(PrintPaint {
                fill: fill.map(PrintColour::new),
                line: line.map(PrintColour::new),
                line_width_mm,
            }),
        })
    }
    fn on_layer(layer: u8) -> Option<PrintStyle> {
        Some(PrintStyle {
            shape_id: 0,
            layer: Some(layer),
            paint: None,
        })
    }
    fn page(d: &Document, layers: &[u8]) -> PrintPage {
        d.validate().unwrap();
        d.print_page(layers, DPI, DPI).unwrap().unwrap()
    }
    /// The pixel over a place on the bed.
    fn at(page: &PrintPage, x: f64, y: f64) -> [u8; 4] {
        let column = ((x - page.x_mm) * page.dpi_x / 25.4) as usize;
        let row = ((y - page.y_mm) * page.dpi_y / 25.4) as usize;
        let rgba = page.rgba().unwrap();
        rgba.as_chunks::<4>().0[row * page.width as usize + column]
    }

    #[test]
    fn the_page_is_the_artwork_on_a_grid_from_the_beds_corner() {
        let d = document(vec![square(1, 10., 20., 5.)]);
        let p = page(&d, &[1]);
        assert_eq!((p.width, p.height), (50, 50));
        assert!((p.x_mm - 10.).abs() < 1e-9 && (p.y_mm - 20.).abs() < 1e-9);
        assert!((p.width_mm() - 5.).abs() < 1e-9 && (p.height_mm() - 5.).abs() < 1e-9);
        let rgba = p.rgba().unwrap();
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
        // The densities are independent, and a part of a pixel takes a whole one.
        let d = document(vec![square(1, 10.05, 20., 5.)]);
        let p = d.print_page(&[1], DPI, 2. * DPI).unwrap().unwrap();
        assert_eq!((p.width, p.height), (51, 100));
        assert!((p.x_mm - 10.).abs() < 1e-9 && (p.height_mm() - 5.).abs() < 1e-9);
        assert_eq!(p.rgba().unwrap()[3], 128, "half a pixel is half opaque");
        // Nothing there, or a density no printer has.
        assert!(d.print_page(&[2], DPI, DPI).unwrap().is_none());
        for dpi in [0., f64::NAN, 1e9] {
            assert!(d.print_page(&[1], DPI, dpi).is_err());
        }
    }

    #[test]
    fn objects_print_in_their_colours_and_order_and_only_when_they_go_out() {
        let mut d = document(vec![
            square(1, 10., 10., 20.),
            square(2, 20., 10., 20.),
            square(3, 60., 10., 20.),
            square(4, 10., 60., 20.),
        ]);
        d.set_print_style(&[1], paint(Some(0xff0000), None, 0.3));
        d.set_print_style(&[2], paint(Some(0x00ff00), Some(0x0000ff), 2.));
        d.processing_settings[2].layer = 2;
        d.set_object_state(&[4], Some(true), None);
        let p = page(&d, &[1]);
        assert_eq!(at(&p, 15., 15.), [255, 0, 0, 255]);
        assert_eq!(
            at(&p, 25., 20.),
            [0, 255, 0, 255],
            "the later one is on top"
        );
        assert_eq!(at(&p, 20.5, 20.), [0, 0, 255, 255], "its line lies over it");
        assert_eq!(at(&p, 15., 9.5), [0, 0, 0, 0], "nothing is printed there");
        // The line reaches 1 mm past the square; the hidden one is not counted.
        assert!((p.y_mm - 9.).abs() < 1e-6 && (p.height_mm() - 22.).abs() < 1e-6);
        assert!((p.x_mm + p.width_mm() - 41.).abs() < 1e-6);
        // Layers are drawn in the order given, each once.
        d.processing_settings[1].layer = 2;
        assert_eq!(at(&page(&d, &[2, 1, 2]), 25., 20.), [255, 0, 0, 255]);
        assert_eq!(at(&page(&d, &[1, 2]), 25., 20.), [0, 255, 0, 255]);
        d.set_output_ids(OutputScope::PRIMARY, &[2, 3], false);
        assert!(d.print_page(&[2], DPI, DPI).unwrap().is_none());
    }

    #[test]
    fn an_open_line_prints_as_a_line() {
        let d = document(vec![Shape::Line {
            id: 1,
            start: crate::model::Point { x: 10., y: 10. },
            end_point: crate::model::Point { x: 20., y: 0. },
            transform: Default::default(),
        }]);
        let p = page(&d, &[1]);
        assert_eq!((p.width, p.height), (200, 4), "0.3 mm around y = 10");
        assert_eq!(at(&p, 20., 10.), [0, 0, 0, 255]);
    }

    #[test]
    fn images_keep_their_colours_and_transparency_turned_and_masked() {
        // Red, then half-clear blue; the second row is clear.
        let rgba = [255, 0, 0, 255, 0, 0, 255, 128, 9, 9, 9, 0, 9, 9, 9, 0];
        let upright = CurveTransform {
            scale_x: 10.,
            scale_y: 10.,
            translate_x: 100.,
            translate_y: 50.,
            ..Default::default()
        };
        let mut d = document(vec![
            image(1, 2, 2, &rgba, upright),
            square(2, 100., 50., 5.),
        ]);
        d.processing_settings[0].layer = 5;
        assert!(d.print_page(&[3], DPI, DPI).unwrap().is_none(), "no layer");
        d.set_print_style(&[1], on_layer(3));
        let p = page(&d, &[3]);
        assert_eq!((p.width, p.height), (200, 200));
        assert_eq!(at(&p, 102., 52.), [255, 0, 0, 255]);
        assert_eq!(at(&p, 118., 52.), [0, 0, 255, 128], "straight alpha");
        assert_eq!(at(&p, 102., 68.)[3], 0);
        // A quarter turn clockwise: the first row becomes the last column.
        let turned = CurveTransform {
            scale_x: 0.,
            scale_y: 0.,
            skew_x: -10.,
            skew_y: 10.,
            translate_x: 120.,
            translate_y: 50.,
        };
        let Shape::Bitmap { transform, .. } = &mut d.shapes[0] else {
            unreachable!()
        };
        *transform = turned;
        let p = page(&d, &[3]);
        assert_eq!(at(&p, 118., 52.), [255, 0, 0, 255]);
        assert_eq!(at(&p, 118., 68.), [0, 0, 255, 128]);
        assert_eq!(at(&p, 102., 52.)[3], 0);
        // Masks cut at the density of the print, not of the picture.
        d.shapes[1] = square(2, 116., 50., 5.);
        d.make_clip_mask(2, vec![1], false).unwrap();
        let p = page(&d, &[3]);
        assert!((p.x_mm - 116.).abs() < 1e-6 && (p.height_mm() - 5.).abs() < 1e-6);
        assert_eq!((p.width, at(&p, 116.05, 51.)), (40, [255, 0, 0, 255]));
        assert!(d.print_page(&[5], DPI, DPI).unwrap().is_none(), "the mask");
        d.make_clip_mask(2, vec![1], true).unwrap();
        let p = page(&d, &[3]);
        assert_eq!(at(&p, 118., 52.)[3], 0);
        // Enlarged pixels run into each other, so near its centre, not at it.
        let [red, _, _, alpha] = at(&p, 118., 55.05);
        assert!(red > 250 && alpha > 250);
    }

    #[test]
    fn a_shrunk_picture_is_averaged_and_a_clear_pixel_adds_no_colour() {
        // Columns of opaque red and clear green, 100 of them in a mm.
        let rgba: Vec<u8> = (0..400 * 400)
            .flat_map(|i| [[255, 0, 0, 255], [0, 255, 0, 0]][i % 2])
            .collect();
        let small = CurveTransform {
            scale_x: 0.01,
            scale_y: 0.01,
            translate_x: 10.,
            translate_y: 10.,
            ..Default::default()
        };
        let mut d = document(vec![image(1, 400, 400, &rgba, small)]);
        d.set_print_style(&[1], on_layer(1));
        let p = page(&d, &[1]);
        assert_eq!((p.width, p.height), (40, 40));
        assert_eq!(at(&p, 12., 12.), [255, 0, 0, 128]);
    }

    #[test]
    fn bands_make_the_same_picture_as_the_whole() {
        let mut d = document(vec![square(1, 10., 10., 30.), square(2, 25., 25., 30.)]);
        for (shape, turn) in d.shapes.iter_mut().zip([20., 50.]) {
            shape
                .retransform(Affine::rotate_about(f64::to_radians(turn), (30., 30.)))
                .unwrap();
        }
        d.set_print_style(&[1], paint(Some(0x00ffff), Some(0xff00ff), 1.));
        d.make_clip_mask(2, vec![1], true).unwrap();
        let p = page(&d, &[1]);
        let bands: Vec<_> = p.bands_of(37).map(Result::unwrap).collect();
        assert_eq!(bands[1].top, 37);
        assert_eq!(bands.iter().map(|b| b.rows).sum::<u32>(), p.height);
        let joined: Vec<u8> = bands.into_iter().flat_map(|b| b.rgba).collect();
        let whole = p.rgba().unwrap();
        // Laid on white, since the colour of a nearly clear pixel is rounded.
        let on_white = |rgba: &[u8]| -> Vec<u8> {
            (rgba.as_chunks::<4>().0.iter())
                .flat_map(|p| [p[0], p[1], p[2]].map(|c| (c, p[3])))
                .map(|(c, a)| {
                    ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8
                })
                .collect()
        };
        let (joined, whole) = (on_white(&joined), on_white(&whole));
        // An edge pixel is 16 samples, and rounding may move one of them.
        let off = joined.iter().zip(&whole).map(|(a, b)| a.abs_diff(*b));
        let (worst, moved) = (off.clone().max(), off.filter(|d| *d > 2).count());
        assert!(
            joined.len() == whole.len() && worst <= Some(16),
            "{worst:?}"
        );
        assert!(moved * 1000 < whole.len(), "{moved} of {}", whole.len());
    }

    /// An SVG of 100 x 100 units as an image of `side` mm at 10, 10.
    fn svg(body: &str, side: f64) -> Document {
        use crate::svg_import::SvgUnitProfile;
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}mm" height="{side}mm" viewBox="0 0 100 100">{body}</svg>"#
        );
        let fonts = crate::text::FontRegistry::bundled();
        let opened = svg_picture::open(text.as_bytes(), SvgUnitProfile::Studio72, &fonts).unwrap();
        let asset = decode_png(&raster::canonical_import_png(&opened.png).unwrap()).unwrap();
        let scale = opened.width_mm / f64::from(asset.info().pixel_width);
        let mut d = document(vec![Shape::Bitmap {
            id: 1,
            asset: RasterAssetRef::new(asset),
            transform: CurveTransform {
                scale_x: scale,
                scale_y: scale,
                translate_x: 10.,
                translate_y: 10.,
                ..Default::default()
            },
            engrave: EngraveSettings::default(),
        }]);
        d.set_print_style(&[1], on_layer(1));
        d
    }

    #[test]
    fn an_svg_is_drawn_again_at_the_density_of_the_print() {
        fn shared<T: Send + Sync>(_: &T) {}
        // A line 0.02 mm wide on a page of 200 mm, shown at 20 pixels per mm.
        let d = svg(
            r##"<path d="M50 -50v200" stroke="#0000ff" stroke-width="0.01"/>"##,
            200.,
        );
        let p = d.print_page(&[1], 1270., 1270.).unwrap().unwrap();
        shared(&p);
        assert_eq!((p.width, p.height), (10000, 10000), "cut to its page");
        assert!(matches!(p.items[0].art, Art::Drawing(..)));
        let band = p.bands().next().unwrap().unwrap();
        let row = &band.rgba.as_chunks::<4>().0[..10000];
        let inked: Vec<_> = row.iter().filter(|p| p[3] != 0).collect();
        assert!(inked.len() <= 2, "{inked:?}");
        assert!(inked.iter().map(|p| u32::from(p[3])).sum::<u32>() > 240);
        assert!(inked.iter().all(|p| p[..3] == [0, 0, 255]));
    }

    #[test]
    fn an_svg_keeps_its_layers_and_shadows_across_bands_and_under_a_mask() {
        let layers = r##"<g opacity="0.5"><circle cx="50" cy="50" r="45" fill="red"/>
            <g style="mix-blend-mode:multiply"><rect x="20" y="20" width="60" height="60" fill="lime"/></g></g>"##;
        let shadow = r##"<filter id="f"><feGaussianBlur stdDeviation="8"/></filter>
            <rect x="30" y="30" width="40" height="40" fill="blue" filter="url(#f)"/>"##;
        for (body, flat) in [(layers, false), (shadow, true)] {
            let d = svg(body, 30.);
            let p = page(&d, &[1]);
            assert_eq!(matches!(p.items[0].art, Art::Picture(..)), flat);
            let whole = p.rgba().unwrap();
            let bands = p.bands_of(41).flat_map(|b| b.unwrap().rgba);
            let off = bands.zip(&whole).filter(|(a, b)| a.abs_diff(**b) > 24);
            assert!(off.count() * 200 < whole.len(), "no seams");
        }
        let mut d = svg(layers, 30.);
        assert_eq!(at(&page(&d, &[1]), 25., 25.), [0, 0, 0, 128]);
        d.shapes.push(square(2, 25., 25., 5.));
        d.processing_settings.push(VectorAssignment::defaults(2));
        d.make_clip_mask(2, vec![1], true).unwrap();
        let p = page(&d, &[1]);
        assert_eq!(at(&p, 27., 27.)[3], 0);
        assert_eq!(at(&p, 23., 23.), [0, 0, 0, 128]);
    }

    #[test]
    fn a_full_bed_at_full_density_comes_in_bounded_bands() {
        let mut d = document(vec![square(1, -10., -10., 320.)]);
        d.set_print_style(&[1], paint(Some(0x123456), None, 0.3));
        let p = d.print_page(&[1], 1270., 1212.).unwrap().unwrap();
        // Cut to the bed: 300 mm both ways.
        assert_eq!((p.x_mm, p.y_mm, p.width, p.height), (0., 0., 15000, 14315));
        assert!(p.rgba().is_err(), "too large at once");
        let mut rows = 0;
        for band in p.bands() {
            let band = band.unwrap();
            assert_eq!(band.top, rows);
            assert!(band.rgba.len() <= BAND_BYTES);
            assert_eq!(band.rgba.len(), 15000 * 4 * band.rows as usize);
            assert_eq!(&band.rgba[band.rgba.len() - 4..], [0x12, 0x34, 0x56, 255]);
            rows += band.rows;
        }
        assert_eq!(rows, p.height);
    }
}
