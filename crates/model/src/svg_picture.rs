//! An SVG opened as one picture with its own colours, for printing. It is an
//! image like any other: a PNG that also carries the drawing it was made from,
//! in a chunk of its own, so [`crate::print_render`] can draw it again at the
//! density of the print. The drawing is stored simplified: text as outlines,
//! styles and clones worked in, embedded images as bounded PNGs. Nothing named
//! in the file is ever read: no other file and no address.
//! See `docs/design/print-artwork.md`.
use crate::raster::{self, MAX_PIXELS, RasterAsset, RasterError};
use crate::svg_import::{MAX_SVG_BYTES, SvgUnitProfile, drawing_scale};
use crate::svg_weight::{self, Room};
use crate::text::FontRegistry;
use resvg::usvg::{self, Group, ImageKind, Node, Tree, fontdb};
use std::collections::BTreeSet;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};
use tiny_skia::{Pixmap, Transform};

/// A private chunk that a program which changes the pixels must drop.
const CHUNK: [u8; 4] = *b"svGC";
/// The simplified drawing, which spells out clones and text.
const MAX_DRAWING_BYTES: usize = 64 * 1024 * 1024;
/// The pixels of the picture shown on the design, and engraved.
const PIXELS_PER_MM: f64 = 20.;
const MAX_SIDE: f64 = 4096.;
/// What the layers of a drawing may take at once, and all together.
const MAX_LAYER_BYTES: f64 = 512. * 1024. * 1024.;
const MAX_LAYER_WORK: f64 = 64. * 1024. * 1024. * 1024.;
const MAX_DRAWN_NODES: usize = 4_000_000;

/// An SVG ready to be imported as an image.
pub struct SvgPicture {
    pub png: Vec<u8>,
    pub width_mm: f64,
    /// What could not be kept, in plain language.
    pub warnings: Vec<String>,
}

/// The drawing of a picture that was made from an SVG.
pub(crate) struct Drawing {
    pub tree: Tree,
    filtered: bool,
}

pub fn is_svg(bytes: &[u8]) -> bool {
    let start = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    start.trim_ascii_start().first() == Some(&b'<')
}

/// Open an SVG as a picture, at the size its outlines are imported.
pub fn open(
    bytes: &[u8],
    profile: SvgUnitProfile,
    fonts: &Arc<FontRegistry>,
) -> Result<SvgPicture, RasterError> {
    if bytes.len() > MAX_SVG_BYTES {
        return Err(RasterError::ResourceLimit);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| RasterError::InvalidSvg)?;
    let (mm_per_unit, view_box) =
        drawing_scale(text, profile).map_err(|_| RasterError::InvalidSvg)?;
    let notes = Notes::default();
    let faces = if text.contains("<text") {
        font_database(fonts)
    } else {
        fontdb::Database::new()
    };
    let parsed = parse(text, faces, &notes)?;
    let size = parsed.size();
    let (width, height) = (f64::from(size.width()), f64::from(size.height()));
    // The drawing keeps its proportions, so the tighter side sets the scale.
    let per_unit = view_box.map_or(1., |[_, _, w, h]| (width / w).min(height / h));
    let width_mm = width / per_unit * mm_per_unit;
    let height_mm = height / per_unit * mm_per_unit;
    if ![width_mm, height_mm]
        .into_iter()
        .all(|mm| mm.is_finite() && mm > 0.)
    {
        return Err(RasterError::InvalidSvg);
    }

    let simple = parsed.to_string(&usvg::WriteOptions {
        indent: usvg::Indent::None,
        attributes_indent: usvg::Indent::None,
        ..Default::default()
    });
    if simple.len() > MAX_DRAWING_BYTES {
        return Err(RasterError::ResourceLimit);
    }
    // Shown from the stored drawing, so it is what a print will show.
    let drawing = read(&simple)?;
    let pixmap = drawing.whole(width_mm * PIXELS_PER_MM, height_mm * PIXELS_PER_MM)?;
    if pixmap.pixels().iter().all(|pixel| pixel.alpha() == 0) {
        return Err(RasterError::EmptySvg);
    }
    let (pixel_width, pixel_height) = (pixmap.width(), pixmap.height());
    let mut rgba = pixmap.take();
    raster::straighten_alpha(&mut rgba);
    Ok(SvgPicture {
        png: raster::encode_png_with(
            pixel_width,
            pixel_height,
            &rgba,
            Some((CHUNK, simple.as_bytes())),
        )?,
        width_mm,
        warnings: notes.messages(),
    })
}

