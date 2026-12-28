//! The artwork as a drawing file for other programs: SVG, PDF, DXF or PNG, at
//! real size. All four draw the same objects: what the canvas shows, so
//! without hidden objects and cut to their clipping masks. Letters, codes and
//! closed shapes set to Engrave are filled; everything else is a thin line.
use crate::{
    composition::TargetBounds,
    curves::CurveTransform,
    material_context::VectorOperation,
    model::{Document, DocumentError, Point, Shape},
    path_ops::{world_curves, world_path},
    raster::{MAX_PIXELS, RasterAssetRef},
};
use kurbo::{BezPath, PathEl, Shape as _};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// The width of every drawn line, in mm.
pub(crate) const LINE_MM: f64 = 0.2;
const MM_PER_INCH: f64 = 25.4;
const POINTS_PER_MM: f64 = 72.0 / MM_PER_INCH;
/// How far the straight pieces of a DXF curve may stray from it, in mm.
const DXF_TOLERANCE_MM: f64 = 0.01;
/// A registration mark: a cross this long from centre to tip, ringed at half
/// that, centred this far outside the corners of the artwork.
const MARK_RADIUS_MM: f64 = 4.0;
const MARK_OFFSET_MM: f64 = 8.0;
pub const DEFAULT_DPI: u32 = 300;
pub const DPI_RANGE: std::ops::RangeInclusive<u32> = 10..=2400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Svg,
    Pdf,
    Dxf,
    Png,
}
impl ExportFormat {
    pub const ALL: [Self; 4] = [Self::Svg, Self::Pdf, Self::Dxf, Self::Png];
    pub fn extension(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Pdf => "pdf",
            Self::Dxf => "dxf",
            Self::Png => "png",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Svg => "SVG",
            Self::Pdf => "PDF",
            Self::Dxf => "DXF",
            Self::Png => "PNG",
        }
    }
    /// The format a file name asks for by its extension.
    pub fn of_path(path: &str) -> Option<Self> {
        let extension = Path::new(path).extension()?;
        Self::ALL
            .into_iter()
            .find(|format| extension.eq_ignore_ascii_case(format.extension()))
    }
}

pub struct ExportOptions<'a> {
    pub format: ExportFormat,
    /// Export these shapes on a page cropped to them, instead of the sheet.
    pub only: Option<&'a [u64]>,
    /// Pixels per inch of a PNG.
    pub dpi: u32,
    pub registration_marks: bool,
}

pub struct Exported {
    pub bytes: Vec<u8>,
    /// The part of the sheet the page shows, in mm.
    pub page: TargetBounds,
    /// The centres of the registration marks on the sheet, clockwise from the
    /// top left.
    pub marks: Vec<Point>,
    pub warnings: Vec<String>,
}

enum Art<'a> {
    Vector { path: BezPath, filled: bool },
    Image(&'a RasterAssetRef, CurveTransform),
}

impl Document {
    /// The sheet as a page.
    pub(crate) fn sheet_page(&self) -> TargetBounds {
        TargetBounds {
            x: 0.,
            y: 0.,
            width: self.width_mm,
            height: self.height_mm,
        }
    }

    /// The vector shapes an export fills: closed outlines such as letters, and
    /// closed shapes set to Engrave.
    pub(crate) fn filled_shapes(&self) -> HashSet<u64> {
        let engraved: HashSet<u64> = self
            .processing_settings
            .iter()
            .filter(|binding| binding.active_operation == VectorOperation::Fill)
            .map(|binding| binding.shape_id)
            .collect();
        self.shapes
            .iter()
            .filter(|shape| match shape.compound() {
                Some((outline, _)) => outline.is_closed(),
                None => engraved.contains(&shape.id()) && world_path(shape).is_ok(),
            })
            .map(Shape::id)
            .collect()
    }

    /// The centres of the registration marks an export of the whole sheet adds,
    /// clockwise from the top left; none when nothing is visible.
    pub fn registration_marks(&self) -> Result<Vec<Point>, DocumentError> {
        let mut whole = self.clone();
        whole.output_scopes.clear();
        let document = whole.masked()?;
        let art = art_of(&document, |id| {
            !document.is_hidden(id)
                && document.output_enabled(crate::output::OutputScope::PRIMARY, id)
        })?;
        Ok(painted_bounds(&art)?.map_or_else(Vec::new, mark_centres))
    }

