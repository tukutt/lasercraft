//! Open xTool Studio `.xs` projects: each canvas becomes a sheet and each display object
//! the nearest Lasercraft shape, with its Score, Engrave or Cut power, speed and passes.
//! Anything else is skipped and named in the returned notes. The format is described in
//! `lasercraft-research:notes/docs/research/studio-ui/project-format-2026-12.md`.
use crate::{
    compound::CompoundOutline,
    corners::RectangleCorners,
    curves::CurveTransform,
    design::{Design, DesignError, DesignSheet, MAX_SHEETS},
    hand_tabs::{self, TabAnchor},
    layers::{DEFAULT_LAYER, layers_for_colours, normalize_layer_name},
    material_context::{ProfileOrigin, VectorAssignment, VectorOperation},
    model::{
        Document, DocumentError, GroupMember, MAX_SHAPES, Point, Shape, ShapeGroup, TabPlacement,
        normalize_project_name,
    },
    output::{OutputScope, OutputScopeState},
    project::{MAX_PROJECT_BYTES, ProjectError},
    raster::{self, BitmapMode, EngraveSettings, ImageEffect, RasterAssetRef},
    svg_import::ImportWarnings,
    text::{FontRef, FontRegistry, SavedOutline, TextSpec},
    xs_machine::OtherMachine,
};
use kurbo::{Affine, BezPath};
use serde_json::{Map, Value};
use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read};

/// An opened Studio project and plain-language notes on what was skipped.
pub struct XsImport {
    pub design: Design,
    pub notes: Vec<String>,
    /// Set when the project was saved for a machine other than the M1 Ultra.
    pub machine: Option<OtherMachine>,
}

/// Settings keys that map onto Lasercraft's, or that only name the laser and head.
const MAPPED: [&str; 37] = [
    "power",
    "speed",
    "repeat",
    "density",
    "bitmapMode",
    "laser",
    "processHead",
    "enableKerf",
    "kerfDistance",
    "enableOverCut",
    "overCutDistance",
    "enableBreakPoint",
    "breakPointGenMode",
    "breakPointMode",
    "breakPointCount",
    "breakPointDistance",
    "breakPointSize",
    "breakPointPower",
    "cuttingDrop",
    "sinkingMethod",
    "cuttingDropValue",
    "firstCuttingDropValue",
    "descentIntervalDescent",
    "descentPerStep",
    "defocus",
    "defocus_distance",
    "bitmapScanMode",
    "scanAngle",
    "angleType",
    "crossAngle",
    "ramp",
    "ramp_length",
    "ramp_min_power",
    "ramp_outer_edge",
    "fill_type",
    "offset_fill_direction",
    "processingType",
];

pub fn import_xs(bytes: &[u8], fonts: &FontRegistry) -> Result<XsImport, DesignError> {
    if bytes.len() > MAX_PROJECT_BYTES {
        return Err(DesignError::ResourceLimit);
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| DesignError::Invalid)?;
    let mut files = HashMap::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|_| DesignError::Invalid)?;
        let name = entry.name().map_err(|_| DesignError::Invalid)?.into_owned();
        let mut bytes = Vec::new();
        entry
            .take(MAX_PROJECT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| DesignError::Invalid)?;
        total += bytes.len() as u64;
        if total > MAX_PROJECT_BYTES as u64 {
            return Err(DesignError::ResourceLimit);
        }
        files.insert(name, bytes);
    }
    // `None` when the file is missing or damaged, told apart from present
    // but empty values.
    let json = |name: &str| -> Option<Value> {
        files.get(name).and_then(|b| serde_json::from_slice(b).ok())
    };
    let project = json("project.json").unwrap_or_default();
    let canvases = project["modules"]["canvases"]
        .as_array()
        .filter(|c| !c.is_empty())
        .ok_or(DesignError::Invalid)?
        .clone();
    let profiles = json("profiles.json").unwrap_or_default()["profiles"].clone();
    let device = project["activeDeviceId"]
        .as_str()
        .or_else(|| project["modules"]["devices"][0].as_str())
        .and_then(|id| json(&format!("devices/device-{id}.json")));
    let resources = Resources {
        files: &files,
        vectors: shared_paths(&files),
        fonts,
        segments_left: Cell::new(Some(MAX_SEGMENTS)),
    };
    let mut machine = device.as_ref().and_then(OtherMachine::read);
    let mut notes = ImportWarnings::default();
    let mut read = Vec::new();
    for canvas_id in canvases.iter().filter_map(Value::as_str) {
        if read.len() == MAX_SHEETS {
            notes.note("Canvases past the sheet limit were skipped");
            break;
        }
        let canvas = json(&format!("canvases/{canvas_id}.json"));
        let mut complete = canvas.is_some();
        let canvas = canvas.unwrap_or_default();
        let mut displays = Vec::new();
        let chunks = canvas["chunkLayout"]["chunkIndexes"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![0.into()]);
        for chunk in chunks.iter().filter_map(Value::as_u64) {
            match json(&format!("canvases/{canvas_id}/displays-{chunk}.json"))
                .and_then(|chunk| chunk["displays"].as_array().cloned())
            {
                Some(chunk) => displays.extend(chunk),
                None => complete = false,
            }
        }
        displays.sort_by(|a, b| num(a, "zOrder").total_cmp(&num(b, "zOrder")));
        read.push((canvas_id, canvas, complete, displays));
    }
    // A colour is the same layer on every sheet.
    let colours: Vec<u32> = read
        .iter()
        .flat_map(|(_, _, _, displays)| displays)
        .filter(|display| display["type"] != "BITMAP")
        .filter_map(|display| layer_colour(display["layerTag"].as_str()?))
        .collect();
    let (layers, overflow) = layers_for_colours(&colours, &HashSet::new());
    if overflow {
        notes.note(
            "The Studio project has more colours than there are layers, so some share a layer",
        );
    }
    let mut sheets = Vec::new();
    let mut active_sheet_id = 1;
    for (canvas_id, canvas, complete, displays) in read {
        // Without the device record the canvas's Output and settings are
        // unknown: import its objects with Output off rather than guess.
        let mode = device
            .as_ref()
            .map(|device| &device["processing"][canvas_id]["modes"]["LASER_PLANE"])
            .filter(|mode| mode.is_object());
        let id = sheets.len() as u64 + 1;
        let title = canvas["title"]
            .as_str()
            .unwrap_or("")
            .replace("{panel}", "Canvas");
        let name = crate::design::normalize_sheet_name(&title)
            .ok()
            .filter(|name| {
                !sheets
                    .iter()
                    .any(|s: &DesignSheet| s.name.eq_ignore_ascii_case(name))
            })
            .unwrap_or_else(|| format!("Sheet {id}"));
        let context = Context {
            name: &name,
            mode,
            profiles: &profiles,
            layers: &layers,
            resources: &resources,
        };
        let mut document = canvas_document(&displays, &context, machine.as_mut(), &mut notes)?;
        // Studio lists the highest order first and, when it processes by layer,
        // runs the list from the top. Otherwise it cuts after everything else.
        // A layer burns its scores before its cuts, so one that only cuts
        // comes after those that do both.
        let by_layer = mode.is_some_and(processes_by_layer);
        let on_layers = |cut: bool| -> HashSet<u8> {
            (document.processing_settings.iter())
                .filter(|binding| (binding.active_operation == VectorOperation::Cut) == cut)
                .map(|binding| binding.layer)
                .collect()
        };
        let (cutting, other) = (on_layers(true), on_layers(false));
        let cuts = |layer: u8| match cutting.contains(&layer) && !by_layer {
            false => 0,
            true if other.contains(&layer) => 1,
            true => 2,
        };
        document.layers.sort_by_key(|entry| {
            let order = canvas["layerData"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(tag, _)| {
                    layer_colour(tag).and_then(|colour| layers.get(&colour)) == Some(&entry.layer)
                })
                .filter_map(|(_, data)| data["order"].as_u64())
                .max();
            (cuts(entry.layer), std::cmp::Reverse(order))
        });
        // Its own order is kept by hand when it has one, otherwise the cuts
        // wait for all other work.
        document.list_layers();
        document.set_run_order(!by_layer);
        let only = layers
            .is_empty()
            .then(|| colours.first().copied())
            .flatten();
        name_layers(&mut document, &canvas["layerData"], &layers, only);
        if project["activeCanvasId"].as_str() == Some(canvas_id) {
            active_sheet_id = id;
        }
        if !complete {
            notes.note(format!(
                "Part of sheet \"{name}\" is missing or damaged in the Studio file, so some of its objects are missing"
            ));
        }
        sheets.push(DesignSheet {
            id,
            name,
            processing_defaults: VectorAssignment::defaults(0),
            document,
        });
    }
    if sheets.is_empty() {
        return Err(DesignError::Invalid);
    }
    Ok(XsImport {
        design: Design {
            format: crate::design::DESIGN_FORMAT.to_owned(),
            version: crate::design::DESIGN_VERSION,
            name: project["projectName"]
                .as_str()
                .and_then(|name| normalize_project_name(name).ok()),
            active_sheet_id,
            sheets,
        },
        notes: notes.messages(),
        machine,
    })
}

fn num(value: &Value, key: &str) -> f64 {
    value[key].as_f64().unwrap_or(0.0)
}

fn affine(value: &Value) -> Affine {
    match value["transform"]
        .as_array()
        .map(|t| t.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
    {
        Some(Some(t)) if t.len() == 6 => Affine::new([t[0], t[1], t[2], t[3], t[4], t[5]]),
        _ => Affine::IDENTITY,
    }
}

/// Whether Studio runs the canvas layer by layer. Older files say so in
/// `processPath`.
fn processes_by_layer(mode: &Value) -> bool {
    let data = &mode["data"];
    match data["pathPlanning"].as_str() {
        Some("custom") => data["isProcessByLayer"] == true,
        Some("auto") => false,
        _ => data["processPath"] == "layer",
    }
}

/// Gives the layers the names set in Studio. Its own colour names, written
/// like `{Black}`, are not names. A project's `only` colour is on the default
/// layer; colours that share a layer keep the name of the topmost.
fn name_layers(
    document: &mut Document,
    layer_data: &Value,
    layers: &HashMap<u32, u8>,
    only: Option<u32>,
) {
    let mut names: Vec<_> = layer_data
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(tag, data)| {
            let name = data["name"].as_str()?;
            if name.starts_with('{') && name.ends_with('}') {
                return None;
            }
            let name = normalize_layer_name(name).ok().flatten()?;
            let colour = layer_colour(tag)?;
            let layer = match layers.get(&colour) {
                Some(layer) => *layer,
                None if only == Some(colour) => DEFAULT_LAYER,
                None => return None,
            };
            Some((data["order"].as_u64(), layer, name))
        })
        .collect();
    if names.is_empty() {
        return;
    }
    names.sort();
    document.list_layers();
    for (_, layer, name) in names {
        if let Some(entry) = document
            .layers
            .iter_mut()
            .find(|entry| entry.layer == layer)
        {
            entry.name = Some(name);
        }
    }
}