/// The drawing an image carries, if it was made from an SVG.
pub(crate) fn drawing(asset: &RasterAsset) -> Result<Option<Drawing>, RasterError> {
    let Some(chunk) = raster::png_chunk(asset.png_bytes(), CHUNK) else {
        return Ok(None);
    };
    if chunk.len() > MAX_DRAWING_BYTES {
        return Err(RasterError::ResourceLimit);
    }
    let text = std::str::from_utf8(chunk).map_err(|_| RasterError::InvalidSvg)?;
    read(text).map(Some)
}

/// A stored drawing needs no fonts: its text is outlines.
fn read(simple: &str) -> Result<Drawing, RasterError> {
    let tree = parse(simple, fontdb::Database::new(), &Notes::default())?;
    let filtered = filtered(&tree);
    Ok(Drawing { tree, filtered })
}

/// What drawing a tree takes, counted before it is drawn: resvg opens a layer
/// up to five times as wide and as high as the canvas for each group that needs
/// one, and draws a pattern's tile whole.
struct Cost {
    nodes: usize,
    /// Bytes of all layers, one after the other.
    work: f64,
}
/// The canvas a node is drawn on, and the largest layer that may be opened.
#[derive(Clone, Copy)]
struct Canvas {
    size: [f32; 2],
    limit: [f32; 2],
}
impl Canvas {
    fn new(size: [f32; 2]) -> Self {
        Self {
            size,
            limit: size.map(|side| side * 5.),
        }
    }
    fn bytes(self) -> f64 {
        f64::from(self.size[0]) * f64::from(self.size[1]) * 4.
    }
}
impl Cost {
    /// The most bytes held at once while the children of `group` are drawn.
    fn children(&mut self, group: &Group, at: Transform, on: Canvas) -> Result<f64, RasterError> {
        let mut most: f64 = 0.;
        for node in group.children() {
            // Masks and patterns are shared, so a short file can hold many.
            self.nodes += 1;
            if self.nodes > MAX_DRAWN_NODES {
                return Err(RasterError::ResourceLimit);
            }
            most = most.max(match node {
                Node::Group(group) => self.group(group, at, on)?,
                Node::Text(text) => self.group(text.flattened(), at, on)?,
                Node::Image(image) => match image.kind() {
                    ImageKind::SVG(tree) => {
                        self.work += on.bytes();
                        on.bytes() + self.children(tree.root(), at, Canvas::new(on.size))?
                    }
                    _ => 0.,
                },
                Node::Path(path) => {
                    let paints = [
                        path.fill().map(usvg::Fill::paint),
                        path.stroke().map(usvg::Stroke::paint),
                    ];
                    let mut most: f64 = 0.;
                    for paint in paints.into_iter().flatten() {
                        if let usvg::Paint::Pattern(pattern) = paint {
                            let (sx, sy) = at.pre_concat(pattern.transform()).get_scale();
                            let rect = pattern.rect();
                            let tile = Canvas {
                                size: [rect.width() * sx, rect.height() * sy],
                                limit: on.limit,
                            };
                            self.work += tile.bytes();
                            let scale = Transform::from_scale(sx, sy);
                            let inside = self.children(pattern.root(), scale, tile)?;
                            most = most.max(tile.bytes() + inside);
                        }
                    }
                    most
                }
            });
        }
        Ok(most)
    }

    fn group(&mut self, group: &Group, at: Transform, on: Canvas) -> Result<f64, RasterError> {
        let at = at.pre_concat(group.transform());
        if !group.should_isolate() {
            return self.children(group, at, on);
        }
        let Some(area) = group.layer_bounding_box().transform(at) else {
            return Ok(0.);
        };
        let layer = Canvas {
            size: [
                (area.width() + 5.).min(on.limit[0]),
                (area.height() + 5.).min(on.limit[1]),
            ],
            limit: on.limit,
        };
        let bytes = layer.bytes();
        let mut most = self.children(group, at, layer)?;
        for filter in group.filters() {
            most = most.max(bytes * (filter.primitives().len() + 3) as f64);
        }
        if let Some(clip) = group.clip_path() {
            most = most.max(bytes * self.clip_layers(clip)?);
        }
        let mut mask = group.mask();
        let mut held = 0.;
        while let Some(own) = mask {
            held += 2. * bytes;
            most = most.max(held + self.children(own.root(), at, layer)?);
            mask = own.mask();
        }
        self.work += bytes + most;
        Ok(bytes + most)
    }