    /// The artwork as a file of `options.format`.
    pub fn export(&self, options: &ExportOptions) -> Result<Exported, DocumentError> {
        if options.format == ExportFormat::Png && !DPI_RANGE.contains(&options.dpi) {
            return Err(format!(
                "The resolution must be {} to {} DPI",
                DPI_RANGE.start(),
                DPI_RANGE.end()
            )
            .into());
        }
        self.validate()?;
        // Every object in Output, so one left out is one its mask hides.
        let mut whole = self.clone();
        whole.output_scopes.clear();
        let document = whole.masked()?;
        let only: Option<HashSet<u64>> = options.only.map(|ids| ids.iter().copied().collect());
        let keep = |id: u64| {
            only.as_ref().is_none_or(|ids| ids.contains(&id))
                && !document.is_hidden(id)
                && document.output_enabled(crate::output::OutputScope::PRIMARY, id)
        };
        let art = art_of(&document, keep)?;
        let artwork = painted_bounds(&art)?;
        if artwork.is_none() && (options.only.is_some() || options.registration_marks) {
            return Err("There is nothing visible to export".into());
        }
        let mut page = document.sheet_page();
        if options.only.is_some() {
            page = artwork.unwrap_or(page);
        }
        let mut warnings = Vec::new();
        let marks = match artwork {
            Some(artwork) if options.registration_marks => mark_centres(artwork),
            _ => Vec::new(),
        };
        if let [first, _, last, _] = marks[..] {
            let reach = MARK_RADIUS_MM + LINE_MM / 2.;
            page = union(
                page,
                TargetBounds {
                    x: first.x - reach,
                    y: first.y - reach,
                    width: last.x - first.x + 2. * reach,
                    height: last.y - first.y + 2. * reach,
                },
            );
            if first.x < 0. || first.y < 0. || last.x > self.width_mm || last.y > self.height_mm {
                warnings.push(
                    "Some registration marks are off the sheet; move the artwork inwards to reach them all"
                        .into(),
                );
            }
        }
        let mark_path = mark_path(&marks);
        let bytes = match options.format {
            ExportFormat::Svg => document.svg_page(page, keep, &mark_path)?.into_bytes(),
            ExportFormat::Pdf => pdf(page, &art, mark_path)?,
            ExportFormat::Dxf => {
                let images = art.iter().filter(|a| matches!(a, Art::Image(..))).count();
                if images == art.len() && images > 0 && !options.registration_marks {
                    return Err("A DXF file can't hold images; choose PDF, PNG or SVG".into());
                }
                if images > 0 {
                    warnings.push(format!("A DXF file can't hold images; left out: {images}"));
                }
                dxf(page, &art, &mark_path)?
            }
            ExportFormat::Png => png(page, &art, mark_path, options.dpi)?,
        };
        Ok(Exported {
            bytes,
            page,
            marks,
            warnings,
        })
    }
}

/// The objects `keep` accepts, as they are drawn.
fn art_of(document: &Document, keep: impl Fn(u64) -> bool) -> Result<Vec<Art<'_>>, DocumentError> {
    let filled = document.filled_shapes();
    let mut art = Vec::new();
    for shape in document.shapes.iter().filter(|shape| keep(shape.id())) {
        art.push(match shape {
            Shape::Bitmap {
                asset, transform, ..
            } => Art::Image(asset, *transform),
            shape => Art::Vector {
                path: world_curves(shape).map_err(|error| {
                    format!("Object #{} can't be exported: {error}", shape.id())
                })?,
                filled: filled.contains(&shape.id()),
            },
        });
    }
    Ok(art)
}