/// The colour in a Studio layer tag, such as `#fe0002`.
fn layer_colour(tag: &str) -> Option<u32> {
    let hex = tag.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    u32::from_str_radix(hex, 16).ok()
}

/// Lines and curves read from path data in one project, each time it is used:
/// many objects can name the same shared path.
const MAX_SEGMENTS: usize = 1 << 22;
/// Path data of one object or letter. An outline that can be drawn takes less.
const MAX_PATH_BYTES: usize = 8 * 1024 * 1024;
/// Far off any bed, in millimetres. The larger an arc, the more curves it takes.
const MAX_COORDINATE: f64 = 1e9;

/// Path data that newer Studio files keep outside the displays, by its SHA-256.
type SharedPaths = HashMap<String, SharedPath>;

struct SharedPath {
    data: String,
    /// Counted at its first use; `None` when it can't be read.
    segments: OnceCell<Option<usize>>,
}

/// What displays refer to outside themselves.
struct Resources<'a> {
    files: &'a HashMap<String, Vec<u8>>,
    vectors: SharedPaths,
    fonts: &'a FontRegistry,
    /// What is left of [`MAX_SEGMENTS`]; `None` once more was asked for.
    segments_left: Cell<Option<usize>>,
}

fn shared_paths(files: &HashMap<String, Vec<u8>>) -> SharedPaths {
    let mut paths = SharedPaths::new();
    for (name, bytes) in files {
        if !name.starts_with("vectors/svg/data-") {
            continue;
        }
        let Ok(mut chunk) = serde_json::from_slice::<Value>(bytes) else {
            continue;
        };
        let Some(entries) = chunk["entries"].as_object_mut() else {
            continue;
        };
        for (hash, path) in std::mem::take(entries) {
            // Damaged data is left out, so its object is reported as unreadable.
            if let Value::String(path) = path
                && raster::sha256(path.as_bytes()) == hash
            {
                let segments = OnceCell::new();
                paths.insert(
                    hash,
                    SharedPath {
                        data: path,
                        segments,
                    },
                );
            }
        }
    }
    paths
}

fn parse_path(data: &str) -> Option<BezPath> {
    let number = |c: char| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-');
    let huge = |text: &str| {
        text.parse::<f64>()
            .is_ok_and(|value| value.abs() > MAX_COORDINATE)
    };
    if data.len() > MAX_PATH_BYTES || data.split(|c| !number(c)).any(huge) {
        return None;
    }
    BezPath::from_svg(data).ok()
}

impl Resources<'_> {
    /// Count `segments` towards the project's limit, before they are copied.
    fn take(&self, segments: usize) -> Option<()> {
        let left = self.segments_left.get()?.checked_sub(segments);
        self.segments_left.set(left);
        left.map(|_| ())
    }
    /// A PATH display's outline in canvas millimetres. Its path data is in the
    /// display, or shared and named by hash.
    fn world_path(&self, display: &Value) -> Option<BezPath> {
        self.segments_left.get()?;
        let mut path = if let Some(data) = display["dPath"].as_str() {
            let path = parse_path(data)?;
            self.take(path.elements().len())?;
            path
        } else {
            let shared = &display["vectorRef"];
            let shared = (shared["originalField"] == "dPath")
                .then(|| self.vectors.get(shared["vectorHash"].as_str()?))??;
            let count = || parse_path(&shared.data).map(|path| path.elements().len());
            self.take((*shared.segments.get_or_init(count))?)?;
            parse_path(&shared.data)?
        };
        path.apply_affine(affine(display));
        Some(path)
    }
}

fn outline(path: &BezPath, even_odd: bool) -> Option<CompoundOutline> {
    let outline = if even_odd {
        crate::path_edit::make_compound(std::slice::from_ref(path)).ok()?
    } else {
        CompoundOutline {
            contours: crate::path_ops::path_contours(path).ok()?,
        }
    };
    outline.validate().ok()?;
    Some(outline)
}

const UNKNOWN_SETTINGS: &str = "Objects whose Studio settings are missing or damaged were imported with Output off and default settings: check them before turning Output on";

const LOST_TAB: &str = "Tabs placed by hand that are not on the outline of their object were left out. Its parts can fall or tip up during the cut";

const TOO_DETAILED: &str = "This project is too detailed to open: its shapes and letters add up to more than 4 million lines and curves. Remove repeated or very detailed objects and save it again.";

/// What a canvas is read with besides its objects.
struct Context<'a> {
    /// The sheet it becomes.
    name: &'a str,
    mode: Option<&'a Value>,
    profiles: &'a Value,
    layers: &'a HashMap<u32, u8>,
    resources: &'a Resources<'a>,
}