    /// How many canvases are open at once to apply `clip`.
    fn clip_layers(&mut self, clip: &usvg::ClipPath) -> Result<f64, RasterError> {
        let mut most = self.clips_in(clip.root())?;
        if let Some(clip) = clip.clip_path() {
            most = most.max(self.clip_layers(clip)?);
        }
        Ok(2. + most)
    }
    fn clips_in(&mut self, group: &Group) -> Result<f64, RasterError> {
        let mut most: f64 = 0.;
        for node in group.children() {
            self.nodes += 1;
            if self.nodes > MAX_DRAWN_NODES {
                return Err(RasterError::ResourceLimit);
            }
            if let Node::Group(inner) = node {
                let mut own = self.clips_in(inner)?;
                if let Some(clip) = inner.clip_path() {
                    own = 1. + own.max(self.clip_layers(clip)?);
                }
                most = most.max(own);
            }
        }
        Ok(most)
    }
}

/// Whether anything in `group` is blurred, shadowed or otherwise filtered.
fn filtered(tree: &Tree) -> bool {
    fn nested(group: &Group) -> bool {
        group.children().iter().any(|node| match node {
            Node::Group(group) => nested(group),
            Node::Image(image) => match image.kind() {
                ImageKind::SVG(tree) => filtered(tree),
                _ => false,
            },
            _ => false,
        })
    }
    // The tree lists the filters of its masks and patterns too.
    !tree.filters().is_empty() || nested(tree.root())
}

impl Drawing {
    /// Whether it may be drawn a band at a time: a filter needs what lies
    /// around the band, and the memory has to stay bounded.
    pub fn in_bands(&self, at: Transform, width: u32, rows: u32) -> bool {
        !self.filtered && self.fits(at, width, rows)
    }
    pub fn fits(&self, at: Transform, width: u32, rows: u32) -> bool {
        let mut cost = Cost { nodes: 0, work: 0. };
        let canvas = Canvas::new([width as f32, rows as f32]);
        (cost.children(self.tree.root(), at, canvas))
            .is_ok_and(|bytes| bytes <= MAX_LAYER_BYTES && cost.work <= MAX_LAYER_WORK)
    }

    /// All of it on a picture of about `width` x `height` pixels, or smaller
    /// where that would take too much memory.
    pub fn whole(&self, width: f64, height: f64) -> Result<Pixmap, RasterError> {
        let size = self.tree.size();
        let mut part = (MAX_SIDE / width.max(height)).min(1.);
        for _ in 0..6 {
            let side = |n: f64| ((n * part).round().max(1.)) as u32;
            let (w, h) = (side(width), side(height));
            let place = Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
            if self.fits(place, w, h) {
                let mut pixmap = Pixmap::new(w, h).ok_or(RasterError::ResourceLimit)?;
                resvg::render(&self.tree, place, &mut pixmap.as_mut());
                return Ok(pixmap);
            }
            part /= 2.;
        }
        Err(RasterError::ResourceLimit)
    }
}

#[derive(Default)]
struct Notes {
    outside_image: AtomicBool,
    unread_image: AtomicBool,
    fonts: Mutex<BTreeSet<String>>,
}
impl Notes {
    fn messages(self) -> Vec<String> {
        let mut messages = Vec::new();
        if self.outside_image.into_inner() {
            messages
                .push("Images kept in other files were left out; embed them in the SVG".to_owned());
        }
        if self.unread_image.into_inner() {
            messages.push("Some embedded images could not be read and were left out".to_owned());
        }
        let fonts = self.fonts.into_inner().unwrap_or_default();
        if !fonts.is_empty() {
            let names: Vec<String> = fonts.into_iter().take(8).collect();
            messages.push(format!(
                "Fonts that aren't installed were replaced: {}",
                names.join(", ")
            ));
        }
        messages
    }
}