fn union(a: TargetBounds, b: TargetBounds) -> TargetBounds {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    TargetBounds {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// The box of everything drawn, line widths included.
fn painted_bounds(art: &[Art]) -> Result<Option<TargetBounds>, DocumentError> {
    let mut all: Option<TargetBounds> = None;
    for item in art {
        let (x, y, width, height) = match item {
            Art::Image(asset, transform) => asset.bounds(*transform)?,
            Art::Vector { path, filled } => {
                let edge = if *filled { 0. } else { LINE_MM / 2. };
                let bounds = path.bounding_box().inflate(edge, edge);
                (bounds.x0, bounds.y0, bounds.width(), bounds.height())
            }
        };
        let bounds = TargetBounds {
            x,
            y,
            width,
            height,
        };
        all = Some(all.map_or(bounds, |all| union(all, bounds)));
    }
    Ok(all)
}

fn mark_centres(artwork: TargetBounds) -> Vec<Point> {
    let (left, top) = (artwork.x - MARK_OFFSET_MM, artwork.y - MARK_OFFSET_MM);
    let (right, bottom) = (
        artwork.x + artwork.width + MARK_OFFSET_MM,
        artwork.y + artwork.height + MARK_OFFSET_MM,
    );
    [(left, top), (right, top), (right, bottom), (left, bottom)]
        .map(|(x, y)| Point { x, y })
        .to_vec()
}

fn mark_path(centres: &[Point]) -> BezPath {
    let mut path = BezPath::new();
    for c in centres {
        path.move_to((c.x - MARK_RADIUS_MM, c.y));
        path.line_to((c.x + MARK_RADIUS_MM, c.y));
        path.move_to((c.x, c.y - MARK_RADIUS_MM));
        path.line_to((c.x, c.y + MARK_RADIUS_MM));
        path.extend(kurbo::Circle::new((c.x, c.y), MARK_RADIUS_MM / 2.).path_elements(0.001));
    }
    path
}

fn pdf(page: TargetBounds, art: &[Art], marks: BezPath) -> Result<Vec<u8>, DocumentError> {
    use lopdf::{Dictionary, Document as Pdf, Object, Stream, dictionary};
    use std::fmt::Write as _;
    let failed = |error: &dyn std::fmt::Display| format!("The PDF can't be written: {error}");
    let mut pdf = Pdf::with_version("1.5");
    // Millimetres down the page from here on; PDF counts points upwards.
    let mut content = format!(
        "{POINTS_PER_MM:.9} 0 0 -{POINTS_PER_MM:.9} {:.6} {:.6} cm {LINE_MM} w 4 M\n",
        -page.x * POINTS_PER_MM,
        (page.y + page.height) * POINTS_PER_MM
    );
    let mut images = Dictionary::new();
    let mut names: HashMap<&str, String> = HashMap::new();
    let marks = Art::Vector {
        path: marks,
        filled: false,
    };
    for item in art.iter().chain([&marks]) {
        match item {
            Art::Vector { path, filled } => {
                let mut at = kurbo::Point::ZERO;
                for element in path {
                    match element {
                        PathEl::MoveTo(p) => _ = write!(content, "{:.6} {:.6} m ", p.x, p.y),
                        PathEl::LineTo(p) => _ = write!(content, "{:.6} {:.6} l ", p.x, p.y),
                        PathEl::QuadTo(q, p) => {
                            let cubic = kurbo::QuadBez::new(at, q, p).raise();
                            curve_to(&mut content, cubic.p1, cubic.p2, p);
                        }
                        PathEl::CurveTo(a, b, p) => curve_to(&mut content, a, b, p),
                        PathEl::ClosePath => content.push_str("h "),
                    }
                    at = element.end_point().unwrap_or(at);
                }
                if !path.is_empty() {
                    content.push_str(if *filled { "f\n" } else { "S\n" });
                }
            }
            Art::Image(asset, transform) => {
                let (w, h) = (asset.info.pixel_width, asset.info.pixel_height);
                if !names.contains_key(asset.info.sha256.as_str()) {
                    let rgba = asset.asset()?.rgba_bytes().as_chunks::<4>().0;
                    let mut stream = |space: &str, data: Vec<u8>, mask: Option<Object>| {
                        let mut image = dictionary! {
                            "Type" => "XObject", "Subtype" => "Image",
                            "Width" => w, "Height" => h,
                            "ColorSpace" => space, "BitsPerComponent" => 8,
                        };
                        if let Some(mask) = mask {
                            image.set("SMask", mask);
                        }
                        let mut stream = Stream::new(image, data);
                        stream.compress().map_err(|error| failed(&error))?;
                        Ok::<_, String>(Object::Reference(pdf.add_object(stream)))
                    };
                    let mask = if rgba.iter().any(|p| p[3] != 255) {
                        let alpha = rgba.iter().map(|p| p[3]).collect();
                        Some(stream("DeviceGray", alpha, None)?)
                    } else {
                        None
                    };
                    let rgb = rgba.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
                    let image = stream("DeviceRGB", rgb, mask)?;
                    let name = format!("Im{}", names.len());
                    images.set(name.as_str(), image);
                    names.insert(&asset.info.sha256, name);
                }
                // PDF draws an image in the unit square, its first row on top.
                let unit = transform.affine()
                    * kurbo::Affine::new([f64::from(w), 0., 0., -f64::from(h), 0., f64::from(h)]);
                let [a, b, c, d, e, f] = unit.as_coeffs();
                let name = &names[asset.info.sha256.as_str()];
                _ = writeln!(
                    content,
                    "q {a:.9} {b:.9} {c:.9} {d:.9} {e:.6} {f:.6} cm /{name} Do Q"
                );
            }
        }
    }
    let mut stream = Stream::new(Dictionary::new(), content.into_bytes());
    stream.compress().map_err(|error| failed(&error))?;
    let contents = pdf.add_object(stream);
    let pages = pdf.new_object_id();
    let points = |mm: f64| Object::Real(mm * POINTS_PER_MM);
    let leaf = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => contents,
        "MediaBox" => vec![0.into(), 0.into(), points(page.width), points(page.height)],
        "Resources" => dictionary! { "XObject" => images },
    });
    pdf.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! { "Type" => "Pages", "Kids" => vec![leaf.into()], "Count" => 1 },
        ),
    );
    let catalog = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).map_err(|error| failed(&error))?;
    Ok(bytes)
}