fn canvas_document(
    displays: &[Value],
    context: &Context,
    mut machine: Option<&mut OtherMachine>,
    notes: &mut ImportWarnings,
) -> Result<Document, DesignError> {
    let Context {
        name,
        mode,
        profiles,
        layers,
        resources,
    } = *context;
    let mut document = Document::default();
    let mut groups: HashMap<&str, ShapeGroup> = HashMap::new();
    let ignored: Vec<&str> = mode
        .and_then(|mode| mode["ignoredDisplayIds"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut disabled = Vec::new();
    // Read before any is placed: a block over the edge moves as a whole.
    let mut shapes: Vec<_> = displays
        .iter()
        .take(MAX_SHAPES + 1)
        .map(|display| shape(display, 1, resources))
        .collect();
    if resources.segments_left.get().is_none() {
        return Err(DesignError::Project(ProjectError::Document(
            DocumentError::Invalid(TOO_DETAILED.into()),
        )));
    }
    // Before the block moves: tabs are kept as places on their own object.
    let tabs: Vec<_> = (displays.iter().zip(&shapes))
        .map(|(display, shape)| saved_tabs(display, shape.as_ref().ok()?))
        .collect();
    let placed = machine.as_mut().is_some_and(|machine| {
        let before = machine.sheets.len();
        machine.place(name, shapes.iter_mut().flatten().collect());
        machine.sheets.len() > before
    });
    let mut left_out = 0;
    // The objects to look at, by adjustment.
    let mut close_images: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    let mut plain_images: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
    for ((display, shape), tabs) in displays.iter().zip(shapes).zip(tabs) {
        if document.shapes.len() == MAX_SHAPES {
            notes.note("Objects past the 100,000 object limit were skipped");
            break;
        }
        let id = document.shapes.len() as u64 + 1;
        let (settings, known) = match mode.map(|mode| {
            // Another machine's settings are listed by name and value instead.
            let mut listed = ImportWarnings::default();
            let notes = if machine.is_some() {
                &mut listed
            } else {
                &mut *notes
            };
            settings(display, mode, profiles, notes)
        }) {
            Some(Ok(settings)) => (settings, true),
            Some(Err(())) | None => (None, false),
        };
        let mut shape = match shape {
            Ok(shape) => shape,
            Err(note) => {
                notes.note(note);
                continue;
            }
        };
        shape.set_id(id);
        if let (Shape::Bitmap { engrave, .. }, Some((kind, values))) = (&mut shape, &settings)
            && kind == "BITMAP_ENGRAVING"
        {
            bitmap_settings(engrave, values, notes);
        }
        let (mut close, mut missing) = (Vec::new(), Vec::new());
        if let Shape::Bitmap {
            asset,
            transform,
            engrave,
            ..
        } = &mut shape
        {
            let scale = transform.affine().determinant().abs().sqrt();
            (close, missing) = image_adjustments(engrave, display, asset, scale);
        }
        let mut trial = Document::default();
        trial.shapes.push(shape.clone());
        trial.initialize_vector_bindings();
        if let Some(binding) = trial.processing_settings.first_mut()
            && let Some((kind, values)) = &settings
        {
            vector_settings(binding, kind, values, notes);
            if values.get("breakPointGenMode").and_then(Value::as_str) == Some("manual") {
                place_tabs(binding, tabs, notes);
            }
        }
        if let Some(binding) = trial.processing_settings.first_mut()
            && let Some(colour) = display["layerTag"].as_str().and_then(layer_colour)
            && let Some(layer) = layers.get(&colour)
        {
            binding.layer = *layer;
        }
        if trial.validate().is_err() {
            notes.note(
                "Objects outside the work area or with geometry Lasercraft can't draw were skipped",
            );
            left_out += 1;
            continue;
        }
        if let Some(machine) = &mut machine
            && let Some((_, values)) = &settings
        {
            machine.left(values, &MAPPED);
            machine.chosen(&shape, trial.processing_settings.first());
        }
        document.shapes.push(shape);
        for (names, images) in [(close, &mut close_images), (missing, &mut plain_images)] {
            for name in names {
                images.entry(name).or_default().push(id);
            }
        }
        document
            .processing_settings
            .extend(trial.processing_settings);
        if display["visible"] == Value::Bool(false) {
            document.hidden_shape_ids.push(id);
        }
        if !known {
            notes.note_once(UNKNOWN_SETTINGS);
            disabled.push(id);
        } else if display["id"].as_str().is_some_and(|d| ignored.contains(&d)) {
            disabled.push(id);
        }
        // Studio lists every group an object is in, innermost first.
        let mut member = GroupMember::Shape { id };
        for tag in display["groupTags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let existed = groups.contains_key(tag);
            let next = groups.len() as u64 + 1;
            let group = groups.entry(tag).or_insert(ShapeGroup {
                id: next,
                members: vec![],
            });
            group.members.push(member);
            if existed {
                break;
            }
            member = GroupMember::Group { id: group.id };
        }
    }
    for (adjustment, ids) in close_images {
        let images = numbers(&ids);
        notes.note(format!(
            "{adjustment}: only close to the original on sheet \"{name}\", images {images}. Look at Preview"
        ));
    }
    for (adjustment, ids) in plain_images {
        let images = numbers(&ids);
        notes.note(format!(
            "{adjustment}: not imported on sheet \"{name}\", images {images}"
        ));
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by_key(|g| g.id);
    document.groups = groups;
    if !disabled.is_empty() {
        disabled.sort_unstable();
        document.output_scopes.push(OutputScopeState {
            scope: OutputScope::PRIMARY,
            disabled_shape_ids: disabled,
        });
    }
    if !layers.is_empty() {
        document.list_layers();
    }
    if placed && let Some(sheet) = machine.and_then(|machine| machine.sheets.last_mut()) {
        sheet.left_out = left_out;
        sheet.over_edge = (document.shapes.iter())
            .filter(|shape| document.past_edge(shape, 0.))
            .count();
    }
    document
        .validate()
        .map_err(|e| DesignError::Project(ProjectError::Document(e)))?;
    Ok(document)
}

fn shape(d: &Value, id: u64, resources: &Resources) -> Result<Shape, String> {
    let kind = d["type"].as_str().unwrap_or("");
    let name = d["name"].as_str().or(d["id"].as_str()).unwrap_or("unnamed");
    let skip = |reason: &str| format!("Studio {kind} object \"{name}\" was skipped: {reason}");
    let geometry = || skip("its geometry can't be read");
    let transform = CurveTransform::from_affine(affine(d)).map_err(|_| geometry());
    let count = || {
        (d["count"].as_u64())
            .and_then(|count| u8::try_from(count).ok())
            .ok_or_else(geometry)
    };
    Ok(match kind {
        "RECT" => Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: RectangleCorners {
                radius: num(d, "radius"),
                ..Default::default()
            },
            x: 0.0,
            y: 0.0,
            width: num(d, "width"),
            height: num(d, "height"),
            transform: transform?,
        },
        // A circle in the box from the origin: `width` is its diameter times the transform's
        // x scale. Its centre comes from `transform`, because Studio's `x` and `y` are where
        // the box's origin lands, not the drawn bounds, once the circle is flipped.
        "CIRCLE" => {
            let t = affine(d);
            let radius = num(d, "width") / 2.0 / t.as_coeffs()[0].hypot(t.as_coeffs()[1]);
            Shape::Ellipse {
                id,
                radius_x: radius,
                radius_y: radius,
                transform: CurveTransform::from_affine(
                    t.with_translation((t * kurbo::Point::new(radius, radius)).to_vec2()),
                )
                .map_err(|_| geometry())?,
            }
        }
        "LINE" => Shape::Line {
            id,
            start: Point { x: 0.0, y: 0.0 },
            end_point: Point {
                x: num(&d["endPoint"], "x"),
                y: num(&d["endPoint"], "y"),
            },
            transform: transform?,
        },
        "REGULAR_POLYGON" => Shape::RegularPolygon {
            id,
            nominal_width: num(d, "oWidth"),
            nominal_height: num(d, "oHeight"),
            count: count()?,
            transform: transform?,
        },
        "STAR" => Shape::Star {
            id,
            nominal_width: num(d, "oWidth"),
            nominal_height: num(d, "oHeight"),
            count: count()?,
            inner_scale: num(d, "starInnerScale"),
            transform: transform?,
        },
        "PATH" => Shape::Outline {
            id,
            outline: (resources.world_path(d))
                .and_then(|path| outline(&path, d["fillRule"] == "evenodd"))
                .ok_or_else(geometry)?,
            transform: CurveTransform::default(),
        },
        "TEXT" => text(d, id, resources).ok_or_else(|| skip("its text outlines can't be read"))?,
        "BITMAP" => {
            let path = d["resourcePath"].as_str().unwrap_or("");
            let bytes = (resources.files.get(path))
                .ok_or_else(|| skip(&format!("its image \"{path}\" is missing")))?;
            let unreadable = || skip("its image can't be read");
            let png = raster::canonical_import_png(bytes).map_err(|_| unreadable())?;
            let asset = RasterAssetRef::new(raster::decode_png(&png).map_err(|_| unreadable())?);
            Shape::Bitmap {
                id,
                asset,
                transform: transform?,
                engrave: EngraveSettings {
                    adjust: raster::ImageAdjustments {
                        invert: d["colorInverted"] == Value::Bool(true),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            }
        }
        _ => {
            return Err(format!(
                "Studio {kind} objects aren't supported and were skipped"
            ));
        }
    })
}

/// Editable text drawn exactly as Studio laid it out: its `charJSONs` outlines become the
/// saved outline, so the text needs its font only to be edited.
fn text(d: &Value, id: u64, resources: &Resources) -> Option<Shape> {
    let style = &d["style"];
    let mut spec = TextSpec::new(
        d["text"].as_str()?,
        FontRef {
            family: style["fontFamily"].as_str()?.to_owned(),
            style: style["fontSubfamily"]
                .as_str()
                .unwrap_or("Regular")
                .to_owned(),
            postscript_name: String::new(),
            sha256: String::new(),
            face_index: 0,
        },
        num(style, "fontSize"),
    );
    spec.letter_spacing = num(style, "letterSpacing");
    spec.leading = num(style, "leading");
    spec.align = serde_json::from_value(style["align"].clone()).unwrap_or_default();
    spec.uppercase = style["isUppercase"] == Value::Bool(true);
    spec.weld = style["isWeld"] == Value::Bool(true);
    let transform = CurveTransform::from_affine(affine(d)).ok()?;
    let mut glyphs = BezPath::new();
    for glyph in d["charJSONs"].as_array()? {
        glyphs.extend(resources.world_path(glyph)?);
    }
    glyphs.apply_affine(affine(d).inverse());
    let outline = outline(&glyphs, false)?;
    let ink = outline.analytic_bounds(CurveTransform::default()).ok()?;
    let saved = SavedOutline {
        advance_width_mm: ink.x + ink.width,
        ascent_mm: -ink.y,
        descent_mm: -(ink.y + ink.height),
        last_baseline_mm: 0.0,
        outline,
    };
    let (layout, _) = resources.fonts.resolve(&spec, Some(&saved)).ok()?;
    Some(Shape::Text {
        id,
        spec,
        transform,
        layout,
    })
}

/// The display's processing type and its settings: the binding's base profile with each
/// patch's overrides applied in order. Override keys Lasercraft has no setting for are noted.
/// A Studio processing kind and its setting values.
type Settings = (String, Map<String, Value>);

/// A display's processing kind and settings: `Ok(None)` when Studio binds no
/// settings to it, `Err` when a profile or patch it names is missing.
fn settings(
    display: &Value,
    mode: &Value,
    profiles: &Value,
    notes: &mut ImportWarnings,
) -> Result<Option<Settings>, ()> {
    let Some(id) = display["id"].as_str() else {
        return Ok(None);
    };
    let find = |map: &Value, id: &str| -> Option<Value> {
        map.get(id)
            .or_else(|| map.as_object()?.values().find(|v| v["id"] == id))
            .cloned()
    };
    let Some(binding) = mode["bindings"].as_array().and_then(|bindings| {
        bindings.iter().rev().find(|b| {
            b["displayIds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|i| i == id))
        })
    }) else {
        return Ok(None);
    };
    let profile = binding["baseProfileId"]
        .as_str()
        .and_then(|profile| find(profiles, profile))
        .ok_or(())?;
    let mut values = profile["values"].as_object().cloned().unwrap_or_default();
    for patch in binding["patchIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let patch = find(&mode["patches"], patch).ok_or(())?;
        for (key, value) in patch["overrides"].as_object().into_iter().flatten() {
            if !MAPPED.contains(&key.as_str()) {
                notes.note(format!("Studio setting {key} was not imported"));
            }
            values.insert(key.clone(), value.clone());
        }
    }
    let kind = profile["processingType"].as_str().ok_or(())?;
    Ok(Some((kind.to_owned(), values)))
}

/// The tabs placed by hand on an object, and how many are not on its outline;
/// `None` when the file has none. They are in millimetres in the object's own
/// coordinates, before its transform.
fn saved_tabs(display: &Value, shape: &Shape) -> Option<(Vec<TabAnchor>, usize)> {
    let saved = display["customData"]["tabBreaks"]["points"].as_array()?;
    if saved.is_empty() {
        return None;
    }
    let own = affine(display);
    let points: Vec<Point> = saved
        .iter()
        .filter_map(|point| Some((point["x"].as_f64()?, point["y"].as_f64()?)))
        .map(|point| own * kurbo::Point::from(point))
        .map(|p| Point { x: p.x, y: p.y })
        .collect();
    let (tabs, lost) = hand_tabs::place_on_outline(shape, &points);
    Some((tabs, lost + saved.len() - points.len()))
}

/// Cut with the tabs placed by hand instead of evenly spaced ones.
fn place_tabs(
    binding: &mut VectorAssignment,
    tabs: Option<(Vec<TabAnchor>, usize)>,
    notes: &mut ImportWarnings,
) {
    let options = &mut binding.cut.settings.cut_options;
    if binding.active_operation != VectorOperation::Cut || !options.tabs_enabled {
        return;
    }
    let Some((tabs, lost)) = tabs else {
        notes.note("Studio's hand-placed tabs were imported as evenly spaced tabs");
        return;
    };
    options.tab_placement = TabPlacement::Placed;
    binding.hand_tabs = tabs;
    for _ in 0..lost {
        notes.note(LOST_TAB);
    }
}

fn vector_settings(
    binding: &mut VectorAssignment,
    kind: &str,
    values: &Map<String, Value>,
    notes: &mut ImportWarnings,
) {
    let get = |key: &str| values.get(key).and_then(Value::as_f64);
    let on = |key: &str| values.get(key).and_then(Value::as_bool) == Some(true);
    let text = |key: &str| values.get(key).and_then(Value::as_str);
    let passes = get("repeat").and_then(|r| u8::try_from(r as u64).ok());
    let before = binding.clone();
    match kind {
        "VECTOR_ENGRAVING" | "VECTOR_CUTTING" => {
            let cut = kind == "VECTOR_CUTTING";
            let (operation, profile) = if cut {
                (VectorOperation::Cut, &mut binding.cut)
            } else {
                (VectorOperation::Score, &mut binding.score)
            };
            binding.active_operation = operation;
            let s = &mut profile.settings;
            s.power_percent = get("power").unwrap_or(s.power_percent);
            s.speed_mm_s = get("speed").unwrap_or(s.speed_mm_s);
            s.passes = passes.unwrap_or(s.passes);
            if cut {
                let o = &mut s.cut_options;
                o.kerf_enabled = on("enableKerf");
                o.kerf_distance_mm = get("kerfDistance").unwrap_or(o.kerf_distance_mm);
                o.overcut_enabled = on("enableOverCut");
                o.overcut_mm = get("overCutDistance").unwrap_or(o.overcut_mm);
                o.tabs_enabled = on("enableBreakPoint");
                // The tabs stay where the imported project has them.
                o.tabs_avoid_corners = !o.tabs_enabled;
                o.tab_placement = if text("breakPointMode") == Some("distance") {
                    TabPlacement::Spacing
                } else {
                    TabPlacement::Count
                };
                o.tab_count = get("breakPointCount").map_or(o.tab_count, |c| c as u8);
                o.tab_spacing_mm = get("breakPointDistance").unwrap_or(o.tab_spacing_mm);
                o.tab_size_mm = get("breakPointSize").unwrap_or(o.tab_size_mm);
                o.tab_power_percent = get("breakPointPower").unwrap_or(o.tab_power_percent);
                if on("cuttingDrop") {
                    if text("sinkingMethod") == Some("step") {
                        o.focus_offset_mm = get("firstCuttingDropValue").unwrap_or(0.0);
                        o.focus_step_mm = get("descentPerStep").unwrap_or(0.0);
                        o.focus_step_passes = get("descentIntervalDescent").map_or(1, |n| n as u8);
                    } else {
                        o.focus_offset_mm = get("cuttingDropValue").unwrap_or(0.0);
                    }
                }
            } else {
                if on("defocus") {
                    // Studio lowers the Score focus by the defocus distance.
                    s.cut_options.focus_offset_mm = -get("defocus_distance").unwrap_or(0.0);
                }
                let o = &mut s.cut_options;
                o.kerf_enabled = on("enableKerf");
                o.kerf_distance_mm = get("kerfDistance").unwrap_or(o.kerf_distance_mm);
            }
            profile.origin = ProfileOrigin::Custom;
        }
        "FILL_VECTOR_ENGRAVING" => {
            binding.active_operation = VectorOperation::Fill;
            let s = &mut binding.fill.settings;
            s.power_percent = get("power").unwrap_or(s.power_percent);
            s.speed_mm_s = get("speed").unwrap_or(s.speed_mm_s);
            s.passes = passes.unwrap_or(s.passes);
            s.density_lines_per_cm = get("density").map_or(s.density_lines_per_cm, |d| d as u16);
            s.scan_mode = parse(values, "bitmapScanMode").unwrap_or(s.scan_mode);
            s.scan_angle_degrees = get("scanAngle").unwrap_or(s.scan_angle_degrees);
            s.cross_angle = on("crossAngle");
            s.kerf_enabled = on("enableKerf");
            s.kerf_distance_mm = get("kerfDistance").unwrap_or(s.kerf_distance_mm);
            s.defocus_enabled = on("defocus");
            s.defocus_distance_mm = get("defocus_distance").unwrap_or(s.defocus_distance_mm);
            s.ramp_enabled = on("ramp");
            s.ramp_length_mm = get("ramp_length").unwrap_or(s.ramp_length_mm);
            s.ramp_min_power_percent = get("ramp_min_power").unwrap_or(s.ramp_min_power_percent);
            s.ramp_outer_edge = on("ramp_outer_edge");
            s.fill_type = parse(values, "fill_type").unwrap_or(s.fill_type);
            s.offset_fill_direction =
                parse(values, "offset_fill_direction").unwrap_or(s.offset_fill_direction);
            binding.fill.origin = ProfileOrigin::Custom;
        }
        _ => return,
    }
    if binding.validate().is_err() {
        notes.note("Studio settings outside Lasercraft's ranges were left at the defaults");
        *binding = before;
    }
}

/// A Studio string value Lasercraft names the same way, such as `zMode`.
fn parse<T: serde::de::DeserializeOwned>(values: &Map<String, Value>, key: &str) -> Option<T> {
    serde_json::from_value(values.get(key)?.clone()).ok()
}

fn bitmap_settings(
    engrave: &mut EngraveSettings,
    values: &Map<String, Value>,
    notes: &mut ImportWarnings,
) {
    let get = |key: &str| values.get(key).and_then(Value::as_f64);
    let mut next = *engrave;
    next.power_percent = get("power").unwrap_or(next.power_percent);
    next.speed_mm_s = get("speed").unwrap_or(next.speed_mm_s);
    next.passes = get("repeat").map_or(next.passes, |r| r as u8);
    next.density_lines_cm = get("density").map_or(next.density_lines_cm, |d| d as u16);
    next.scan_mode = parse(values, "bitmapScanMode").unwrap_or(next.scan_mode);
    if let Some(mode) = values.get("bitmapMode").and_then(Value::as_str) {
        match BitmapMode::ALL
            .into_iter()
            .find(|m| m.label().eq_ignore_ascii_case(mode))
        {
            Some(mode) => next.mode = mode,
            None => notes.note(format!("Studio bitmap mode {mode} was not imported")),
        }
    }
    if next.validate().is_ok() {
        *engrave = next;
    } else {
        notes.note("Studio settings outside Lasercraft's ranges were left at the defaults");
    }
}

/// Objects by the number the Objects panel gives them, the first ten.
fn numbers(ids: &[u64]) -> String {
    let mut shown: Vec<_> = ids.iter().take(10).map(|id| format!("#{id}")).collect();
    if ids.len() > shown.len() {
        shown.push("…".into());
    }
    shown.join(", ")
}

/// The display's own changes to its image, as the settings that come closest.
/// The scales are measured on pictures of known greys; `scale` is the size of
/// one of the image's pixels in millimetres. Names the adjustments that only
/// come close to the original, then those left out.
fn image_adjustments(
    engrave: &mut EngraveSettings,
    display: &Value,
    asset: &RasterAssetRef,
    scale: f64,
) -> (Vec<&'static str>, Vec<&'static str>) {
    let (brightness, contrast) = (num(display, "brightness"), num(display, "contrast"));
    let sharpness = display["sharpness"].as_f64().unwrap_or(50.);
    let filters: Vec<&str> = ["filterList", "filterList_V2"]
        .iter()
        .filter_map(|list| display[*list].as_array())
        .flatten()
        .map(|filter| filter.as_str().unwrap_or("?"))
        .collect();
    let (mut close, mut missing) = (Vec::new(), Vec::new());
    let mut next = *engrave;
    let adjust = &mut next.adjust;
    let size = |pixels: f64| ((pixels * scale * 100.).round() / 100.).clamp(0.01, 10.);

    let (black, white) = (&display["grayValue"][0], &display["grayValue"][1]);
    if let (Some(black), Some(white)) = (black.as_f64(), white.as_f64())
        && (black, white) != (0., 255.)
    {
        (adjust.black_point, adjust.white_point) = (black, white);
        close.push("Black and white points");
    }
    // One step of brightness is four greys. Contrast draws a straight line
    // through the greys: measured at 30 and -30.
    let mut tones = Tones {
        slope: 1.,
        offset: 4. * brightness,
    };
    if brightness != 0. && coloured(asset) {
        close.push("Brightness");
    }
    if contrast != 0. {
        let part = contrast / 30.;
        let (slope, offset) = if contrast > 0. {
            (1. + 0.4286 * part, -61.5 * part)
        } else {
            (1. + 0.4 * part, -72.3 * part)
        };
        tones = tones.then(slope, offset);
        close.push("Contrast");
    }
    if sharpness != 50. {
        // 50 is neutral, 0 a blur and 100 a soft halo along the edges.
        (adjust.sharpen, adjust.detail_mm) = if sharpness < 50. {
            (2. * (sharpness - 50.), size(5.5))
        } else {
            ((sharpness - 50.) / 2., size(8.))
        };
        close.push("Sharpness");
    }
    for (index, filter) in filters.iter().enumerate() {
        let name = match *filter {
            "binary" => "Black and white",
            "dot" => "Dots",
            "halftone" => "Halftone",
            "sketch" => "Sketch",
            "comic1" => "Comic 1",
            "comic2" => "Comic 2",
            "emboss" => "Emboss",
            _ => "Another filter",
        };
        if index > 0 || name == "Another filter" {
            missing.push(name);
            continue;
        }
        let setting = |key: &str, usual: f64| {
            let value = display["filterAttrsMap"][*filter][key].as_f64();
            value.unwrap_or(usual)
        };
        // Dots can't be closer than two scan lines.
        let finest = 2. * engrave.pitch_mm();
        let spacing = |pixels: f64| (pixels * scale).max(finest).clamp(0.1, 10.);
        let mut effect = |effect, pixels: f64| {
            if adjust.sharpen != 0. {
                adjust.sharpen = 0.;
                close.retain(|name| *name != "Sharpness");
                missing.push("Sharpness");
            }
            (adjust.effect, adjust.detail_mm) = (effect, size(pixels));
        };
        match *filter {
            "binary" => {
                next.mode = BitmapMode::Threshold;
                // Burns this grey too.
                next.threshold = setting("threshold", 128.) + 1.;
            }
            "dot" => {
                next.mode = BitmapMode::Halftone;
                next.halftone.spacing_mm = spacing(0.7405 * setting("scale", 14.));
                next.halftone.angle_degrees = (setting("angle", 45.) + 45.).rem_euclid(90.);
                tones = tones.then(1.5, -75.);
            }
            "halftone" => {
                next.mode = BitmapMode::Halftone;
                next.halftone.spacing_mm = spacing(2. * setting("radius", 4.));
                next.halftone.angle_degrees = setting("angle", 45.).rem_euclid(90.);
                adjust.gamma = 0.35;
            }
            "comic2" => {
                next.mode = BitmapMode::Bayer;
                tones = tones.then(5. / 3., 0.);
            }
            "sketch" => effect(ImageEffect::Sketch, setting("strength", 2.)),
            "comic1" => effect(ImageEffect::Outline, 2.),
            _ => effect(ImageEffect::Emboss, 2. * setting("strength", 5.) / 5.),
        }
        if *filter != "binary" {
            close.push(name);
        }
    }
    (next.adjust.brightness, next.adjust.contrast) = tones.settings();
    for (key, name) in [
        ("saturation", "Saturation"),
        ("temperature", "Temperature"),
        ("tone", "Tint"),
    ] {
        if num(display, key) != 0. {
            missing.push(name);
        }
    }
    if next.validate().is_ok() {
        *engrave = next;
    } else {
        missing.append(&mut close);
    }
    (close, missing)
}

/// Whether any visible pixel of the picture is not grey.
fn coloured(asset: &RasterAssetRef) -> bool {
    asset.asset().is_ok_and(|asset| {
        (asset.rgba_bytes().as_chunks::<4>().0)
            .iter()
            .any(|&[r, g, b, a]| a > 0 && (r != g || g != b))
    })
}

/// A straight line through the greys, 0 to 255.
#[derive(Clone, Copy)]
struct Tones {
    slope: f64,
    offset: f64,
}

impl Tones {
    fn then(self, slope: f64, offset: f64) -> Self {
        Self {
            slope: self.slope * slope,
            offset: self.offset * slope + offset,
        }
    }
    /// The brightness and contrast that draw this line.
    fn settings(self) -> (f64, f64) {
        if self.slope == 1. && self.offset == 0. {
            return (0., 0.);
        }
        let slope = self.slope.clamp(0.01, 2.);
        // A steeper line than can be drawn still turns about the same mid grey.
        let middle = (127.5 - self.offset) / self.slope.max(0.01);
        let round = |value: f64| ((value * 10.).round() / 10.).clamp(-100., 100.);
        (
            round(100. * (0.5 - middle / 255.)),
            round((slope - 1.) * 100.),
        )
    }
}

/// A small Studio project in the documented layout: two canvases, every documented display
/// kind, a mirrored circle, a stretched and turned circle, a group inside a group, a hidden
/// object, Output off, an embedded bitmap and Score, Cut, Engrave and bitmap settings with
/// one patch.
#[cfg(any(test, feature = "test-support"))]
pub fn sample_xs() -> Vec<u8> {
    use serde_json::json;
    use std::io::Write;
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 4, 4);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[0, 80, 160, 240].repeat(4))
            .unwrap();
    }
    let bitmap = format!("resources/{}.png", raster::sha256(&png));
    let display = |id: &str, kind: &str, t: [f64; 6], extra: Value| {
        let mut d = json!({"id": id, "type": kind, "transform": t, "zOrder": 0, "visible": true,
            "groupTags": [], "x": t[4], "y": t[5]});
        d.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        d
    };
    let at = |x: f64, y: f64| [1., 0., 0., 1., x, y];
    let glyph =
        |d: &str| json!({"type": "PATH", "dPath": d, "transform": [0.5, 0., 0., 0.5, 60., 120.]});
    // Newer Studio versions keep path data in a shared file, named by its hash.
    let path = "M10 60 C20 50 30 70 40 60 L40 80 L10 80 Z M15 70 L20 70 L20 75 Z";
    let path_hash = raster::sha256(path.as_bytes());
    let vectors =
        json!({"bucketType": "svg", "chunkIndex": 0, "entries": {path_hash.as_str(): path}});
    let first = json!({"canvasId": "c1", "chunkIndex": 0, "displays": [
        display("rect", "RECT", at(10., 10.), json!({"width": 40, "height": 20, "radius": 3, "groupTags": ["g-2", "g-1"], "zOrder": 1})),
        // Mirrored: the drawn circle spans x 60 to 80, but Studio's `x` is 80.
        display("circle", "CIRCLE", [-0.01, 0., 0., 0.01, 80., 10.], json!({"width": 20, "height": 20, "groupTags": ["g-2", "g-1"], "zOrder": 2})),
        display("line", "LINE", at(10., 40.), json!({"endPoint": {"x": 30, "y": 0}, "visible": false, "groupTags": ["g-1"], "zOrder": 3})),
        display("polygon", "REGULAR_POLYGON", at(100., 10.), json!({"count": 6, "oWidth": 20, "oHeight": 20, "zOrder": 4})),
        display("star", "STAR", at(130., 10.), json!({"count": 5, "starInnerScale": 0.382, "oWidth": 20, "oHeight": 20, "zOrder": 5})),
        display("path", "PATH", at(0., 0.), json!({"zOrder": 6, "fillRule": "evenodd",
            "vectorRef": {"vectorHash": path_hash, "bucketType": "svg", "originalField": "dPath"}})),
        display("text", "TEXT", [0.5, 0., 0., 0.5, 60., 120.], json!({"zOrder": 7, "text": "Hi",
            "style": {"fontSize": 36, "fontFamily": "Lato", "fontSubfamily": "Regular", "align": "center",
                      "letterSpacing": 0, "leading": 0},
            "charJSONs": [glyph("M0 0 L10 0 L10 -18 L0 -18 Z"), glyph("M12 0 L16 0 L16 -18 L12 -18 Z")]})),
        display("bitmap", "BITMAP", [2.5, 0., 0., 2.5, 100., 100.], json!({"zOrder": 8, "resourcePath": bitmap,
            "originWidth": 4, "originHeight": 4})),
        display("qr", "QRCODE", at(0., 0.), json!({"zOrder": 9})),
    ]});
    let second = json!({"canvasId": "c2", "chunkIndex": 0, "displays": [
        display("plate", "RECT", at(20., 20.), json!({"width": 50, "height": 50})),
        // Stretched to 40 by 20, then turned 30°: Studio keeps the stretch in `transform`.
        display("oval", "CIRCLE", [0.02 * 0.75f64.sqrt(), 0.01, -0.005, 0.01 * 0.75f64.sqrt(), 100., 100.],
            json!({"width": 40, "height": 20, "zOrder": 1})),
    ]});
    let profile = |kind: &str, values: Value| json!({"id": format!("profile:{kind}"), "processingType": kind, "values": values});
    let profiles = json!({"profiles": {
        "profile:VECTOR_ENGRAVING": profile("VECTOR_ENGRAVING", json!({"power": 10, "speed": 100, "repeat": 1, "laser": "laser_20W"})),
        "profile:VECTOR_CUTTING": profile("VECTOR_CUTTING", json!({"power": 80, "speed": 10, "repeat": 2})),
        "profile:FILL_VECTOR_ENGRAVING": profile("FILL_VECTOR_ENGRAVING", json!({"power": 30, "speed": 200, "repeat": 1, "density": 100})),
        "profile:BITMAP_ENGRAVING": profile("BITMAP_ENGRAVING", json!({"power": 40, "speed": 300, "repeat": 1, "density": 50, "bitmapMode": "Jarvis", "bitmapScanMode": "oneWay"})),
    }});
    let bind = |kind: &str, ids: &[&str], patches: &[&str]| json!({"baseProfileId": format!("profile:{kind}"), "displayIds": ids, "patchIds": patches});
    let device = json!({"id": "ZH009-1", "processing": {
        "c1": {"modes": {"LASER_PLANE": {
            "ignoredDisplayIds": ["star"],
            "patches": {"patch:1": {"id": "patch:1", "overrides": {"power": 85, "enableBreakPoint": true}}},
            "bindings": [
                bind("VECTOR_CUTTING", &["rect", "deleted"], &["patch:1"]),
                bind("VECTOR_ENGRAVING", &["circle", "line", "polygon", "star"], &[]),
                bind("FILL_VECTOR_ENGRAVING", &["path", "text"], &[]),
                bind("BITMAP_ENGRAVING", &["bitmap"], &[]),
            ]}}},
        "c2": {"modes": {"LASER_PLANE": {"bindings": [bind("VECTOR_CUTTING", &["plate"], &[])]}}},
    }});
    let canvas = |id: &str, title: &str| json!({"id": id, "title": title, "chunkLayout": {"chunkIndexes": [0]}});
    let files = [
        ("project.json", json!({"projectName": "Coaster set", "activeCanvasId": "c2", "activeDeviceId": "ZH009-1",
            "modules": {"canvases": ["c1", "c2"], "devices": ["ZH009-1"]}}).to_string().into_bytes()),
        ("profiles.json", profiles.to_string().into_bytes()),
        ("canvases/c1.json", canvas("c1", "{panel}1").to_string().into_bytes()),
        ("canvases/c1/displays-0.json", first.to_string().into_bytes()),
        ("canvases/c2.json", canvas("c2", "{panel}2").to_string().into_bytes()),
        ("canvases/c2/displays-0.json", second.to_string().into_bytes()),
        ("devices/device-ZH009-1.json", device.to_string().into_bytes()),
        ("vectors/svg/data-0.json", vectors.to_string().into_bytes()),
        (bitmap.as_str(), png.clone()),
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The sample saved for an M2 with a larger bed. The first canvas lies past the
/// right edge and fits the bed as a block; the plate of the second is too wide.
#[cfg(any(test, feature = "test-support"))]
pub fn sample_xs_for_m2() -> Vec<u8> {
    use serde_json::json;
    fn shift(object: &mut Value) {
        let x = object["transform"][4].as_f64().unwrap();
        object["transform"][4] = json!(x + 200.);
    }
    edited_sample(|name, bytes| {
        let mut file: Value = match name {
            "devices/device-ZH009-1.json"
            | "canvases/c1/displays-0.json"
            | "canvases/c2/displays-0.json" => serde_json::from_slice(&bytes).unwrap(),
            _ => return Some(bytes),
        };
        if name.starts_with("devices/") {
            file["deviceCode"] = json!("JS002");
            file["extName"] = json!("M2");
            file["power"] = json!([10]);
            let mode = &mut file["processing"]["c1"]["modes"]["LASER_PLANE"];
            mode["patches"]["patch:1"]["overrides"] = json!({
                "power": 85, "laser": "laser_blue_10W", "airPump": 100,
                "powerCutoffType": "FOLLOW_ACTUALLY_POWER", "powerCutoffValue": 15,
                "outlineTrace": true, "wobbleEnable": false,
            });
        } else if name.starts_with("canvases/c1") {
            for display in file["displays"].as_array_mut().unwrap() {
                shift(display);
                for glyph in display["charJSONs"].as_array_mut().into_iter().flatten() {
                    shift(glyph);
                }
            }
        } else {
            file["displays"][0]["width"] = json!(330);
        }
        Some(serde_json::to_vec(&file).unwrap())
    })
}

/// The sample's bytes with each file passed through `edit`; `None` leaves it out.
#[cfg(any(test, feature = "test-support"))]
pub fn edited_sample(edit: impl Fn(&str, Vec<u8>) -> Option<Vec<u8>>) -> Vec<u8> {
    use std::io::Write;
    let mut sample = zip::ZipArchive::new(Cursor::new(sample_xs())).unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..sample.len() {
        let mut entry = sample.by_index(i).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        let name = entry.name().unwrap().into_owned();
        let Some(bytes) = edit(&name, bytes) else {
            continue;
        };
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> XsImport {
        import_xs(&sample_xs(), &FontRegistry::bundled()).unwrap()
    }

    /// A project keeps the speed it was made with, however slow: only the job
    /// refuses it.
    #[test]
    fn a_speed_under_1_mm_s_is_imported_as_it_is() {
        let mut binding = VectorAssignment::defaults(1);
        let values = serde_json::json!({"power": 80, "speed": 0.5, "repeat": 1});
        let mut notes = ImportWarnings::default();
        let values = values.as_object().unwrap();
        vector_settings(&mut binding, "VECTOR_CUTTING", values, &mut notes);
        assert_eq!(binding.cut.settings.speed_mm_s, 0.5);
        assert_eq!(binding.active_operation, VectorOperation::Cut);
        assert!(binding.check_laser_speed().is_err());
        let mut engrave = EngraveSettings::default();
        bitmap_settings(&mut engrave, values, &mut notes);
        assert_eq!(engrave.speed_mm_s, 0.5);
    }

    #[test]
    fn canvases_become_named_sheets_of_a_named_project() {
        let import = opened();
        let design = &import.design;
        assert_eq!(design.name.as_deref(), Some("Coaster set"));
        let names: Vec<_> = design.sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Canvas1", "Canvas2"]);
        assert_eq!(design.active_sheet_id, 2);
        design.validate().unwrap();
    }

    #[test]
    fn each_display_kind_maps_to_the_nearest_shape() {
        let document = &opened().design.sheets[0].document;
        let kinds: Vec<_> = document
            .shapes
            .iter()
            .map(|s| {
                serde_json::to_value(s).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "rectangle",
                "ellipse",
                "line",
                "regular_polygon",
                "star",
                "outline",
                "text",
                "bitmap"
            ]
        );
        let Shape::Rectangle {
            corners,
            width,
            transform,
            ..
        } = &document.shapes[0]
        else {
            unreachable!()
        };
        assert_eq!(
            (corners.radius, *width, transform.translate_x),
            (3.0, 40.0, 10.0)
        );
        let (x, y, width, height) = document.shapes[1].bounds();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(
            near(x, 60.) && near(y, 10.) && near(width, 20.) && near(height, 20.),
            "{:?}",
            document.shapes[1].bounds()
        );
        let Shape::Outline { outline, .. } = &document.shapes[5] else {
            unreachable!()
        };
        assert_eq!(outline.contours.len(), 2, "the inner square is a hole");
    }

    #[test]
    fn shared_path_data_that_does_not_match_its_hash_is_reported() {
        let damaged = edited(|file, bytes| {
            Some(if file.starts_with("vectors/") {
                let text = String::from_utf8(bytes).unwrap();
                text.replace("M10 60", "M11 60").into_bytes()
            } else {
                bytes
            })
        });
        let shapes = |import: &XsImport| import.design.sheets[0].document.shapes.len();
        assert_eq!(shapes(&damaged), shapes(&opened()) - 1);
        assert!(
            damaged
                .notes
                .iter()
                .any(|note| note.contains("geometry can't be read")),
            "{:?}",
            damaged.notes
        );
    }

    #[test]
    fn path_data_that_would_grow_without_limit_is_unreadable() {
        assert_eq!(
            parse_path("M0 0 L10 0 A5 5 0 01 0 10 Z")
                .unwrap()
                .elements()
                .len(),
            5
        );
        assert!(parse_path("M0 0 A1e60 1e60 0 1 1 1 1").is_none());
        assert!(parse_path(&format!("M0 0{}", "h1".repeat(MAX_PATH_BYTES / 2))).is_none());
    }

    #[test]
    fn studio_layer_colours_become_layers_shared_by_all_sheets() {
        let recoloured = |planning: Value, colour: &dyn Fn(&str) -> &'static str| {
            let import = edited(|name, bytes| {
                if name.starts_with("devices/") {
                    let mut file: Value = serde_json::from_slice(&bytes).unwrap();
                    file["processing"]["c1"]["modes"]["LASER_PLANE"]["data"] = planning.clone();
                    return Some(serde_json::to_vec(&file).unwrap());
                }
                if !name.starts_with("canvases/c") {
                    return Some(bytes);
                }
                let mut file: Value = serde_json::from_slice(&bytes).unwrap();
                for display in file["displays"].as_array_mut().into_iter().flatten() {
                    let tag = colour(display["id"].as_str().unwrap());
                    display["layerTag"] = tag.into();
                }
                file["layerData"] = serde_json::json!({
                    "#fe0002": {"order": 3, "name": " Outline "},
                    "#00c715": {"order": 1, "name": "{Green}"},
                    "#000000": {"order": 2}});
                Some(serde_json::to_vec(&file).unwrap())
            });
            import.design
        };
        let auto = || serde_json::json!({"pathPlanning": "auto", "isProcessByLayer": true});
        let colours = |id: &str| match id {
            "rect" | "plate" => "#fe0002",
            "path" | "text" => "#00c715",
            _ => "#000000",
        };
        let design = recoloured(auto(), &colours);
        let layer = |sheet: usize, id| {
            let document = &design.sheets[sheet].document;
            document.vector_assignment(id).unwrap().layer
        };
        // Red, green and black take the nearest of the 16 layer colours.
        assert_eq!(
            [layer(0, 1), layer(0, 6), layer(0, 7), layer(0, 2)],
            [2, 6, 6, 1]
        );
        assert_eq!(layer(1, 1), 2, "red is the same layer on the second sheet");
        let first = &design.sheets[0].document;
        let order = |design: &Design| -> Vec<u8> {
            let layers = &design.sheets[0].document.layers;
            layers.iter().map(|entry| entry.layer).collect()
        };
        assert_eq!(order(&design), [1, 6, 2], "the layer that cuts runs last");
        for planning in [
            serde_json::json!({"pathPlanning": "custom", "isProcessByLayer": true}),
            serde_json::json!({"processPath": "layer"}),
        ] {
            let by_layer = recoloured(planning, &colours);
            assert_eq!(order(&by_layer), [2, 1, 6], "Studio's list, from the top");
        }
        let cut = first.vector_assignment(1).unwrap();
        assert_eq!(
            [2, 6, 1].map(|layer| first.layer_title(layer)),
            ["Outline", "Layer 6", "Layer 1"],
            "Studio's own colour names are not names"
        );
        assert_eq!(cut.cut.settings.power_percent, 85., "settings are kept");
        // One colour stays on the default layer, as for other imports.
        let plain = recoloured(auto(), &|_| "#fe0002");
        let bindings = &plain.sheets[0].document.processing_settings;
        assert!(bindings.iter().all(|binding| binding.layer == 1));
        assert_eq!(plain.sheets[0].document.layer_title(1), "Outline");
    }

    #[test]
    fn a_stretched_and_turned_circle_keeps_its_size() {
        let document = &opened().design.sheets[1].document;
        // Semi-axes 20 and 10 turned 30° about the centre the transform gives the box's middle.
        let (x, y, width, height) = document.shapes[1].bounds();
        let (half_w, half_h) = (325f64.sqrt(), 175f64.sqrt());
        let (cx, cy) = (
            100. + 1000. * (0.02 * 0.75f64.sqrt() - 0.005),
            100. + 1000. * (0.01 + 0.01 * 0.75f64.sqrt()),
        );
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(
            near(x, cx - half_w)
                && near(y, cy - half_h)
                && near(width, 2. * half_w)
                && near(height, 2. * half_h),
            "{:?}",
            document.shapes[1].bounds()
        );
    }

    #[test]
    fn text_keeps_its_style_and_draws_studios_outlines() {
        let document = &opened().design.sheets[0].document;
        let Shape::Text {
            spec,
            layout,
            transform,
            ..
        } = &document.shapes[6]
        else {
            unreachable!()
        };
        assert_eq!(
            (
                spec.text.as_str(),
                spec.font.family.as_str(),
                spec.font_size_pt
            ),
            ("Hi", "Lato", 36.0)
        );
        assert_eq!(spec.align, crate::text::TextAlign::Center);
        assert!(layout.is_saved_outline());
        let ink = layout.outline.analytic_bounds(*transform).unwrap();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(
            near(ink.x, 60.) && near(ink.y, 111.) && near(ink.width, 8.) && near(ink.height, 9.),
            "{ink:?}"
        );
    }

    #[test]
    fn settings_groups_visibility_and_output_carry_over() {
        let import = opened();
        let document = &import.design.sheets[0].document;
        let binding = |id: u64| {
            document
                .processing_settings
                .iter()
                .find(|b| b.shape_id == id)
                .unwrap()
        };
        let cut = binding(1);
        assert_eq!(cut.active_operation, VectorOperation::Cut);
        assert_eq!(
            (
                cut.cut.settings.power_percent,
                cut.cut.settings.speed_mm_s,
                cut.cut.settings.passes
            ),
            (85.0, 10.0, 2)
        );
        assert_eq!(binding(2).score.settings.speed_mm_s, 100.0);
        let fill = binding(6);
        assert_eq!(
            (
                fill.active_operation,
                fill.fill.settings.density_lines_per_cm
            ),
            (VectorOperation::Fill, 100)
        );
        use crate::material_context::ScanMode;
        let Shape::Bitmap { engrave, .. } = &document.shapes[7] else {
            unreachable!()
        };
        assert_eq!(
            (
                engrave.power_percent,
                engrave.density_lines_cm,
                engrave.mode
            ),
            (40.0, 50, BitmapMode::Jarvis)
        );
        assert_eq!(engrave.scan_mode, ScanMode::OneWay);
        let members: Vec<_> = document.groups.iter().map(|g| &g.members[..]).collect();
        assert_eq!(
            members,
            [
                &[GroupMember::Shape { id: 1 }, GroupMember::Shape { id: 2 }][..],
                &[GroupMember::Group { id: 1 }, GroupMember::Shape { id: 3 }],
            ]
        );
        assert_eq!(document.hidden_shape_ids, [3]);
        assert!(!document.output_enabled(OutputScope::PRIMARY, 5));
        assert_eq!(
            import.notes,
            ["Studio QRCODE objects aren't supported and were skipped"]
        );
    }

    fn edited(edit: impl Fn(&str, Vec<u8>) -> Option<Vec<u8>>) -> XsImport {
        import_xs(&edited_sample(edit), &FontRegistry::bundled()).unwrap()
    }

    fn without(name: &'static str) -> XsImport {
        edited(|file, bytes| (file != name).then_some(bytes))
    }

    fn output_on(import: &XsImport) -> Vec<Vec<bool>> {
        import
            .design
            .sheets
            .iter()
            .map(|sheet| {
                let document = &sheet.document;
                document
                    .shapes
                    .iter()
                    .map(|shape| document.output_enabled(OutputScope::PRIMARY, shape.id()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn missing_device_settings_import_every_object_with_output_off() {
        for import in [
            without("devices/device-ZH009-1.json"),
            edited(|file, bytes| {
                Some(if file.starts_with("devices/") {
                    b"{damaged".to_vec()
                } else {
                    bytes
                })
            }),
        ] {
            assert!(output_on(&import).iter().flatten().all(|on| !on));
            assert!(
                import.notes.iter().any(|n| n == UNKNOWN_SETTINGS),
                "{:?}",
                import.notes
            );
        }
    }

    #[test]
    fn cut_options_and_score_defocus_carry_over() {
        let mut binding = VectorAssignment::defaults(0);
        let mut notes = ImportWarnings::default();
        let values = |json: Value| json.as_object().unwrap().clone();
        vector_settings(
            &mut binding,
            "VECTOR_CUTTING",
            &values(serde_json::json!({
                "enableKerf": true, "kerfDistance": 0.2,
                "enableOverCut": true, "overCutDistance": 1,
                "enableBreakPoint": true, "breakPointMode": "distance",
                "breakPointDistance": 15, "breakPointSize": 0.5, "breakPointPower": 0,
                "cuttingDrop": true, "sinkingMethod": "one", "cuttingDropValue": 1.5
            })),
            &mut notes,
        );
        let cut = binding.cut.settings.cut_options;
        assert!(cut.kerf_enabled && cut.overcut_enabled && cut.tabs_enabled);
        assert_eq!((cut.kerf_distance_mm, cut.overcut_mm), (0.2, 1.0));
        assert_eq!(cut.tab_placement, TabPlacement::Spacing);
        assert_eq!((cut.tab_spacing_mm, cut.tab_size_mm), (15.0, 0.5));
        assert_eq!(cut.focus_offset_mm, 1.5);
        // Studio's defocus lowers the Score focus; Score has a kerf offset too.
        vector_settings(
            &mut binding,
            "VECTOR_ENGRAVING",
            &values(serde_json::json!({
                "defocus": true, "defocus_distance": 2, "enableKerf": true, "kerfDistance": 0.3
            })),
            &mut notes,
        );
        let score = binding.score.settings.cut_options;
        assert_eq!(score.focus_offset_mm, -2.0);
        assert!(score.kerf_enabled && score.score_compatible());
        assert_eq!(score.kerf_distance_mm, 0.3);
        // Stepwise descent: the first drop, then a step every N passes.
        let mut binding = VectorAssignment::defaults(0);
        vector_settings(
            &mut binding,
            "VECTOR_CUTTING",
            &values(serde_json::json!({
                "cuttingDrop": true, "sinkingMethod": "step", "firstCuttingDropValue": 1,
                "descentIntervalDescent": 2, "descentPerStep": 0.5
            })),
            &mut notes,
        );
        let cut = binding.cut.settings.cut_options;
        assert_eq!(
            (0..5)
                .map(|pass| cut.pass_focus_mm(pass))
                .collect::<Vec<_>>(),
            [1.0, 1.0, 1.5, 1.5, 2.0]
        );
        assert!(notes.messages().is_empty(), "{:?}", notes.messages());
    }

    /// The sample with the rectangle cut with tabs placed by hand at `points`.
    fn hand_tabbed(transform: [f64; 6], points: Value) -> XsImport {
        edited(|file, bytes| {
            let mut json: Value = match file {
                "canvases/c1/displays-0.json" | "devices/device-ZH009-1.json" => {
                    serde_json::from_slice(&bytes).unwrap()
                }
                _ => return Some(bytes),
            };
            if file.starts_with("devices/") {
                let patch = &mut json["processing"]["c1"]["modes"]["LASER_PLANE"]["patches"];
                patch["patch:1"]["overrides"] = serde_json::json!({
                    "enableBreakPoint": true, "breakPointGenMode": "manual",
                    "breakPointMode": "count", "breakPointCount": 2,
                    "breakPointSize": 0.7, "breakPointPower": 5});
            } else {
                let rect = &mut json["displays"][0];
                rect["transform"] = serde_json::json!(transform);
                rect["customData"] = serde_json::json!({"tabBreaks": {
                    "enabled": true, "manualEdited": true, "points": points}});
            }
            Some(serde_json::to_vec(&json).unwrap())
        })
    }

    fn rectangle_tabs(import: &XsImport) -> (TabPlacement, Vec<(f64, f64)>) {
        let document = &import.design.sheets[0].document;
        let binding = document.vector_assignment(1).unwrap();
        let options = binding.cut.settings.cut_options;
        assert!(options.tabs_enabled);
        assert_eq!((options.tab_size_mm, options.tab_power_percent), (0.7, 5.));
        let places = hand_tabs::positions(&document.shapes[0], &binding.hand_tabs);
        let places = places.iter().map(|p| (p.x, p.y)).collect();
        (options.tab_placement, places)
    }

    #[test]
    fn hand_placed_tabs_keep_their_places_through_the_transform() {
        // The rectangle is 40 by 20 with 3 mm corners.
        let points =
            serde_json::json!([{"x": 12, "y": 19.9999}, {"x": 30, "y": 0}, {"x": 40, "y": 8}]);
        let same = |found: &[(f64, f64)], wanted: [(f64, f64); 3]| {
            assert_eq!(found.len(), 3);
            for (a, b) in found.iter().zip(wanted) {
                let gap = (a.0 - b.0).hypot(a.1 - b.1);
                assert!(gap < 1e-3, "{found:?} instead of {wanted:?}");
            }
        };
        for (transform, wanted) in [
            (
                [1., 0., 0., 1., 10., 10.],
                [(22., 30.), (40., 10.), (50., 18.)],
            ),
            (
                [2., 0., 0., 1., 10., 10.],
                [(34., 30.), (70., 10.), (90., 18.)],
            ),
            (
                [-1., 0., 0., 1., 90., 10.],
                [(78., 30.), (60., 10.), (50., 18.)],
            ),
            (
                [0., 1., -1., 0., 60., 10.],
                [(40., 22.), (60., 40.), (52., 50.)],
            ),
        ] {
            let import = hand_tabbed(transform, points.clone());
            let (placement, places) = rectangle_tabs(&import);
            assert_eq!(placement, TabPlacement::Placed);
            same(&places, wanted);
            assert!(
                !import.notes.iter().any(|note| note.starts_with(LOST_TAB)),
                "{:?}",
                import.notes
            );
        }
    }

    #[test]
    fn hand_placed_tabs_off_the_outline_are_counted_and_never_moved() {
        let import = hand_tabbed(
            [1., 0., 0., 1., 10., 10.],
            serde_json::json!([{"x": 20, "y": 0}, {"x": 20, "y": 1}, {"x": 80, "y": 0}, {"x": "?"}]),
        );
        let (placement, places) = rectangle_tabs(&import);
        assert_eq!(placement, TabPlacement::Placed);
        assert_eq!(places.len(), 1, "{places:?}");
        let note = format!("{LOST_TAB} (3)");
        assert!(import.notes.contains(&note), "{:?}", import.notes);
        // No place in the file: evenly spaced, and said so.
        let import = hand_tabbed([1., 0., 0., 1., 10., 10.], serde_json::json!([]));
        assert_eq!(rectangle_tabs(&import), (TabPlacement::Count, vec![]));
        assert!(
            import
                .notes
                .iter()
                .any(|note| note.contains("evenly spaced"))
        );
    }

    /// The sample's picture with `changes`, and its two notes' lists.
    fn adjusted_image(changes: Value) -> (EngraveSettings, Option<String>, Option<String>) {
        let import = edited(|file, bytes| {
            if file != "canvases/c1/displays-0.json" {
                return Some(bytes);
            }
            let mut json: Value = serde_json::from_slice(&bytes).unwrap();
            let image = json["displays"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|display| display["id"] == "bitmap")
                .unwrap();
            let image = image.as_object_mut().unwrap();
            image.extend(
                serde_json::json!({"name": "photo", "sharpness": 50, "brightness": 0,
                "contrast": 0, "saturation": 0, "temperature": 0, "tone": 0,
                "grayValue": [0, 255], "filterList": [], "filterList_V2": [],
                "filterAttrsMap": {"dot": {"angle": 45, "scale": 14},
                    "halftone": {"radius": 4, "angle": 45}, "binary": {"threshold": 128},
                    "sketch": {"strength": 2}, "emboss": {"strength": 5}}})
                .as_object()
                .unwrap()
                .clone(),
            );
            image.extend(changes.as_object().unwrap().clone());
            Some(serde_json::to_vec(&json).unwrap())
        });
        let list = |what: &str| {
            let end = format!("{what} on sheet \"Canvas1\", images #8");
            let notes = import.notes.iter().filter(|note| note.contains(&end));
            let names: Vec<_> = notes.filter_map(|note| note.split(": ").next()).collect();
            (!names.is_empty()).then(|| names.join(" · "))
        };
        let Shape::Bitmap { engrave, .. } = import.design.sheets[0].document.shapes[7] else {
            panic!("the picture")
        };
        engrave.validate().unwrap();
        (
            engrave,
            list("only close to the original"),
            list("not imported"),
        )
    }

    #[test]
    fn image_adjustments_become_the_nearest_settings() {
        use serde_json::json;
        // The sample's pixels are 2.5 mm wide.
        let (plain, close, missing) = adjusted_image(json!({}));
        assert_eq!(plain.adjust, raster::ImageAdjustments::default());
        assert_eq!(
            (plain.mode, close, missing),
            (BitmapMode::Jarvis, None, None)
        );

        // A grey picture: 30 steps are 120 greys, and nothing to look at.
        let drawn = |changes: Value, tone: u8| {
            let (engrave, ..) = adjusted_image(changes);
            let mut pixel = vec![tone];
            crate::raster_preprocess::adjust(&mut pixel, 1, engrave.adjust, 0.1);
            pixel[0]
        };
        assert_eq!(adjusted_image(json!({"brightness": 30})).1, None);
        for (changes, tones) in [
            (
                json!({"brightness": 30}),
                [(0, 120), (102, 222), (200, 255)],
            ),
            (json!({"brightness": -30}), [(0, 0), (128, 8), (255, 135)]),
            (json!({"contrast": 30}), [(51, 11), (128, 121), (204, 230)]),
            (json!({"contrast": -30}), [(26, 88), (128, 149), (255, 225)]),
        ] {
            for (tone, wanted) in tones {
                let found = drawn(changes.clone(), tone);
                assert!(found.abs_diff(wanted) <= 1, "{changes} {tone}: {found}");
            }
        }
        let close = |changes| adjusted_image(changes).1.unwrap();
        assert_eq!(
            close(json!({"contrast": 30, "sharpness": 0})),
            "Contrast · Sharpness"
        );

        let (points, close, _) = adjusted_image(json!({"grayValue": [20, 200]}));
        assert_eq!(
            (points.adjust.black_point, points.adjust.white_point),
            (20., 200.)
        );
        assert_eq!(close.unwrap(), "Black and white points");

        let (soft, ..) = adjusted_image(json!({"sharpness": 0}));
        assert_eq!((soft.adjust.sharpen, soft.adjust.detail_mm), (-100., 10.));
        let (sharp, ..) = adjusted_image(json!({"sharpness": 100}));
        assert_eq!(sharp.adjust.sharpen, 25.);
    }

    #[test]
    fn image_filters_become_modes_and_effects() {
        use serde_json::json;
        let (binary, close, missing) = adjusted_image(json!({"filterList": ["binary"]}));
        assert_eq!(
            (binary.mode, binary.threshold),
            (BitmapMode::Threshold, 129.)
        );
        assert_eq!((close, missing), (None, None), "the same picture");
        let (dot, close, _) = adjusted_image(json!({"filterList": ["dot"]}));
        assert_eq!(dot.mode, BitmapMode::Halftone);
        assert_eq!(
            (dot.halftone.spacing_mm, dot.halftone.angle_degrees),
            (10., 0.)
        );
        assert_eq!(close.unwrap(), "Dots");
        let (halftone, ..) = adjusted_image(json!({"filterList_V2": ["halftone"]}));
        assert_eq!(
            (halftone.mode, halftone.halftone.angle_degrees),
            (BitmapMode::Halftone, 45.)
        );
        for (filter, effect, name) in [
            ("sketch", ImageEffect::Sketch, "Sketch"),
            ("comic1", ImageEffect::Outline, "Comic 1"),
            ("emboss", ImageEffect::Emboss, "Emboss"),
        ] {
            let (engrave, close, missing) =
                adjusted_image(json!({"filterList": [filter], "sharpness": 90}));
            assert_eq!(
                (engrave.adjust.effect, engrave.adjust.sharpen),
                (effect, 0.)
            );
            assert_eq!(engrave.mode, BitmapMode::Jarvis, "the project's own mode");
            assert_eq!(close.unwrap(), name);
            assert_eq!(missing.unwrap(), "Sharpness");
        }
        // What has no counterpart is named, and the rest still comes in.
        let (engrave, _, missing) = adjusted_image(json!({
            "filterList": ["comic2", "new"], "saturation": 10, "temperature": -5, "tone": 3}));
        assert_eq!(engrave.mode, BitmapMode::Bayer);
        assert_eq!(
            missing.unwrap(),
            "Another filter · Saturation · Temperature · Tint"
        );
        // Values out of reach are refused, not rounded to something else.
        let (engrave, close, missing) = adjusted_image(json!({"grayValue": [300, 20]}));
        assert_eq!(engrave.adjust, raster::ImageAdjustments::default());
        assert_eq!(
            (close, missing.unwrap().as_str()),
            (None, "Black and white points")
        );
    }

    #[test]
    fn missing_profiles_or_patches_import_their_objects_with_output_off() {
        let full = output_on(&opened());
        let import = without("profiles.json");
        // Every object bound to a profile; the oval has no Studio settings.
        let output = output_on(&import);
        assert!(output[0].iter().all(|on| !on));
        assert_eq!(output[1], [false, true]);
        assert!(import.notes.iter().any(|n| n == UNKNOWN_SETTINGS));
        // The rectangle's patch raised its power: without it the
        // rectangle must not quietly cut at the base power.
        let import = edited(|file, bytes| {
            Some(if file.starts_with("devices/") {
                String::from_utf8(bytes)
                    .unwrap()
                    .replace(
                        "\"patch:1\":{\"id\":\"patch:1\"",
                        "\"gone\":{\"id\":\"gone\"",
                    )
                    .into_bytes()
            } else {
                bytes
            })
        });
        let output = output_on(&import);
        assert!(!output[0][0], "the rectangle's patch is missing");
        assert_eq!(output[0][1..], full[0][1..]);
        assert_eq!(output[1], full[1]);
        assert!(import.notes.iter().any(|n| n == UNKNOWN_SETTINGS));
        assert!(!opened().notes.iter().any(|n| n == UNKNOWN_SETTINGS));
    }

    #[test]
    fn a_missing_canvas_chunk_is_named_in_a_note() {
        let import = without("canvases/c2/displays-0.json");
        assert!(import.design.sheets[1].document.shapes.is_empty());
        assert!(
            import.notes.iter().any(|n| n
                == "Part of sheet \"Canvas2\" is missing or damaged in the Studio file, so some of its objects are missing"),
            "{:?}",
            import.notes
        );
        assert!(
            !opened()
                .notes
                .iter()
                .any(|n| n.starts_with("Part of sheet"))
        );
    }

    #[test]
    fn a_bitmap_whose_image_is_missing_is_skipped_with_a_note() {
        let import = edited(|file, bytes| (!file.starts_with("resources/")).then_some(bytes));
        let shapes = &import.design.sheets[0].document.shapes;
        assert_eq!(shapes.len(), 7);
        assert!(!shapes.iter().any(|s| matches!(s, Shape::Bitmap { .. })));
        assert!(
            import.notes.iter().any(|note| note.starts_with(
                "Studio BITMAP object \"bitmap\" was skipped: its image \"resources/"
            ) && note.ends_with(".png\" is missing")),
            "{:?}",
            import.notes
        );
    }

    #[test]
    fn a_file_that_is_not_a_studio_project_is_refused() {
        let fonts = FontRegistry::bundled();
        assert!(import_xs(b"not a zip", &fonts).is_err());
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("project.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        assert!(import_xs(&zip.finish().unwrap().into_inner(), &fonts).is_err());
    }

    fn for_m2() -> XsImport {
        import_xs(&sample_xs_for_m2(), &FontRegistry::bundled()).unwrap()
    }

    /// The sample with the device record's `key`s set.
    fn on_device(record: Value) -> XsImport {
        edited(|name, bytes| {
            if !name.starts_with("devices/") {
                return Some(bytes);
            }
            let mut device: Value = serde_json::from_slice(&bytes).unwrap();
            let fields = device.as_object_mut().unwrap();
            fields.extend(record.as_object().unwrap().clone());
            Some(serde_json::to_vec(&device).unwrap())
        })
    }

    #[test]
    fn only_a_known_other_machine_is_named_with_certainty() {
        use serde_json::json;
        let plain = opened();
        for record in [
            json!({}),
            json!({"deviceCode": ""}),
            json!({"deviceCode": "ZH009", "extName": "M1 Ultra", "power": [10]}),
            json!({"deviceCode": "ZH999", "extName": "M1 Ultra"}),
        ] {
            let import = on_device(record);
            assert_eq!(import.machine, None);
            assert_eq!(import.design, plain.design);
            assert_eq!(import.notes, plain.notes);
        }
        let machine = |record| on_device(record).machine.unwrap();
        // Some files leave the name empty.
        let f1 = machine(json!({"deviceCode": "MF1", "extName": "", "power": [10, 2]}));
        assert_eq!((f1.name.as_str(), f1.known, f1.laser), ("F1", true, None));
        let new = machine(json!({"deviceCode": "XX100", "extName": "Z9", "power": [40]}));
        assert_eq!((new.name.as_str(), new.known), ("Z9", false));
        assert_eq!(new.laser.as_deref(), Some("40 W laser"));
        assert_eq!(new.sheets, [], "artwork on the bed needs no note");
        assert_eq!(machine(json!({"deviceCode": "XX100"})).name, "XX100");
    }

    #[test]
    fn a_block_over_the_edge_moves_onto_the_bed_when_it_fits() {
        let (import, plain) = (for_m2(), opened());
        import.design.validate().unwrap();
        let machine = import.machine.unwrap();
        assert!(machine.known && machine.name == "M2");
        let [moved, wide] = &machine.sheets[..] else {
            panic!("{:?}", machine.sheets)
        };
        let (dx, dy) = moved.moved_mm.unwrap();
        assert_eq!((moved.name.as_str(), dy), ("Canvas1", 0.));
        assert_eq!((moved.over_edge, moved.left_out), (0, 0));
        // Every object is there, moved by the same distance.
        let shapes = |import: &Design| import.sheets[0].document.shapes.clone();
        let (after, before) = (shapes(&import.design), shapes(&plain.design));
        assert_eq!(after.len(), before.len());
        for (after, before) in after.iter().zip(&before) {
            let ((x, y, w, h), (x0, y0, w0, h0)) = (after.bounds(), before.bounds());
            for (a, b) in [(x, x0 + 200. + dx), (y, y0), (w, w0), (h, h0)] {
                assert!((a - b).abs() < 1e-6, "{after:?}");
            }
            assert!(x >= 0. && x + w <= 300., "{after:?}");
        }
        // The plate is wider than the bed: nothing on that sheet moves.
        assert_eq!((wide.name.as_str(), wide.moved_mm), ("Canvas2", None));
        assert_eq!((wide.width_mm, wide.over_edge, wide.left_out), (330., 1, 0));
        let plate = import.design.sheets[1].document.shapes[0].bounds();
        assert_eq!((plate.0, plate.1), (20., 20.));
    }

    #[test]
    fn an_unknown_machines_artwork_is_not_moved() {
        let bytes = edited_sample(|name, bytes| {
            Some(if name.starts_with("canvases/c2/") {
                let mut file: Value = serde_json::from_slice(&bytes).unwrap();
                file["displays"][0]["transform"][4] = serde_json::json!(270);
                serde_json::to_vec(&file).unwrap()
            } else if name.starts_with("devices/") {
                let mut file: Value = serde_json::from_slice(&bytes).unwrap();
                file["deviceCode"] = serde_json::json!("XX100");
                serde_json::to_vec(&file).unwrap()
            } else {
                bytes
            })
        });
        let import = import_xs(&bytes, &FontRegistry::bundled()).unwrap();
        let machine = import.machine.unwrap();
        assert_eq!(machine.sheets.len(), 1);
        assert_eq!(machine.sheets[0].moved_mm, None);
        assert_eq!(machine.sheets[0].over_edge, 1);
        assert_eq!(import.design.sheets[1].document.shapes[0].bounds().0, 270.);
    }

    #[test]
    fn another_machines_settings_are_listed_in_words() {
        let import = for_m2();
        assert_eq!(
            import.notes,
            opened().notes,
            "settings are not raw notes too"
        );
        let machine = import.machine.unwrap();
        let list = |settings: &[crate::xs_machine::LeftSetting]| -> Vec<String> {
            let line = |s: &crate::xs_machine::LeftSetting| {
                format!("{}: {}", s.label, s.values.join(", "))
            };
            settings.iter().map(line).collect()
        };
        assert_eq!(
            list(&machine.unused),
            [
                "Air pump strength: 100%",
                "Power control: Dynamic",
                "Lowest power: 15%"
            ]
        );
        assert_eq!(
            list(&machine.not_imported),
            ["Outline after engraving: On"],
            "a setting that is off is not listed"
        );
        assert_eq!(machine.laser.as_deref(), Some("10 W blue laser"));
        // Each value once, as it was imported.
        let chosen: Vec<_> = (machine.to_test.iter())
            .map(|c| (c.operation.as_str(), c.power_percent, c.speed_mm_s))
            .collect();
        assert!(chosen.contains(&("Cut", 85., 10.)), "{chosen:?}");
        assert!(chosen.contains(&("Image", 40., 300.)), "{chosen:?}");
        assert_eq!(chosen.iter().filter(|c| c.0 == "Score").count(), 1);
    }
}
