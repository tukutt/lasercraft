//! Open LightBurn `.lbrn2` and `.lbrn` projects: shapes, paths, groups, text
//! outlines and images at their real size, on layers with LightBurn's colours
//! and order. Its cut settings were made for another laser, so they only
//! appear in the layer names; the objects take Lasercraft's own defaults.
//! What isn't imported is named in the returned notes. The format is described
//! in `docs/design/lightburn-import.md`.
use crate::{
    compound::{CompoundOutline, MAX_OUTLINE_SEGMENTS},
    corners::{CornerStyle, RectangleCorners},
    curves::CurveTransform,
    design::{DESIGN_FORMAT, DESIGN_VERSION, Design, DesignError, DesignSheet},
    layers::{DEFAULT_LAYER, MAX_LAYER_NAME_CHARS, layers_for_colours, normalize_layer_name},
    material_context::{VectorAssignment, VectorOperation},
    model::{
        Document, DocumentError, GroupMember, MAX_GROUP_DEPTH, MAX_GROUPS, MAX_POINTS, MAX_SHAPES,
        PAGE_H, PAGE_W, Shape, ShapeGroup, normalize_project_name,
    },
    output::{OutputScope, OutputScopeState},
    path_ops::{path_contours, world_path},
    project::ProjectError,
    raster::{self, EngraveSettings, RasterAssetRef},
    svg_import::ImportWarnings,
};
use base64::Engine as _;
use kurbo::{Affine, BezPath, ParamCurve as _, PathEl, Point, Rect, Shape as _};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub const MAX_LBRN_BYTES: usize = 128 * 1024 * 1024;
const MAX_ELEMENTS: usize = 1 << 20;
const MAX_XML_DEPTH: usize = 128;
const MAX_ATTRIBUTES: usize = 64;
/// Segments of all paths together, however often they share their points.
const MAX_SEGMENTS: usize = 1 << 20;
/// Segments looked at to tell which contours lie in others.
const MAX_NESTING_WORK: usize = 1 << 27;
/// Shapes of one Fill layer looked at for overlaps.
const MAX_JOINED: usize = 4096;
/// Skipped texts and image layers a note names.
const MAX_NAMED: usize = 8;
/// No coordinate or factor in a real project comes near this.
const MAX_NUMBER: f64 = 1e6;
/// The two tool layers, whose objects are guides that never burn.
const TOOL_LAYERS: [u32; 2] = [30, 31];

/// An opened LightBurn project and plain-language notes on what was skipped.
pub struct LbrnImport {
    pub design: Design,
    pub notes: Vec<String>,
}

pub fn import_lbrn(bytes: &[u8], name: Option<&str>) -> Result<LbrnImport, DesignError> {
    if bytes.len() > MAX_LBRN_BYTES {
        return Err(DesignError::ResourceLimit);
    }
    let root = read_xml(bytes)?;
    let mut import = Import {
        shared: Shared::default(),
        pieces: Vec::new(),
        groups: Vec::new(),
        segments: 0,
        bare_texts: Vec::new(),
        notes: ImportWarnings::default(),
    };
    import.shared.collect(&root, &mut import.notes);
    // Y points up, unless the machine's origin is at the top. The two flags
    // say which way LightBurn shows the drawing.
    let axis = |mirrored: &str| if root.flag(mirrored) { -1. } else { 1. };
    let view = Affine::new([axis("MirrorX"), 0., 0., -axis("MirrorY"), 0., 0.]);
    import.walk(&root.children, view, 0);
    let layers = Layers::read(&root, &mut import.notes);
    let document = import.document(&layers)?;
    let own = root.child("Notes").and_then(|notes| notes.get("Notes"));
    if let Some(text) = own.map(str::trim).filter(|text| !text.is_empty()) {
        let short: String = text.chars().take(200).collect();
        import.notes.note(format!("The file's own notes: {short}"));
    }
    Ok(LbrnImport {
        design: Design {
            format: DESIGN_FORMAT.to_owned(),
            version: DESIGN_VERSION,
            name: name.and_then(|name| normalize_project_name(name).ok()),
            active_sheet_id: 1,
            sheets: vec![DesignSheet {
                id: 1,
                name: "Sheet 1".into(),
                processing_defaults: VectorAssignment::defaults(0),
                document,
            }],
        },
        notes: import.notes.messages(),
    })
}

fn invalid(message: &str) -> DesignError {
    DesignError::Project(ProjectError::Document(DocumentError::Invalid(
        message.into(),
    )))
}

/// An XML element with its text.
#[derive(Default)]
struct Node {
    name: String,
    attributes: Vec<(String, String)>,
    text: String,
    children: Vec<Node>,
}
impl Node {
    fn get(&self, name: &str) -> Option<&str> {
        (self.attributes.iter())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
    fn number(&self, name: &str) -> Option<f64> {
        number(self.get(name)?)
    }
    fn flag(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
    }
    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.name == name)
    }
    /// The value of a cut setting: `<speed Value="20"/>`.
    fn setting(&self, name: &str) -> Option<&str> {
        self.child(name)?.get("Value")
    }
    fn setting_number(&self, name: &str) -> Option<f64> {
        number(self.setting(name)?)
    }
}