fn curve_to(content: &mut String, a: kurbo::Point, b: kurbo::Point, p: kurbo::Point) {
    use std::fmt::Write as _;
    _ = write!(
        content,
        "{:.6} {:.6} {:.6} {:.6} {:.6} {:.6} c ",
        a.x, a.y, b.x, b.y, p.x, p.y
    );
}

/// Lines and closed or open polylines in millimetres, `y` up from the page's
/// bottom left corner. The marks are on a layer of their own.
fn dxf(page: TargetBounds, art: &[Art], marks: &BezPath) -> Result<Vec<u8>, DocumentError> {
    use dxf::{
        Drawing, LwPolylineVertex,
        entities::{Entity, EntityType, LwPolyline},
        enums::{AcadVersion, DrawingUnits, Units},
    };
    let mut drawing = Drawing::new();
    drawing.header.version = AcadVersion::R2000;
    drawing.header.default_drawing_units = Units::Millimeters;
    drawing.header.drawing_units = DrawingUnits::Metric;
    let mut add = |path: &BezPath, layer: &str| {
        let mut contours: Vec<(LwPolyline, bool)> = Vec::new();
        kurbo::flatten(path, DXF_TOLERANCE_MM, |element| match element {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => {
                if matches!(element, PathEl::MoveTo(_)) {
                    contours.push(Default::default());
                }
                if let Some((contour, _)) = contours.last_mut() {
                    contour.vertices.push(LwPolylineVertex {
                        x: p.x - page.x,
                        y: page.y + page.height - p.y,
                        ..Default::default()
                    });
                }
            }
            PathEl::ClosePath => {
                if let Some((_, closed)) = contours.last_mut() {
                    *closed = true;
                }
            }
            _ => {}
        });
        for (mut contour, closed) in contours {
            let ends = |c: &LwPolyline| {
                let (a, b) = (c.vertices.first()?, c.vertices.last()?);
                Some((a.x - b.x).hypot(a.y - b.y))
            };
            // The closed flag draws the last side, so don't repeat the start.
            if closed && contour.vertices.len() > 2 && ends(&contour).is_some_and(|d| d < 1e-9) {
                contour.vertices.pop();
            }
            contour.set_is_closed(closed);
            let mut entity = Entity::new(EntityType::LwPolyline(contour));
            entity.common.layer = layer.into();
            drawing.add_entity(entity);
        }
    };
    for item in art {
        if let Art::Vector { path, .. } = item {
            add(path, "0");
        }
    }
    add(marks, "Registration marks");
    let mut bytes = Vec::new();
    drawing
        .save(&mut bytes)
        .map_err(|error| format!("The DXF can't be written: {error}"))?;
    Ok(bytes)
}