fn parse(text: &str, faces: fontdb::Database, notes: &Notes) -> Result<Tree, RasterError> {
    let pixels = AtomicUsize::new(0);
    let room = Room::default();
    let document = svg_weight::admit(text, &room)?;
    let choose = usvg::FontResolver::default_font_selector();
    let options = usvg::Options {
        // The family of text that names none, and of the last resort.
        font_family: faces.family_name(&fontdb::Family::Serif).to_owned(),
        fontdb: Arc::new(faces),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, data, options| {
                let image = if mime == "image/svg+xml" || is_svg(&data) {
                    // Compressed data, which could unpack to any size, isn't text.
                    std::str::from_utf8(&data)
                        .ok()
                        .and_then(|text| svg_weight::admit(text, &room).ok())
                        .and_then(|_| Tree::from_data_nested(&data, options).ok())
                        .map(ImageKind::SVG)
                } else {
                    bounded_png(&data, &pixels).map(|png| ImageKind::PNG(Arc::new(png)))
                };
                if image.is_none() {
                    notes.unread_image.store(true, Relaxed);
                }
                image
            }),
            resolve_string: Box::new(|_, _| {
                notes.outside_image.store(true, Relaxed);
                None
            }),
        },
        font_resolver: usvg::FontResolver {
            select_font: Box::new(move |font, faces| {
                let named = font.families().iter().find_map(|family| match family {
                    usvg::FontFamily::Named(name) => Some(name),
                    _ => None,
                });
                if let Some(name) = named
                    && !faces.faces().any(|face| {
                        face.families
                            .iter()
                            .any(|(own, _)| own.eq_ignore_ascii_case(name))
                    })
                    && let Ok(mut missing) = notes.fonts.lock()
                {
                    missing.insert(name.chars().take(60).collect());
                }
                choose(font, faces)
            }),
            select_fallback: usvg::FontResolver::default_fallback_selector(),
        },
        ..Default::default()
    };
    Tree::from_xmltree(&document, &options).map_err(|error| match error {
        usvg::Error::ElementsLimitReached
        | usvg::Error::ParsingFailed(usvg::roxmltree::Error::NodesLimitReached) => {
            RasterError::ResourceLimit
        }
        _ => RasterError::InvalidSvg,
    })
}

/// An embedded image under the limits of an imported one, all of them together
/// at most [`MAX_PIXELS`].
fn bounded_png(data: &[u8], pixels: &AtomicUsize) -> Option<Vec<u8>> {
    let left = MAX_PIXELS.checked_sub(pixels.load(Relaxed))?;
    let picture = raster::decode_still(data, left, 4 * MAX_PIXELS as u64).ok()?;
    let rgba = picture.into_rgba8();
    pixels.fetch_add(rgba.len() / 4, Relaxed);
    raster::encode_png(rgba.width(), rgba.height(), rgba.as_raw()).ok()
}