fn number(text: &str) -> Option<f64> {
    (text.trim().parse::<f64>().ok()).filter(|value| value.abs() <= MAX_NUMBER)
}

fn read_xml(bytes: &[u8]) -> Result<Node, DesignError> {
    let not_lightburn = || invalid("This file isn't a LightBurn project, or it is damaged");
    let text = std::str::from_utf8(bytes).map_err(|_| not_lightburn())?;
    let mut reader = Reader::from_str(text.trim_start_matches('\u{feff}'));
    let mut open: Vec<Node> = vec![Node::default()];
    let mut elements = 0;
    let mut element = |start: &BytesStart<'_>| -> Result<Node, DesignError> {
        elements += 1;
        if elements > MAX_ELEMENTS {
            return Err(DesignError::ResourceLimit);
        }
        let utf8 = |bytes: &[u8]| {
            (std::str::from_utf8(bytes).map(str::to_owned)).map_err(|_| not_lightburn())
        };
        let mut node = Node {
            name: utf8(start.name().as_ref())?,
            ..Default::default()
        };
        for attribute in start.attributes().with_checks(false) {
            let attribute = attribute.map_err(|_| not_lightburn())?;
            if node.attributes.len() == MAX_ATTRIBUTES {
                return Err(DesignError::ResourceLimit);
            }
            let value = utf8(&attribute.value)?;
            let value = quick_xml::escape::unescape(&value).map_err(|_| not_lightburn())?;
            (node.attributes).push((utf8(attribute.key.as_ref())?, value.into_owned()));
        }
        Ok(node)
    };
    loop {
        match reader.read_event().map_err(|_| not_lightburn())? {
            Event::Start(start) => {
                if open.len() > MAX_XML_DEPTH {
                    return Err(DesignError::ResourceLimit);
                }
                open.push(element(&start)?);
            }
            Event::Empty(start) => {
                let node = element(&start)?;
                (open.last_mut().ok_or_else(not_lightburn)?.children).push(node);
            }
            Event::End(_) => {
                let node = open.pop().ok_or_else(not_lightburn)?;
                (open.last_mut().ok_or_else(not_lightburn)?.children).push(node);
            }
            Event::Text(text) => {
                let text = std::str::from_utf8(&text).map_err(|_| not_lightburn())?;
                if let Some(node) = open.last_mut() {
                    node.text.push_str(text);
                }
            }
            // No entity is ever expanded.
            Event::DocType(_) => return Err(not_lightburn()),
            Event::Eof => break,
            _ => {}
        }
    }
    let mut top = open.pop().ok_or_else(not_lightburn)?;
    if !open.is_empty() || top.children.len() != 1 {
        return Err(not_lightburn());
    }
    (top.children.pop())
        .filter(|root| root.name == "LightBurnProject")
        .ok_or_else(not_lightburn)
}

/// A path vertex with the curve handles leaving and arriving at it.
#[derive(Clone, Copy)]
struct Vertex {
    at: Point,
    leaving: Option<Point>,
    arriving: Option<Point>,
}
/// A line or curve between two vertices.
struct Primitive {
    curve: bool,
    from: usize,
    to: usize,
}
enum Primitives {
    List(Vec<Primitive>),
    /// Straight lines through every vertex, back to the first if closed.
    Through {
        closed: bool,
    },
}

/// A handle as the file has it. A coordinate that is 0 is left out, and a
/// lone x of 1 stands for "no handle".
fn handle(x: Option<f64>, y: Option<f64>) -> Option<Point> {
    match (x, y) {
        (None, None) | (Some(1.), None) => None,
        _ => Some(Point::new(x.unwrap_or(0.), y.unwrap_or(0.))),
    }
}

/// `V10 20c0x1c1x5c1y6` and so on, without spaces between the vertices.
fn vertices(text: &str) -> Option<Vec<Vertex>> {
    let mut found = Vec::new();
    for vertex in text.trim().strip_prefix('V')?.split('V') {
        if found.len() == MAX_POINTS {
            return None;
        }
        // A trailing S marks a smooth node.
        let value = |text: &str| number(text.trim().trim_end_matches('S'));
        let mut parts = vertex.split('c');
        let (x, y) = parts.next()?.trim().split_once(' ')?;
        let at = Point::new(value(x)?, value(y)?);
        let mut handles = [None; 4];
        for part in parts {
            let index = match part.get(..2)? {
                "0x" => 0,
                "0y" => 1,
                "1x" => 2,
                "1y" => 3,
                _ => return None,
            };
            handles[index] = Some(value(&part[2..])?);
        }
        found.push(Vertex {
            at,
            leaving: handle(handles[0], handles[1]),
            arriving: handle(handles[2], handles[3]),
        });
    }
    Some(found)
}