/// The page on white, `dpi` pixels to the inch.
fn png(
    page: TargetBounds,
    art: &[Art],
    marks: BezPath,
    dpi: u32,
) -> Result<Vec<u8>, DocumentError> {
    use tiny_skia::{
        Color, FillRule, FilterQuality, IntSize, Paint, Pixmap, PixmapPaint, Stroke, Transform,
    };
    let scale = f64::from(dpi) / MM_PER_INCH;
    let size = |mm: f64| (mm * scale).round().max(1.);
    let (width, height) = (size(page.width), size(page.height));
    let mut pixmap = (width * height <= MAX_PIXELS as f64)
        .then(|| Pixmap::new(width as u32, height as u32))
        .flatten()
        .ok_or_else(|| {
            format!(
                "The picture would be {width} × {height} pixels; choose a lower resolution or export less"
            )
        })?;
    pixmap.fill(Color::WHITE);
    let to_pixels = kurbo::Affine::scale(scale) * kurbo::Affine::translate((-page.x, -page.y));
    let ink = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let line = Stroke {
        width: (LINE_MM * scale) as f32,
        ..Default::default()
    };
    let marks = Art::Vector {
        path: marks,
        filled: false,
    };
    for item in art.iter().chain([&marks]) {
        match item {
            Art::Vector { path, filled } => {
                let mut builder = tiny_skia::PathBuilder::new();
                let xy = |p: kurbo::Point| (p.x as f32, p.y as f32);
                for element in to_pixels * path {
                    match element {
                        PathEl::MoveTo(p) => builder.move_to(xy(p).0, xy(p).1),
                        PathEl::LineTo(p) => builder.line_to(xy(p).0, xy(p).1),
                        PathEl::QuadTo(q, p) => {
                            builder.quad_to(xy(q).0, xy(q).1, xy(p).0, xy(p).1);
                        }
                        PathEl::CurveTo(a, b, p) => {
                            builder.cubic_to(xy(a).0, xy(a).1, xy(b).0, xy(b).1, xy(p).0, xy(p).1);
                        }
                        PathEl::ClosePath => builder.close(),
                    }
                }
                let Some(path) = builder.finish() else {
                    continue;
                };
                let still = Transform::identity();
                if *filled {
                    pixmap.fill_path(&path, &ink, FillRule::Winding, still, None);
                } else {
                    pixmap.stroke_path(&path, &ink, &line, still, None);
                }
            }
            Art::Image(asset, transform) => {
                let (w, h) = (asset.info.pixel_width, asset.info.pixel_height);
                let mut rgba = asset.asset()?.rgba_bytes().to_vec();
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    let alpha = u16::from(pixel[3]);
                    for channel in &mut pixel[..3] {
                        *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
                    }
                }
                let mut placed = to_pixels * transform.affine();
                let mut picture = image::RgbaImage::from_raw(w, h, rgba)
                    .ok_or(crate::raster::RasterError::Invalid)?;
                // Average the pixels of a picture shrunk by more than half.
                let shrink = placed.determinant().abs().sqrt();
                if shrink < 0.5 {
                    let small = |n: u32| ((f64::from(n) * shrink).ceil() as u32).max(1);
                    let (sw, sh) = (small(w), small(h));
                    picture = image::imageops::resize(
                        &picture,
                        sw,
                        sh,
                        image::imageops::FilterType::Triangle,
                    );
                    placed *= kurbo::Affine::scale_non_uniform(
                        f64::from(w) / f64::from(sw),
                        f64::from(h) / f64::from(sh),
                    );
                }
                let picture = IntSize::from_wh(picture.width(), picture.height())
                    .and_then(|size| Pixmap::from_vec(picture.into_raw(), size))
                    .ok_or(crate::raster::RasterError::Invalid)?;
                let [a, b, c, d, e, f] = placed.as_coeffs().map(|n| n as f32);
                pixmap.draw_pixmap(
                    0,
                    0,
                    picture.as_ref(),
                    &PixmapPaint {
                        quality: if shrink < 1. {
                            FilterQuality::Bilinear
                        } else {
                            FilterQuality::Nearest
                        },
                        ..Default::default()
                    },
                    Transform::from_row(a, b, c, d, e, f),
                    None,
                );
            }
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, pixmap.width(), pixmap.height());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let per_metre = (scale * 1000.).round() as u32;
    encoder.set_pixel_dims(Some(png::PixelDimensions {
        xppu: per_metre,
        yppu: per_metre,
        unit: png::Unit::Meter,
    }));
    // The page is opaque, so premultiplied pixels are plain ones.
    let rgb: Vec<u8> = (pixmap.data().as_chunks::<4>().0.iter())
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&rgb))
        .map_err(|error| format!("The PNG can't be written: {error}"))?;
    Ok(bytes)
}