/// The app's fonts, bundled and installed, without copying them.
fn font_database(fonts: &Arc<FontRegistry>) -> fontdb::Database {
    struct FaceFile(Arc<FontRegistry>, usize);
    impl AsRef<[u8]> for FaceFile {
        fn as_ref(&self) -> &[u8] {
            self.0.font_file(self.1)
        }
    }
    let mut faces = fontdb::Database::new();
    for index in fonts.outline_font_files() {
        let file = Arc::new(FaceFile(fonts.clone(), index));
        faces.load_font_source(fontdb::Source::Binary(file));
    }
    // What a file asks for by kind only: a usual font, or a bundled one.
    let pick = |names: &[&str]| -> String {
        let known = |name: &&&str| {
            (faces.faces()).any(|face| face.families.iter().any(|(own, _)| own == **name))
        };
        (names.iter().find(known).or(names.last())).map_or_else(String::new, |s| s.to_string())
    };
    let serif = pick(&[
        "Times New Roman",
        "Liberation Serif",
        "DejaVu Serif",
        "Arvo",
    ]);
    let sans = pick(&["Arial", "Liberation Sans", "DejaVu Sans", "Lato"]);
    let mono = pick(&[
        "Courier New",
        "Liberation Mono",
        "DejaVu Sans Mono",
        "Space Mono",
    ]);
    let script = pick(&["Comic Sans MS", "Alex Brush"]);
    faces.set_serif_family(serif);
    faces.set_fantasy_family(sans.clone());
    faces.set_sans_serif_family(sans);
    faces.set_monospace_family(mono);
    faces.set_cursive_family(script);
    faces
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn picture(body: &str) -> SvgPicture {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="20mm" height="10mm" viewBox="0 0 200 100">{body}</svg>"#
        );
        open(
            svg.as_bytes(),
            SvgUnitProfile::Studio72,
            &FontRegistry::bundled(),
        )
        .unwrap()
    }
    /// The pixel over a point of the 200 x 100 drawing.
    fn at(picture: &SvgPicture, x: usize, y: usize) -> [u8; 4] {
        let asset = raster::decode_png(&picture.png).unwrap();
        assert_eq!(
            (asset.info().pixel_width, asset.info().pixel_height),
            (400, 200)
        );
        asset.rgba_bytes().as_chunks::<4>().0[y * 2 * 400 + x * 2]
    }

    #[test]
    fn styles_gradients_opacity_and_strokes_keep_their_colours() {
        let p = picture(
            r##"<style>.a{fill:#ff8000}</style>
            <linearGradient id="g"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
            <rect class="a" width="50" height="50"/>
            <rect x="50" width="100" height="50" fill="url(#g)"/>
            <g opacity="0.5"><rect y="50" width="50" height="50" fill="lime"/></g>
            <path d="M100 75h80" stroke="#00f" stroke-width="20" fill="none"/>"##,
        );
        assert_eq!(p.width_mm, 20.);
        assert!(p.warnings.is_empty());
        assert_eq!(at(&p, 25, 25), [255, 128, 0, 255]);
        let [red, _, blue, alpha] = at(&p, 100, 25);
        assert!(red.abs_diff(blue) < 4 && red > 120 && alpha == 255);
        assert!(at(&p, 52, 25)[0] > 245);
        let [_, green, _, alpha] = at(&p, 25, 75);
        assert_eq!((green, alpha), (255, 128));
        assert_eq!(at(&p, 140, 75), [0, 0, 255, 255]);
        assert_eq!(at(&p, 190, 10)[3], 0, "the page itself is clear");
    }

    #[test]
    fn text_is_stored_as_outlines_and_a_missing_font_is_named() {
        let p = picture(
            r#"<text x="10" y="80" font-size="90" font-family="Lato" fill="purple">H</text>
               <text x="110" y="80" font-size="90" font-family="No Such Font">I</text>"#,
        );
        assert_eq!(
            p.warnings,
            ["Fonts that aren't installed were replaced: No Such Font"]
        );
        let asset = raster::decode_png(&p.png).unwrap();
        let stored = raster::png_chunk(&p.png, CHUNK).unwrap();
        assert!(!String::from_utf8_lossy(stored).contains("<text"));
        assert!(drawing(&asset).unwrap().is_some());
        let purple =
            (asset.rgba_bytes().as_chunks::<4>().0.iter()).filter(|p| **p == [128, 0, 128, 255]);
        assert!(purple.count() > 1000);
    }

    #[test]
    fn embedded_images_are_kept_and_nothing_else_is_read() {
        let png = raster::encode_png(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        let folder = std::env::temp_dir().join(format!("lasercraft-svg-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("secret.png");
        std::fs::write(&file, &png).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        let image = |x: u32, href: &str| {
            format!(
                r#"<image x="{x}" width="100" height="50" image-rendering="optimizeSpeed" xlink:href="{href}"/>"#
            )
        };
        let p = picture(&format!(
            "{}{}{}",
            image(0, &format!("data:image/png;base64,{data}")),
            image(100, file.to_str().unwrap()),
            image(100, "http://127.0.0.1:9/a.png"),
        ));
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(at(&p, 25, 25), [255, 0, 0, 255]);
        assert_eq!(at(&p, 75, 25), [0, 255, 0, 255]);
        assert_eq!(at(&p, 150, 25)[3], 0);
        assert_eq!(
            p.warnings,
            ["Images kept in other files were left out; embed them in the SVG"]
        );
        // Nor through an entity.
        let entity = r#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/hostname">]><svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><text>&x;</text></svg>"#;
        let fonts = FontRegistry::bundled();
        assert!(open(entity.as_bytes(), SvgUnitProfile::Svg96, &fonts).is_err());
    }

    #[test]
    fn a_drawing_with_many_shared_parts_opens() {
        let part = r##"<g opacity="0.9" clip-path="url(#c)"><path d="M0 0c1 1 2 2 3 3h1v-3z" fill="url(#g)"/></g>"##;
        let uses: String = (0..5000)
            .map(|n| {
                format!(
                    r##"<use xlink:href="#s" x="{}" y="{}"/>"##,
                    n % 100 * 2,
                    n / 100 * 2
                )
            })
            .collect();
        let p = picture(&format!(
            r##"<linearGradient id="g"><stop stop-color="red"/></linearGradient>
            <clipPath id="c"><rect width="5" height="5"/></clipPath>
            <symbol id="s" overflow="visible">{}</symbol>{uses}"##,
            part.repeat(10)
        ));
        assert_eq!(at(&p, 100, 50)[0], 255);
    }

    #[test]
    fn hostile_drawings_are_refused() {
        let fonts = FontRegistry::bundled();
        let refused = |body: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="20mm" height="10mm">{body}</svg>"#
            );
            open(svg.as_bytes(), SvgUnitProfile::Svg96, &fonts).err()
        };
        // Clones of clones: 10^8 of them.
        let mut clones = r#"<rect id="a0" width="1" height="1"/>"#.to_owned();
        for level in 1..=8 {
            let uses = format!(r##"<use xlink:href="#a{}"/>"##, level - 1).repeat(10);
            clones.push_str(&format!(r#"<g id="a{level}">{uses}</g>"#));
        }
        assert_eq!(refused(&clones), Some(RasterError::ResourceLimit));
        // Masks in masks, shared: 10^9 of them to draw.
        let mut masks =
            r#"<mask id="m0"><rect width="9" height="9" fill="white"/></mask>"#.to_owned();
        for level in 1..=9 {
            let used = format!(
                r##"<rect width="9" height="9" fill="white" mask="url(#m{})"/>"##,
                level - 1
            );
            masks.push_str(&format!(
                r#"<mask id="m{level}">{}</mask>"#,
                used.repeat(10)
            ));
        }
        masks.push_str(r##"<rect width="9" height="9" mask="url(#m9)"/>"##);
        assert_eq!(refused(&masks), Some(RasterError::ResourceLimit));
        // A pattern tile far larger than the page.
        let tile = r##"<pattern id="p" width="900000" height="900000" patternUnits="userSpaceOnUse"><rect width="9" height="9"/></pattern><rect width="9" height="9" fill="url(#p)"/>"##;
        assert_eq!(refused(tile), Some(RasterError::ResourceLimit));
        // Layers in layers, each as large as the page.
        let depth = 900;
        let layers = format!(
            r#"{}<rect width="9" height="9"/><rect width="99mm" height="99mm"/>{}"#,
            r#"<g opacity="0.9">"#.repeat(depth),
            "</g>".repeat(depth)
        );
        assert_eq!(refused(&layers), Some(RasterError::ResourceLimit));
        assert_eq!(
            refused(r#"<rect width="0" height="5"/>"#),
            Some(RasterError::EmptySvg)
        );
        for bytes in [&b"<svg"[..], b"<html/>", b"\xff\xfe<svg/>", b""] {
            assert!(open(bytes, SvgUnitProfile::Svg96, &fonts).is_err());
        }
    }

    #[test]
    fn the_picture_is_as_large_as_the_imported_outlines() {
        use crate::svg_import::{SvgGeometry, parse_svg_design_with_profile};
        let fonts = FontRegistry::bundled();
        for root in [
            r#"width="40mm" height="20mm" viewBox="0 0 80 40""#,
            r#"width="80" height="40""#,
            r#"viewBox="0 0 80 40""#,
            r#"width="4in" viewBox="0 0 80 40" height="1in""#,
            r#"width="100mm" height="50mm""#,
        ] {
            for profile in [SvgUnitProfile::Studio72, SvgUnitProfile::Svg96] {
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" {root}><rect x="0" y="0" width="40" height="40"/></svg>"#
                );
                let outlines = parse_svg_design_with_profile(svg.as_bytes(), profile).unwrap();
                let SvgGeometry::Rectangle { width_mm, .. } = outlines.leaves[0] else {
                    panic!("a rectangle")
                };
                let picture = open(svg.as_bytes(), profile, &fonts).unwrap();
                let asset = raster::decode_png(&picture.png).unwrap();
                let (w, h) = (asset.info().pixel_width, asset.info().pixel_height);
                let pixels = asset.rgba_bytes().as_chunks::<4>().0;
                let middle = &pixels[(h / 10 * w) as usize..][..w as usize];
                let inked = middle.iter().filter(|p| p[3] > 127).count();
                let inked_mm = inked as f64 * picture.width_mm / f64::from(w);
                assert!(
                    (inked_mm - width_mm).abs() < 0.11,
                    "{root} {profile:?}: {inked_mm} {width_mm}"
                );
            }
        }
    }
}