/// `L0 1B1 2L2 0`, or one word for lines through every vertex.
fn primitives(text: &str) -> Option<Primitives> {
    let text = text.trim();
    match text {
        "LineClosed" => return Some(Primitives::Through { closed: true }),
        "LineOpen" => return Some(Primitives::Through { closed: false }),
        _ => {}
    }
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(kind) = rest.chars().next() {
        if found.len() == MAX_POINTS {
            return None;
        }
        let curve = match kind {
            'L' => false,
            'B' => true,
            _ => return None,
        };
        let end = rest[1..].find(['L', 'B']).map_or(rest.len(), |at| at + 1);
        let (from, to) = rest[1..end].trim().split_once(' ')?;
        found.push(Primitive {
            curve,
            from: from.trim().parse().ok()?,
            to: to.trim().parse().ok()?,
        });
        rest = &rest[end..];
    }
    Some(Primitives::List(found))
}

/// The older `.lbrn` layout: an element for each vertex and primitive.
fn old_vertices(node: &Node) -> Option<Vec<Vertex>> {
    let found: Vec<_> = (node.children.iter())
        .filter(|child| child.name == "V")
        .map(|v| Vertex {
            at: Point::new(v.number("vx").unwrap_or(0.), v.number("vy").unwrap_or(0.)),
            leaving: handle(v.number("c0x"), v.number("c0y")),
            arriving: handle(v.number("c1x"), v.number("c1y")),
        })
        .collect();
    (!found.is_empty() && found.len() <= MAX_POINTS).then_some(found)
}
fn old_primitives(node: &Node) -> Option<Primitives> {
    (node.children.iter())
        .filter(|child| child.name == "P")
        .map(|p| {
            Some(Primitive {
                curve: match p.get("T")? {
                    "L" => false,
                    "B" => true,
                    _ => return None,
                },
                from: p.get("p0")?.parse().ok()?,
                to: p.get("p1")?.parse().ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .map(Primitives::List)
}

/// Joins the primitives into subpaths: one that doesn't start where the last
/// ended begins another. `None` past `limit` segments or on a missing vertex.
fn build_path(vertices: &[Vertex], primitives: &Primitives, limit: usize) -> Option<BezPath> {
    let through: Vec<Primitive>;
    let list = match primitives {
        Primitives::List(list) => list,
        Primitives::Through { closed } => {
            let count = vertices.len();
            let lines = if *closed { count } else { count - 1 };
            through = (0..lines)
                .map(|from| Primitive {
                    curve: false,
                    from,
                    to: (from + 1) % count,
                })
                .collect();
            &through
        }
    };
    if list.len() > limit {
        return None;
    }
    let mut path = BezPath::new();
    // The first and the last vertex of the open subpath.
    let mut ends: Option<(usize, usize)> = None;
    for primitive in list {
        let (from, to) = (vertices.get(primitive.from)?, vertices.get(primitive.to)?);
        let start = match ends {
            Some((start, last)) if last == primitive.from => start,
            _ => {
                path.move_to(from.at);
                primitive.from
            }
        };
        let handles = (primitive.curve, from.leaving, to.arriving);
        if let (false, ..) | (true, None, None) = handles {
            path.line_to(to.at);
        } else {
            let (_, leaving, arriving) = handles;
            path.curve_to(leaving.unwrap_or(from.at), arriving.unwrap_or(to.at), to.at);
        }
        ends = if primitive.to == start {
            path.close_path();
            None
        } else {
            Some((start, primitive.to))
        };
    }
    Some(path)
}

/// Points, primitives and pictures that several shapes use: only one of them
/// carries the data, and the others name it.
#[derive(Default)]
struct Shared {
    vertices: HashMap<String, Option<Rc<Vec<Vertex>>>>,
    primitives: HashMap<String, Option<Rc<Primitives>>>,
    pictures: HashMap<(String, String), Option<RasterAssetRef>>,
    pixels: usize,
}
fn picture_key(shape: &Node) -> (String, String) {
    let text = |name| shape.get(name).unwrap_or("").to_owned();
    (text("File"), text("SourceHash"))
}
impl Shared {
    fn collect(&mut self, node: &Node, notes: &mut ImportWarnings) {
        if node.get("Type") == Some("Path") {
            if let (Some(id), Some(list)) = (node.get("VertID"), node.child("VertList")) {
                (self.vertices.entry(id.to_owned()))
                    .or_insert_with(|| vertices(&list.text).map(Rc::new));
            }
            if let (Some(id), Some(list)) = (node.get("PrimID"), node.child("PrimList")) {
                (self.primitives.entry(id.to_owned()))
                    .or_insert_with(|| primitives(&list.text).map(Rc::new));
            }
        }
        if node.get("Type") == Some("Bitmap")
            && let Some(data) = node.get("Data").filter(|data| !data.is_empty())
        {
            let key = picture_key(node);
            if !self.pictures.contains_key(&key) {
                let picture = self.picture(data, notes);
                self.pictures.insert(key, picture);
            }
        }
        for child in &node.children {
            self.collect(child, notes);
        }
    }
    fn picture(&mut self, data: &str, notes: &mut ImportWarnings) -> Option<RasterAssetRef> {
        if self.pictures.len() >= raster::MAX_ASSETS || self.pixels > raster::MAX_PIXELS {
            notes
                .note_once("The file holds too many or too large images: only the first were kept");
            return None;
        }
        let data: String = data.split_ascii_whitespace().collect();
        let bytes = (base64::engine::general_purpose::STANDARD.decode(data)).ok()?;
        let png = raster::canonical_import_png(&bytes).ok()?;
        let asset = RasterAssetRef::new(raster::decode_png(&png).ok()?);
        self.pixels += asset.info.pixel_width as usize * asset.info.pixel_height as usize;
        Some(asset)
    }
    fn path(&self, node: &Node, limit: usize) -> Option<BezPath> {
        let own = |list: &str| node.child(list).map(|list| list.text.as_str());
        let vertices = match (own("VertList"), node.get("VertID")) {
            (Some(text), _) => Rc::new(vertices(text)?),
            (None, Some(id)) => self.vertices.get(id)?.clone()?,
            (None, None) => Rc::new(old_vertices(node)?),
        };
        let primitives = match (own("PrimList"), node.get("PrimID")) {
            (Some(text), _) => Rc::new(primitives(text)?),
            (None, Some(id)) => self.primitives.get(id)?.clone()?,
            (None, None) => Rc::new(old_primitives(node)?),
        };
        build_path(&vertices, &primitives, limit)
    }
}

/// An object of the drawing before it has its place on the bed.
struct Piece {
    shape: Shape,
    /// Part of an earlier piece, so not an object of its own.
    joined: bool,
    /// The number of its cut setting, among those of its kind.
    setting: u32,
}
/// A group's members, as positions among the pieces or the groups.
#[derive(Clone, Copy)]
enum Member {
    Piece(usize),
    Group(usize),
}

struct Import {
    shared: Shared,
    pieces: Vec<Piece>,
    /// A group comes after the groups inside it.
    groups: Vec<Vec<Member>>,
    segments: usize,
    /// Text the file has no outlines for.
    bare_texts: Vec<String>,
    notes: ImportWarnings,
}

const DAMAGED: &str = "Objects with missing, damaged or too detailed geometry were skipped";

impl Import {
    fn walk(&mut self, nodes: &[Node], parent: Affine, depth: usize) -> Vec<Member> {
        let mut members = Vec::new();
        for node in nodes.iter().filter(|node| node.name == "Shape") {
            let Some(place) = transform(node).map(|own| parent * own) else {
                self.notes.note(DAMAGED);
                continue;
            };
            let kind = node.get("Type").unwrap_or("");
            if kind == "Group" {
                let children = node.child("Children").map_or(&[][..], |c| &c.children);
                let inside = self.walk(children, place, depth + 1);
                if inside.is_empty() {
                    continue;
                }
                if depth >= MAX_GROUP_DEPTH || self.groups.len() == MAX_GROUPS {
                    self.notes.note_once("Groups past the limit were opened up");
                    members.extend(inside);
                    continue;
                }
                self.groups.push(inside);
                members.push(Member::Group(self.groups.len() - 1));
                continue;
            }
            if self.pieces.len() == MAX_SHAPES {
                (self.notes).note_once("Objects past the 100,000 object limit were skipped");
                break;
            }
            if kind == "Text" && node.child("BackupPath").is_none() {
                let text: String = node.get("Str").unwrap_or("").chars().take(40).collect();
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                self.bare_texts.push(format!("\"{text}\""));
                continue;
            }
            match self.shape(kind, node, place) {
                Ok(shape) => {
                    let setting = node.get("CutIndex").and_then(|index| index.parse().ok());
                    self.pieces.push(Piece {
                        shape,
                        setting: setting.unwrap_or(0),
                        joined: false,
                    });
                    members.push(Member::Piece(self.pieces.len() - 1));
                }
                Err(note) => self.notes.note(note),
            }
        }
        members
    }

    fn shape(&mut self, kind: &str, node: &Node, place: Affine) -> Result<Shape, String> {
        let damaged = || DAMAGED.to_owned();
        let size = |name: &str| node.number(name).filter(|v| *v > 0.).ok_or_else(damaged);
        let placed = |place: Affine| CurveTransform::from_affine(place).map_err(|_| damaged());
        match kind {
            // Centred on its own origin.
            "Rect" => {
                let (width, height) = (size("W")?, size("H")?);
                let corner = node.number("Cr").unwrap_or(0.);
                Ok(Shape::Rectangle {
                    id: 0,
                    reflection: Default::default(),
                    corners: RectangleCorners {
                        radius: corner.abs().min(width.min(height) / 2.).min(150.),
                        style: if corner < 0. {
                            CornerStyle::InvertedRound
                        } else {
                            CornerStyle::Round
                        },
                        ..Default::default()
                    },
                    x: 0.,
                    y: 0.,
                    width,
                    height,
                    transform: placed(place * Affine::translate((-width / 2., -height / 2.)))?,
                })
            }
            "Ellipse" => Ok(Shape::Ellipse {
                id: 0,
                radius_x: size("Rx")?,
                radius_y: size("Ry")?,
                transform: placed(place)?,
            }),
            "Path" => self.outline(node, place),
            // Only seen with six corners, the first on the right.
            "Polygon" => {
                let (radius_x, radius_y) = (size("Rx")?, size("Ry")?);
                let corners = (node.number("N").map(f64::round))
                    .filter(|n| (3.0..=360.).contains(n))
                    .ok_or(DAMAGED)?;
                if corners != 6. {
                    (self.notes)
                        .note("Polygons may be turned differently from LightBurn: check them");
                }
                let corner = |n: usize| {
                    let (sin, cos) = (n as f64 / corners * std::f64::consts::TAU).sin_cos();
                    Point::new(radius_x * cos, radius_y * sin)
                };
                let mut path = BezPath::new();
                path.move_to(corner(0));
                for n in 1..corners as usize {
                    path.line_to(corner(n));
                }
                path.line_to(corner(0));
                path.close_path();
                drawn(place * path)
            }
            "Text" => {
                // The backup's own place repeats the text's.
                let backup = node.child("BackupPath").ok_or(DAMAGED)?;
                let outline = self.outline(backup, place)?;
                (self.notes).note_once("Text was imported as outlines, which can't be retyped");
                Ok(outline)
            }
            "Bitmap" => self.picture(node, place),
            _ => {
                let kind: String = kind.chars().take(40).collect();
                Err(format!(
                    "LightBurn {kind} objects aren't supported and were skipped"
                ))
            }
        }
    }

    fn outline(&mut self, node: &Node, place: Affine) -> Result<Shape, String> {
        let limit = MAX_OUTLINE_SEGMENTS.min(MAX_SEGMENTS - self.segments);
        let mut path = self.shared.path(node, limit).ok_or(DAMAGED)?;
        self.segments += path.segments().count().min(limit);
        path.apply_affine(place);
        drawn(path)
    }

    /// The picture fills a W by H box around its origin, its first row at the
    /// lowest y.
    fn picture(&mut self, node: &Node, place: Affine) -> Result<Shape, String> {
        let asset = (self.shared.pictures.get(&picture_key(node)).cloned())
            .flatten()
            .ok_or("Images that are missing from the file or can't be read were skipped")?;
        let (Some(width), Some(height)) = (node.number("W"), node.number("H")) else {
            return Err(DAMAGED.into());
        };
        let pixel = (
            width / f64::from(asset.info.pixel_width),
            height / f64::from(asset.info.pixel_height),
        );
        let local = Affine::translate((-width / 2., -height / 2.))
            * Affine::scale_non_uniform(pixel.0, pixel.1);
        let changed = |name: &str, plain: f64| node.number(name).is_some_and(|v| v != plain);
        if changed("Gamma", 1.)
            || (["Contrast", "Brightness", "EnhanceAmount"].iter()).any(|name| changed(name, 0.))
        {
            (self.notes).note("LightBurn's image adjustments were not imported");
        }
        if node.get("MaskID").is_some_and(|mask| mask != "-1") {
            self.notes.note("Image masks were not imported");
        }
        Ok(Shape::Bitmap {
            id: 0,
            asset,
            transform: CurveTransform::from_affine(place * local).map_err(|_| DAMAGED)?,
            engrave: EngraveSettings::default(),
        })
    }

    /// LightBurn fills all shapes of a layer together, bare where an even
    /// number of them overlap; here each object is filled on its own. So
    /// shapes that lie over each other on a Fill layer become one.
    fn join_fills(&mut self, layers: &Layers) {
        const JOINED: &str =
            "Engraved shapes lying over each other were joined, as LightBurn fills them together";
        const APART: &str = "Some engraved shapes that lie over each other couldn't be joined: LightBurn leaves their overlap bare, here each is engraved in full";
        let mut fills: HashMap<u32, Vec<Fill>> = HashMap::new();
        for (index, piece) in self.pieces.iter().enumerate() {
            let setting = layers.vector.get(&piece.setting);
            if operation(piece.setting, setting) == VectorOperation::Fill
                && !setting.is_some_and(|setting| setting.fill_alone)
                && let Ok(path) = world_path(&piece.shape)
            {
                let bounds = path.bounding_box();
                (fills.entry(piece.setting).or_default()).push(Fill {
                    index,
                    path,
                    bounds,
                });
            }
        }
        for (_, mut fills) in fills {
            if fills.len() > MAX_JOINED {
                self.notes.note_once(APART);
                continue;
            }
            fills.sort_by(|a, b| a.bounds.x0.total_cmp(&b.bounds.x0));
            // Each points to an earlier one of its heap, or to itself.
            let mut heap: Vec<usize> = (0..fills.len()).collect();
            fn top(heap: &[usize], mut at: usize) -> usize {
                while heap[at] != at {
                    at = heap[at];
                }
                at
            }
            for a in 0..fills.len() {
                for b in a + 1..fills.len() {
                    if fills[b].bounds.x0 >= fills[a].bounds.x1 {
                        break;
                    }
                    if fills[a].bounds.y0 < fills[b].bounds.y1
                        && fills[b].bounds.y0 < fills[a].bounds.y1
                    {
                        let (a, b) = (top(&heap, a), top(&heap, b));
                        heap[a.max(b)] = a.min(b);
                    }
                }
            }
            let mut heaps: HashMap<usize, Vec<&Fill>> = HashMap::new();
            for (at, fill) in fills.iter().enumerate() {
                heaps.entry(top(&heap, at)).or_default().push(fill);
            }
            for members in heaps.into_values().filter(|members| members.len() > 1) {
                let paths: Vec<&BezPath> = members.iter().map(|fill| &fill.path).collect();
                let segments: usize = paths.iter().map(|path| path.elements().len()).sum();
                let joined = (segments <= MAX_OUTLINE_SEGMENTS)
                    .then(|| even_odd(&paths))
                    .flatten();
                let Some(outline) = joined else {
                    self.notes.note_once(APART);
                    continue;
                };
                self.notes.note_once(JOINED);
                let first = members.iter().map(|fill| fill.index).min();
                for fill in &members {
                    self.pieces[fill.index].joined = Some(fill.index) != first;
                }
                if let Some(first) = first {
                    self.pieces[first].shape = Shape::Outline {
                        id: 0,
                        outline,
                        transform: CurveTransform::default(),
                    };
                }
            }
        }
    }

    /// Centres the drawing on the bed and puts it on its layers.
    fn document(&mut self, layers: &Layers) -> Result<Document, DesignError> {
        self.join_fills(layers);
        if !self.bare_texts.is_empty() {
            self.notes.note(format!(
                "Text without outlines in the file was skipped: {}. Convert it to paths in LightBurn and save again",
                named(&self.bare_texts)
            ));
        }
        let used: HashSet<u32> = (self.pieces.iter())
            .filter(|piece| !matches!(piece.shape, Shape::Bitmap { .. }))
            .map(|piece| piece.setting)
            .collect();
        // In LightBurn's order; settings the file leaves out come last.
        let mut order: Vec<u32> = used.into_iter().collect();
        order.sort_by_key(|index| {
            let priority = (layers.vector.get(index)).and_then(|setting| setting.priority);
            (priority.is_none(), priority, *index)
        });
        let colours: Vec<u32> = order.iter().map(|index| colour(*index)).collect();
        let (map, overflow) = layers_for_colours(&colours, &HashSet::new());
        if overflow {
            (self.notes)
                .note("The file has more colours than there are layers, so some share a layer");
        }
        let layer_of = |index: u32| map.get(&colour(index)).copied().unwrap_or(DEFAULT_LAYER);

        // Guides, often larger than the bed, only count without artwork.
        let guide = |piece: &Piece| {
            !matches!(piece.shape, Shape::Bitmap { .. })
                && operation(piece.setting, layers.vector.get(&piece.setting))
                    == VectorOperation::Info
        };
        let only_guides = self.pieces.iter().all(guide);
        let (left, top, right, bottom) = (self.pieces.iter())
            .filter(|piece| only_guides || !guide(piece))
            .map(|piece| piece.shape.bounds())
            .fold(
                (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
                |(left, top, right, bottom), (x, y, w, h)| {
                    (left.min(x), top.min(y), right.max(x + w), bottom.max(y + h))
                },
            );
        let (width, height) = (right - left, bottom - top);
        if !self.pieces.is_empty() {
            self.notes.note(if width > PAGE_W || height > PAGE_H {
                format!(
                    "The drawing is {width:.0} × {height:.0} mm, larger than the bed: its middle is on the middle of the bed"
                )
            } else {
                "The drawing was centred on the bed".into()
            });
        }
        let shift = ((PAGE_W - left - right) / 2., (PAGE_H - top - bottom) / 2.);

        let mut document = Document::default();
        let mut ids = vec![None; self.pieces.len()];
        let mut off = Vec::new();
        let mut pictures: Vec<String> = Vec::new();
        for (index, piece) in self.pieces.drain(..).enumerate() {
            if piece.joined {
                continue;
            }
            let id = document.shapes.len() as u64 + 1;
            let mut shape = piece.shape;
            shape.set_id(id);
            let transform = shape.transform_mut();
            transform.translate_x += shift.0;
            transform.translate_y += shift.1;
            let picture = matches!(shape, Shape::Bitmap { .. });
            let settings = if picture {
                &layers.image
            } else {
                &layers.vector
            };
            let setting = settings.get(&piece.setting);
            let mut trial = Document::default();
            if let (Shape::Bitmap { engrave, .. }, Some(setting)) = (&mut shape, setting) {
                engrave.adjust.invert = setting.negative;
            }
            trial.shapes.push(shape);
            if !picture {
                let mut binding = VectorAssignment::defaults(id);
                binding.layer = layer_of(piece.setting);
                binding.active_operation = operation(piece.setting, setting);
                trial.processing_settings.push(binding);
            }
            if trial.validate().is_err() {
                (self.notes).note(
                    "Objects off the bed or with geometry Lasercraft can't draw were skipped",
                );
                continue;
            }
            document.shapes.append(&mut trial.shapes);
            (document.processing_settings).append(&mut trial.processing_settings);
            ids[index] = Some(id);
            if setting.is_some_and(|setting| setting.hidden) {
                document.hidden_shape_ids.push(id);
            }
            if picture && let Some(setting) = setting {
                if !pictures.contains(&setting.title) {
                    pictures.push(setting.title.clone());
                }
                if !setting.output {
                    off.push(id);
                }
            }
        }
        if !off.is_empty() {
            document.output_scopes.push(OutputScopeState {
                scope: OutputScope::PRIMARY,
                disabled_shape_ids: off,
            });
        }
        document.groups = groups(&self.groups, &ids);

        document.list_layers();
        let rank = |layer: u8| order.iter().position(|index| layer_of(*index) == layer);
        document.layers.sort_by_key(|entry| rank(entry.layer));
        for entry in &mut document.layers {
            if let Some(setting) = rank(entry.layer).and_then(|at| layers.vector.get(&order[at])) {
                entry.name = normalize_layer_name(&setting.title).ok().flatten();
                entry.output = setting.output;
            }
        }
        if !pictures.is_empty() {
            self.notes.note(format!(
                "LightBurn's settings for images were not applied: {}",
                named(&pictures)
            ));
        }
        if document.layers.iter().any(|entry| entry.name.is_some()) {
            self.notes.note_once(
                "LightBurn's power and speed are only shown in the layer names: choose settings for this laser before processing",
            );
        }
        (document.validate())
            .map_err(|error| DesignError::Project(ProjectError::Document(error)))?;
        Ok(document)
    }
}

fn transform(node: &Node) -> Option<Affine> {
    let Some(form) = node.child("XForm") else {
        return Some(Affine::IDENTITY);
    };
    let values: Option<Vec<f64>> = form.text.split_whitespace().map(number).collect();
    Some(Affine::new(values?.try_into().ok()?))
}

/// The groups that still have members, numbered from 1.
fn groups(groups: &[Vec<Member>], ids: &[Option<u64>]) -> Vec<ShapeGroup> {
    let mut kept: Vec<ShapeGroup> = Vec::new();
    let mut numbers: Vec<Option<u64>> = Vec::with_capacity(groups.len());
    for members in groups {
        let members: Vec<GroupMember> = (members.iter())
            .filter_map(|member| match *member {
                Member::Piece(piece) => ids[piece].map(|id| GroupMember::Shape { id }),
                Member::Group(group) => numbers[group].map(|id| GroupMember::Group { id }),
            })
            .collect();
        numbers.push(if members.is_empty() {
            None
        } else {
            let id = kept.len() as u64 + 1;
            kept.push(ShapeGroup { id, members });
            Some(id)
        });
    }
    kept
}

/// What a file says about one of its layers.
struct Setting {
    /// Its name with LightBurn's power, speed and passes.
    title: String,
    kind: String,
    priority: Option<i64>,
    output: bool,
    hidden: bool,
    negative: bool,
    /// Each shape is filled on its own, not with the rest of the layer.
    fill_alone: bool,
}
/// Cut settings by number; pictures have their own set.
struct Layers {
    vector: HashMap<u32, Setting>,
    image: HashMap<u32, Setting>,
}
impl Layers {
    fn read(root: &Node, notes: &mut ImportWarnings) -> Self {
        let mut layers = Self {
            vector: HashMap::new(),
            image: HashMap::new(),
        };
        for node in &root.children {
            let settings = match node.name.as_str() {
                "CutSetting" => &mut layers.vector,
                "CutSetting_Img" => &mut layers.image,
                _ => continue,
            };
            let Some(index) = node.setting("index").and_then(|i| i.parse::<u32>().ok()) else {
                continue;
            };
            let kind = node.get("type").unwrap_or("").to_owned();
            let on = |name: &str| node.setting_number(name).is_some_and(|v| v != 0.);
            if node.child("SubLayer").is_some() || kind == "Scan+Cut" {
                notes.note("LightBurn layers with several operations kept only the first");
            }
            if (["kerf", "leadIn", "leadOut", "tabsEnabled", "perforate"].iter())
                .any(|name| on(name))
            {
                notes.note(
                    "Kerf, lead-ins, tabs and perforation of LightBurn layers were not imported",
                );
            }
            let setting = Setting {
                title: title(node, index),
                kind,
                priority: node.setting_number("priority").map(|v| v as i64),
                output: node.setting_number("doOutput") != Some(0.),
                hidden: on("hide"),
                negative: on("negative"),
                fill_alone: node.setting("scanOpt") == Some("individual"),
            };
            settings.insert(index, setting);
        }
        layers
    }
}

/// `Outline (LightBurn: 35 %, 20 mm/s, 2 passes)`, short enough for a layer.
fn title(node: &Node, index: u32) -> String {
    let mut values = Vec::new();
    let round = |value: f64| (value * 100.).round() / 100.;
    if let Some(power) = node.setting_number("maxPower") {
        values.push(format!("{} %", round(power)));
    }
    if let Some(speed) = node.setting_number("speed") {
        values.push(format!("{} mm/s", round(speed)));
    }
    if let Some(passes) = node.setting_number("numPasses").filter(|v| *v > 1.) {
        values.push(format!("{} passes", round(passes)));
    }
    let tool = TOOL_LAYERS.iter().position(|tool| *tool == index);
    let name: String = (node.setting("name").unwrap_or("").chars())
        .filter(|c| !c.is_control())
        .collect();
    let name = match (name.trim(), tool) {
        ("", Some(tool)) => format!("T{}", tool + 1),
        ("", None) => format!("C{index:02}"),
        (name, _) => name.to_owned(),
    };
    let suffix = if values.is_empty() || tool.is_some() {
        String::new()
    } else {
        format!(" (LightBurn: {})", values.join(", "))
    };
    let room = MAX_LAYER_NAME_CHARS.saturating_sub(suffix.chars().count());
    let name: String = name.chars().take(room).collect();
    format!("{}{suffix}", name.trim_end())
}

/// Fill layers engrave. A line may be a cut or a light score, so it starts as
/// a Score. Tool layers never reach the laser.
fn operation(index: u32, setting: Option<&Setting>) -> VectorOperation {
    let kind = setting.map_or("", |setting| setting.kind.as_str());
    if kind == "Tool" || TOOL_LAYERS.contains(&index) {
        VectorOperation::Info
    } else if kind.starts_with("Scan") || kind == "Offset" {
        VectorOperation::Fill
    } else {
        VectorOperation::Score
    }
}

/// LightBurn's palette: a layer's colour comes from its number.
fn colour(index: u32) -> u32 {
    const PALETTE: [u32; 32] = [
        0x000000, 0x0000ff, 0xff0000, 0x00e000, 0xd0d000, 0xff8000, 0x00e0e0, 0xff00ff, 0xb4b4b4,
        0x0000a0, 0xa00000, 0x00a000, 0xa0a000, 0xc08000, 0x00a0ff, 0xa000a0, 0x808080, 0x7d87b9,
        0xbb7784, 0x4a6fe3, 0xd33f6a, 0x8cd78c, 0xf0b98d, 0xf6c4e1, 0xfa9ed4, 0x500a78, 0xb45a00,
        0x004754, 0x86fa88, 0xffdb66, 0xf36926, 0x0c96d9,
    ];
    PALETTE.get(index as usize).copied().unwrap_or(0)
}

/// The first few names, and how many more there are.
fn named(names: &[String]) -> String {
    let mut text = names[..names.len().min(MAX_NAMED)].join(", ");
    if names.len() > MAX_NAMED {
        text.push_str(&format!(" and {} more", names.len() - MAX_NAMED));
    }
    text
}

/// A closed shape on a Fill layer.
struct Fill {
    index: usize,
    path: BezPath,
    bounds: Rect,
}

/// The object for a path placed on the drawing.
fn drawn(path: BezPath) -> Result<Shape, String> {
    let contours = path_contours(&path).map_err(|_| DAMAGED)?;
    let outline = match &contours[..] {
        [contour] if contour.closed => {
            let geometry = contour.canonical_source_geometry();
            return Ok(Shape::CurvePath {
                id: 0,
                geometry,
                transform: CurveTransform::default(),
            });
        }
        // Contours inside others are holes, whichever way the file draws them.
        [_, _, ..] if contours.iter().all(|contour| contour.closed) => even_odd(&[&path]),
        _ => None,
    };
    let outline = outline.unwrap_or(CompoundOutline { contours });
    outline.validate().map_err(|_| DAMAGED)?;
    Ok(Shape::Outline {
        id: 0,
        outline,
        transform: CurveTransform::default(),
    })
}

/// The contours of closed paths as one outline that is bare where an even
/// number of them overlap. Only their direction changes: outlines fill where
/// the directions don't cancel out, so each contour runs against the one it is
/// in. `None` when contours cross, or when there is too much to compare.
fn even_odd(paths: &[&BezPath]) -> Option<CompoundOutline> {
    const SAMPLES: usize = 8;
    let mut parts: Vec<BezPath> = Vec::new();
    for element in paths.iter().flat_map(|path| path.elements()) {
        if matches!(element, PathEl::MoveTo(_)) {
            parts.push(BezPath::new());
        }
        parts.last_mut()?.push(*element);
    }
    let boxes: Vec<Rect> = parts.iter().map(|part| part.bounding_box()).collect();
    let mut work = 0;
    let mut contours = Vec::new();
    for (a, part) in parts.iter().enumerate() {
        let corners: Vec<Point> = part.segments().map(|segment| segment.start()).collect();
        let step = corners.len().div_ceil(SAMPLES).max(1);
        let mut depth = 0;
        for (b, other) in parts.iter().enumerate() {
            if a == b || !boxes[a].overlaps(boxes[b]) {
                continue;
            }
            work += other.elements().len() * SAMPLES;
            if work > MAX_NESTING_WORK {
                return None;
            }
            let mut inside = (corners.iter().step_by(step)).map(|at| other.winding(*at) % 2 != 0);
            let first = inside.next()?;
            if inside.any(|next| next != first) {
                return None;
            }
            depth += usize::from(first);
        }
        let forward = part.area() >= 0.;
        contours.extend(if forward == (depth % 2 == 0) {
            path_contours(part).ok()?
        } else {
            path_contours(&part.reverse_subpaths()).ok()?
        });
    }
    let outline = CompoundOutline { contours };
    outline.validate().ok()?;
    Some(outline)
}
