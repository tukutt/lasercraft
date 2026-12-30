//! Open Bambu Suite `.lac` laser projects: each plate becomes a sheet, with its
//! outlines, pictures, tabs and the Cut, Score, Engrave or Image settings of its
//! material. Anything else is skipped and named in the returned notes. The format
//! was worked out from files, see `docs/design/lac-import.md`.
use crate::{
    compound::{CompoundOutline, OutlineContour},
    corners::RectangleCorners,
    curves::CurveTransform,
    design::{Design, DesignError, DesignSheet, MAX_SHEETS, normalize_sheet_name},
    hand_tabs,
    material_context::{LaserModule, ProfileOrigin, VectorAssignment, VectorOperation},
    model::{
        Document, DocumentError, GroupMember, MAX_GROUP_DEPTH, MAX_SHAPES, Point, Shape,
        ShapeGroup, TabPlacement, normalize_project_name,
    },
    output::{OutputScope, OutputScopeState},
    project::ProjectError,
    raster::{self, BitmapMode, EngraveSettings, RasterAssetRef},
    raster_preprocess::{preprocess_affine, target_dimensions},
    svg_import::ImportWarnings,
    xs_machine::OtherMachine,
};
use kurbo::{Affine, BezPath, ParamCurve, PathEl, PathSeg};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::{Cursor, Read};

pub const MAX_LAC_BYTES: usize = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
/// The drawing, the plates, and one material's process settings, unpacked.
const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SETTINGS_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PROCESS_BYTES: u64 = 1024 * 1024;
const MAX_PROCESS_FILES: usize = 64;
/// Objects and groups visited, however often a group is repeated.
const MAX_VISITS: usize = 1 << 18;
/// Path elements in all, however often a path is repeated.
const MAX_ELEMENTS: usize = 1 << 20;
/// Pictures are only made smaller down to this many pixels per cm.
const KEPT_PIXELS_PER_CM: f64 = 100.;

/// Jobs are written to a micrometre: what is smaller draws nothing.
const NOTHING_MM: f64 = 0.002;

const SCORE_LAYER: u8 = 1;
const CUT_LAYER: u8 = 2;
const FILL_LAYER: u8 = 10;

const UNKNOWN_SETTINGS: &str = "Objects whose settings are missing, damaged or for another tool were imported with Output off: check them before turning Output on";
const OUT_OF_RANGE: &str = "Settings outside Lasercraft's ranges were left at the defaults";
const GEOMETRY: &str = "its geometry can't be read";
const UNREADABLE: &str = "its image can't be read";
const TOO_LARGE: &str = "the project's pictures are too large";

/// An opened project and plain-language notes on what was skipped.
pub struct LacImport {
    pub design: Design,
    pub notes: Vec<String>,
    pub machine: OtherMachine,
}

#[derive(Deserialize)]
struct Model {
    canvas_list: Vec<Canvas>,
}
#[derive(Deserialize)]
struct Canvas {
    index: i64,
    #[serde(default)]
    obj_list: Vec<Object>,
}
#[derive(Deserialize)]
struct Object {
    obj_id: u64,
    #[serde(rename = "type")]
    kind: String,
    name: Option<String>,
    path_data: Option<String>,
    #[serde(default)]
    components: Vec<Component>,
    result_setting: Option<ResultSetting>,
    #[serde(default)]
    start_x: f64,
    #[serde(default)]
    start_y: f64,
    #[serde(default)]
    width: f64,
    #[serde(default)]
    height: f64,
    file_name: Option<String>,
    image_settings: Option<ImageSettings>,
    tab: Option<Tab>,
}
#[derive(Deserialize)]
struct Component {
    obj_id: u64,
    transform: String,
}
#[derive(Deserialize)]
struct ResultSetting {
    path_data: Option<String>,
}
#[derive(Deserialize)]
struct ImageSettings {
    image_adjustment: Option<bool>,
    #[serde(default)]
    brightness_adjust: f64,
    #[serde(default)]
    contrast_adjust: f64,
    filtering_type: Option<String>,
    img_mode: Option<String>,
}
#[derive(Deserialize)]
struct Tab {
    tab_config: Option<TabConfig>,
    tab_points: Option<String>,
}
#[derive(Deserialize)]
struct TabConfig {
    config_size: Option<f64>,
    config_power: Option<f64>,
}

#[derive(Deserialize)]
struct Plates {
    canvas_settings: Vec<CanvasPlates>,
    project_settings: Option<ProjectSettings>,
}
#[derive(Deserialize)]
struct ProjectSettings {
    machine_settings_name: Option<String>,
}
#[derive(Deserialize)]
struct CanvasPlates {
    index: i64,
    #[serde(default)]
    making_batch_list: Vec<Batch>,
    #[serde(default)]
    object_settings: Vec<ObjectSettings>,
}
#[derive(Deserialize)]
struct Batch {
    material_name: Option<String>,
    material_settings_name: Option<String>,
    batch_settings: Option<BatchSettings>,
    #[serde(default)]
    making_plate_list: Vec<Plate>,
}
#[derive(Deserialize)]
struct BatchSettings {
    processing_mode: Option<String>,
}
#[derive(Deserialize)]
struct Plate {
    #[serde(default)]
    components: Vec<Component>,
    #[serde(default)]
    plate_mirror: bool,
}
/// The process of an object, with what it changes in its material's settings
/// under the name of the process.
#[derive(Deserialize)]
struct ObjectSettings {
    obj_id: u64,
    process_type: Option<String>,
    #[serde(flatten)]
    changes: Map<String, Value>,
}

fn not_lac() -> DesignError {
    DesignError::Project(ProjectError::Document(DocumentError::Invalid(
        "This file isn't a Bambu Suite laser project, or it is damaged".into(),
    )))
}

fn document_error(error: DocumentError) -> DesignError {
    DesignError::Project(ProjectError::Document(error))
}

/// At most `length` characters of a name in the file, on one line.
fn plain(name: Option<&str>, length: usize) -> String {
    (name.unwrap_or("").chars())
        .filter(|c| !c.is_control())
        .take(length)
        .collect()
}

fn skipped(object: &Object, reason: &str) -> String {
    let name = plain(object.name.as_deref(), 80);
    format!("Object \"{name}\" was skipped: {reason}")
}

struct Archive<'a> {
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    names: HashMap<String, usize>,
}
impl<'a> Archive<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, DesignError> {
        // Counted before the zip reader makes room for each of them.
        let entries = || bytes.windows(4).filter(|w| *w == b"PK\x01\x02").count();
        if bytes.len() > MAX_LAC_BYTES || entries() > MAX_ENTRIES {
            return Err(DesignError::ResourceLimit);
        }
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| not_lac())?;
        let mut names = HashMap::new();
        for i in 0..zip.len() {
            if let Ok(entry) = zip.by_index_raw(i)
                && let Ok(name) = entry.name()
            {
                names.insert(name.into_owned(), i);
            }
        }
        Ok(Self { zip, names })
    }
    /// A file of the archive: `None` when it is missing or damaged, refused
    /// when it unpacks to more than `limit`.
    fn read(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>, DesignError> {
        let Some(&index) = self.names.get(name) else {
            return Ok(None);
        };
        let Ok(entry) = self.zip.by_index(index) else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        let read = entry.take(limit + 1).read_to_end(&mut bytes);
        if bytes.len() as u64 > limit {
            return Err(DesignError::ResourceLimit);
        }
        Ok(read.is_ok().then_some(bytes))
    }
    fn json<T: serde::de::DeserializeOwned>(
        &mut self,
        name: &str,
        limit: u64,
    ) -> Result<T, DesignError> {
        let bytes = self.read(name, limit)?.ok_or_else(not_lac)?;
        serde_json::from_slice(&bytes).map_err(|_| not_lac())
    }
}

/// Six numbers in the order of an SVG matrix.
fn affine(text: &str) -> Option<Affine> {
    let numbers = text.split_whitespace().map(|n| n.parse().ok());
    let numbers: Vec<f64> = numbers.take(7).collect::<Option<_>>()?;
    let coefficients: [f64; 6] = numbers.try_into().ok()?;
    let finite = coefficients.iter().all(|n| n.is_finite());
    finite.then(|| Affine::new(coefficients))
}

/// An object of a plate, by its place among the plate's leaves, or a group.
enum Node {
    Leaf(usize),
    Group(Vec<Node>),
}

struct Leaf<'a> {
    object: &'a Object,
    transform: Affine,
}

/// Finds the objects of a plate through the groups that hold them.
struct Walk<'a, 'n> {
    objects: &'n HashMap<u64, &'a Object>,
    visits: &'n mut usize,
    notes: &'n mut ImportWarnings,
    leaves: Vec<Leaf<'a>>,
}
impl Walk<'_, '_> {
    fn group(
        &mut self,
        components: &[Component],
        transform: Affine,
        depth: usize,
    ) -> Result<Vec<Node>, DesignError> {
        let mut nodes = Vec::new();
        for component in components {
            *self.visits += 1;
            if *self.visits > MAX_VISITS || depth > MAX_GROUP_DEPTH {
                return Err(DesignError::ResourceLimit);
            }
            let object = self.objects.get(&component.obj_id).copied();
            let Some((object, own)) = object.zip(affine(&component.transform)) else {
                self.notes
                    .note("Objects that are missing or damaged in the file were skipped");
                continue;
            };
            let transform = transform * own;
            if object.kind == "AttachedGroup" {
                let inside = self.group(&object.components, transform, depth + 1)?;
                if !inside.is_empty() {
                    nodes.push(Node::Group(inside));
                }
            } else {
                nodes.push(Node::Leaf(self.leaves.len()));
                self.leaves.push(Leaf { object, transform });
            }
        }
        Ok(nodes)
    }
}

/// Adds the groups of `nodes`, whose leaves became the shapes `ids`, and
/// returns the members left at this level.
fn grouped(nodes: &[Node], ids: &[Option<u64>], groups: &mut Vec<ShapeGroup>) -> Vec<GroupMember> {
    let mut members = Vec::new();
    for node in nodes {
        match node {
            Node::Leaf(index) => members.extend(ids[*index].map(|id| GroupMember::Shape { id })),
            Node::Group(inside) => {
                let inside = grouped(inside, ids, groups);
                if !inside.is_empty() {
                    let id = groups.len() as u64 + 1;
                    groups.push(ShapeGroup {
                        id,
                        members: inside,
                    });
                    members.push(GroupMember::Group { id });
                }
            }
        }
    }
    members
}

/// The machine a project names, such as `Bambu Lab H2S-10W`, and its laser's
/// power.
fn made_for(printer: &str) -> (&str, Option<f64>) {
    let split = printer.rsplit_once('-').and_then(|(name, power)| {
        let power = power.strip_suffix('W')?.parse::<f64>().ok()?;
        (power.is_finite() && power > 0.).then_some((name, Some(power)))
    });
    match printer {
        "" => ("Bambu Lab", None),
        _ => split.unwrap_or((printer, None)),
    }
}

/// Open a project, made for another machine. Its power and speed are only used
/// when that machine's laser is as powerful as `laser`, the owner's, and left
/// behind when that one is not known.
pub fn import_lac(
    bytes: &[u8],
    name: Option<&str>,
    laser: Option<LaserModule>,
) -> Result<LacImport, DesignError> {
    let mut archive = Archive::open(bytes)?;
    let model: Model = archive.json("2D/2dmodel.json", MAX_MODEL_BYTES)?;
    let plates: Plates = archive.json("Metadata2D/project_settings.json", MAX_SETTINGS_BYTES)?;
    let printer = (plates.project_settings.as_ref())
        .and_then(|settings| settings.machine_settings_name.as_deref())
        .unwrap_or("")
        .trim();
    let (machine_name, power_w) = made_for(printer);
    let same_power =
        power_w.is_some() && power_w == laser.and_then(|laser| laser.code().parse().ok());
    let mut machine = OtherMachine {
        name: plain(Some(machine_name), 40),
        known: true,
        laser: power_w.map(|power| format!("{power} W laser")),
        settings_left: !same_power,
        ..Default::default()
    };
    let processes = processes(&mut archive, printer)?;

    // Every plate is read before any picture, to know what they weigh together.
    let mut notes = ImportWarnings::default();
    let mut read = Vec::new();
    let mut visits = 0;
    let mut pictures: HashMap<&str, f64> = HashMap::new();
    for (canvas_index, canvas) in plates.canvas_settings.iter().enumerate() {
        let objects: HashMap<u64, &Object> = (model.canvas_list.iter())
            .filter(|drawn| drawn.index == canvas.index)
            .flat_map(|drawn| &drawn.obj_list)
            .map(|object| (object.obj_id, object))
            .collect();
        for batch in &canvas.making_batch_list {
            for plate in &batch.making_plate_list {
                if read.len() == MAX_SHEETS {
                    notes.note("Plates past the sheet limit were skipped");
                    continue;
                }
                let mut walk = Walk {
                    objects: &objects,
                    visits: &mut visits,
                    notes: &mut notes,
                    leaves: Vec::new(),
                };
                let mut nodes = walk.group(&plate.components, Affine::IDENTITY, 1)?;
                let leaves = walk.leaves;
                // A group round the whole plate would only be in the way.
                if let [Node::Group(inside)] = &mut nodes[..] {
                    nodes = std::mem::take(inside);
                }
                for Leaf { object, .. } in &leaves {
                    if let Some(file) = &object.file_name {
                        pictures.insert(file, object.width * object.height * 4.);
                    }
                }
                read.push((canvas_index, batch, plate, nodes, leaves));
            }
        }
    }
    let settings: Vec<HashMap<u64, &ObjectSettings>> = (plates.canvas_settings.iter())
        .map(|canvas| (canvas.object_settings.iter()).map(|own| (own.obj_id, own)))
        .map(Iterator::collect)
        .collect();
    let mut reader = Reader {
        archive,
        halve: pictures.values().sum::<f64>() > raster::MAX_DOCUMENT_RGBA as f64,
        pictures: HashMap::new(),
        rgba: 0,
        encoded: 0,
        elements: 0,
        same_power,
        notes,
        to_move: Vec::new(),
        to_turn: Vec::new(),
        too_wide: Vec::new(),
        open_tabs: Vec::new(),
        lost_tabs: Vec::new(),
    };
    let mut sheets = Vec::new();
    for (canvas_index, batch, plate, nodes, leaves) in read {
        let id = sheets.len() as u64 + 1;
        let material = plain(batch.material_name.as_deref(), 80);
        let name = normalize_sheet_name(&match material.trim() {
            "" => id.to_string(),
            material => format!("{id} · {material}"),
        })
        .map_err(document_error)?;
        if plate.plate_mirror {
            reader.notes.note(format!(
                "Sheet \"{name}\" is marked as mirrored in the file and was not mirrored: compare it with the author's pictures"
            ));
        }
        let mode = (batch.batch_settings.as_ref()).and_then(|s| s.processing_mode.as_deref());
        let flat = mode.is_none_or(|mode| mode == "PLANE");
        if !flat {
            reader.notes.note(format!(
                "Sheet \"{name}\" isn't meant for flat material: it was opened with Output off"
            ));
        }
        let material = (batch.material_settings_name.as_deref()).or(batch.material_name.as_deref());
        let sheet = Sheet {
            id,
            name: &name,
            flat,
            process: (processes.iter())
                .find(|file| lists(file, "compatible_materials", material.unwrap_or(""))),
            settings: &settings[canvas_index],
        };
        let document = reader.sheet(&sheet, &nodes, &leaves, &mut machine)?;
        sheets.push(DesignSheet {
            id,
            name,
            processing_defaults: VectorAssignment::defaults(0),
            document,
        });
    }
    if sheets.is_empty() {
        return Err(not_lac());
    }
    Ok(LacImport {
        design: Design {
            format: crate::design::DESIGN_FORMAT.to_owned(),
            version: crate::design::DESIGN_VERSION,
            name: name.and_then(|name| normalize_project_name(name).ok()),
            active_sheet_id: 1,
            sheets,
        },
        notes: reader.messages(),
        machine,
    })
}

/// Whether the list `key` of a process file holds `name`.
fn lists(file: &Value, key: &str, name: &str) -> bool {
    (file[key].as_array()).is_some_and(|names| names.iter().any(|n| n == name))
}

/// The process settings of the project's materials on its machine.
fn processes(archive: &mut Archive, printer: &str) -> Result<Vec<Value>, DesignError> {
    let mut names: Vec<String> = (archive.names.keys())
        .filter(|name| name.starts_with("Metadata2D/") && name.ends_with(".config"))
        .cloned()
        .collect();
    names.sort_unstable();
    let mut processes = Vec::new();
    for name in names.iter().take(MAX_PROCESS_FILES) {
        let bytes = archive.read(name, MAX_PROCESS_BYTES)?.unwrap_or_default();
        if let Ok(file) = serde_json::from_slice::<Value>(&bytes)
            && lists(&file, "compatible_printers", printer)
        {
            processes.push(file);
        }
    }
    Ok(processes)
}

struct Sheet<'a> {
    id: u64,
    name: &'a str,
    /// The plate is flat, not a round object.
    flat: bool,
    process: Option<&'a Value>,
    settings: &'a HashMap<u64, &'a ObjectSettings>,
}
impl<'a> Sheet<'a> {
    /// The process of an object and its settings: the material's, then those
    /// changed for the object.
    fn process(&self, object: &Object) -> Option<(&'a str, Map<String, Value>)> {
        let own = self.settings.get(&object.obj_id)?;
        let kind = own.process_type.as_deref()?;
        let mut values = (self.process)
            .and_then(|process| process[kind].as_object().cloned())
            .unwrap_or_default();
        if let Some(changes) = own.changes.get(kind).and_then(Value::as_object) {
            values.extend(changes.clone());
        }
        Some((kind, values))
    }
}

/// Where the tabs of an object are, in its own coordinates.
#[derive(Default)]
struct Tabs {
    points: Vec<kurbo::Point>,
    /// Lines that do not agree with the path.
    unreadable: usize,
    /// Those on lines that do not close, which cannot hold a tab here.
    open: usize,
}

struct Reader<'a> {
    archive: Archive<'a>,
    /// The project's pictures are too large together: halve the finest.
    halve: bool,
    pictures: HashMap<(String, bool), Result<RasterAssetRef, &'static str>>,
    rgba: usize,
    encoded: usize,
    elements: usize,
    same_power: bool,
    notes: ImportWarnings,
    /// Sheets whose pictures leave the head no room to turn round, unless the
    /// sheet is moved, or turned and moved, or even then.
    to_move: Vec<u64>,
    to_turn: Vec<u64>,
    too_wide: Vec<u64>,
    /// Tabs left out, by sheet: on lines that do not close, or not placed.
    open_tabs: Vec<(u64, usize)>,
    lost_tabs: Vec<(u64, usize)>,
}

impl Reader<'_> {
    /// The notes, those that decide whether a sheet can be cut first.
    fn messages(&self) -> Vec<String> {
        let sheets = |ids: &[u64]| {
            let ids: Vec<_> = ids.iter().map(u64::to_string).collect();
            ids.join(", ")
        };
        let counts = |tabs: &[(u64, usize)]| {
            let tabs: Vec<_> = tabs.iter().map(|(id, n)| format!("{id} ({n})")).collect();
            tabs.join(", ")
        };
        let mut messages = Vec::new();
        if !self.to_move.is_empty() {
            messages.push(format!(
                "Sheets to move away from the left or right edge of the bed before processing: {}. Their pictures need 10 mm there for the head to turn round",
                sheets(&self.to_move)
            ));
        }
        if !self.to_turn.is_empty() {
            messages.push(format!(
                "Sheets to turn by 90° and put in the middle of the bed before processing: {}. Their pictures come closer than 10 mm to the left or right edge, where the head needs room to turn round",
                sheets(&self.to_turn)
            ));
        }
        if !self.too_wide.is_empty() {
            messages.push(format!(
                "Sheets whose pictures are too large to engrave on this bed: {}. The head needs 10 mm on the left and right to turn round. The rest can be processed with Output off on the pictures",
                sheets(&self.too_wide)
            ));
        }
        if !self.open_tabs.is_empty() {
            messages.push(format!(
                "Tabs missing on sheets: {}. They are on lines that do not close, so their parts can fall or tip up during the cut",
                counts(&self.open_tabs)
            ));
        }
        if !self.lost_tabs.is_empty() {
            messages.push(format!(
                "Tabs that could not be read or placed on sheets: {}. Their parts can fall or tip up during the cut",
                counts(&self.lost_tabs)
            ));
        }
        messages.extend(self.notes.messages());
        messages
    }

    fn sheet(
        &mut self,
        sheet: &Sheet,
        nodes: &[Node],
        leaves: &[Leaf],
        machine: &mut OtherMachine,
    ) -> Result<Document, DesignError> {
        let name = sheet.name;
        let mut document = Document::default();
        let mut shapes = Vec::with_capacity(leaves.len());
        for leaf in leaves {
            shapes.push(self.shape(leaf)?);
        }
        // What the pictures of the sheet burn.
        let mut burnt: Option<kurbo::Rect> = None;
        let over_edge = machine.sheets.len();
        let block = shapes.iter_mut().flatten().map(|(shape, _)| shape);
        machine.place(name, block.collect());
        let mut ids = vec![None; leaves.len()];
        let mut disabled = Vec::new();
        let (mut open_tabs, mut lost_tabs, mut left_out) = (0, 0, 0);
        // One size and power of tab for the sheet, so that its cuts share their
        // settings and follow their layer.
        let mut tab: Option<(f64, f64)> = None;
        for ((leaf, shape), sheet_id) in leaves.iter().zip(shapes).zip(&mut ids) {
            let (mut shape, tabs) = match shape {
                Ok(shape) => shape,
                Err(note) => {
                    self.notes.note(note);
                    continue;
                }
            };
            if document.shapes.len() == MAX_SHAPES {
                self.notes
                    .note("Objects past the 100,000 object limit were skipped");
                break;
            }
            let id = document.shapes.len() as u64 + 1;
            shape.set_id(id);
            let process = sheet.process(leaf.object);
            let mut known = false;
            if let (Shape::Bitmap { engrave, .. }, Some((kind, values))) = (&mut shape, &process) {
                known = *kind == "LaserImageEngrave"
                    && self.engrave(engrave, leaf.object.image_settings.as_ref(), values);
            }
            if known {
                match self.burnt(&mut shape) {
                    Ok(area) => burnt = area.map(|a| burnt.map_or(a, |b| b.union(a))).or(burnt),
                    Err(reason) => {
                        self.notes.note(skipped(leaf.object, reason));
                        continue;
                    }
                }
            }
            let mut trial = Document::default();
            trial.shapes.push(shape.clone());
            trial.initialize_vector_bindings();
            if let (Some(binding), Some((kind, values))) =
                (trial.processing_settings.first_mut(), &process)
            {
                known = self.vector(binding, kind, values);
            }
            if trial.validate().is_err() {
                self.notes.note(
                    "Objects outside the work area or with geometry Lasercraft can't draw were skipped",
                );
                left_out += 1;
                continue;
            }
            if let Some(binding) = trial.processing_settings.first_mut()
                && binding.active_operation == VectorOperation::Cut
            {
                let own = shape.transform().affine();
                let points: Vec<Point> = (tabs.points.iter())
                    .map(|&point| own * point)
                    .map(|p| Point { x: p.x, y: p.y })
                    .collect();
                open_tabs += tabs.open;
                lost_tabs += tabs.unreadable;
                match hand_tabs::place(&shape, &points) {
                    Ok(anchors) => binding.hand_tabs = anchors,
                    Err(_) => lost_tabs += points.len(),
                }
                if !binding.hand_tabs.is_empty() {
                    let next = self.tab(leaf.object);
                    if tab.is_some_and(|tab| tab.0 != next.0) {
                        self.notes.note_once(
                            "Tabs of different sizes on one sheet were all given the largest size",
                        );
                    }
                    tab = Some(tab.map_or(next, |tab| (tab.0.max(next.0), tab.1.min(next.1))));
                }
            }
            if known && let Some((_, values)) = &process {
                machine.left(&self.other_settings(values), &[]);
                if self.same_power {
                    machine.chosen(&shape, trial.processing_settings.first());
                }
            }
            document.shapes.push(shape);
            document
                .processing_settings
                .extend(trial.processing_settings);
            *sheet_id = Some(id);
            if !known {
                self.notes.note_once(UNKNOWN_SETTINGS);
            }
            if !known || !sheet.flat {
                disabled.push(id);
            }
        }
        if let Some((size, power)) = tab {
            for binding in &mut document.processing_settings {
                if binding.active_operation == VectorOperation::Cut {
                    let options = &mut binding.cut.settings.cut_options;
                    options.tabs_enabled = true;
                    options.tab_placement = TabPlacement::Placed;
                    options.tab_size_mm = size;
                    options.tab_power_percent = power;
                }
            }
        }
        self.open_tabs
            .extend((open_tabs > 0).then_some((sheet.id, open_tabs)));
        self.lost_tabs
            .extend((lost_tabs > 0).then_some((sheet.id, lost_tabs)));
        if let Some(burnt) = burnt
            && let Some(block) = (document.shapes.iter())
                .map(|shape| shape.bounds())
                .map(|(x, y, w, h)| kurbo::Rect::new(x, y, x + w, y + h))
                .reduce(|a, b| a.union(b))
            && (burnt.x0 < raster::RUN_UP_MM || burnt.x1 > document.width_mm - raster::RUN_UP_MM)
        {
            // Whether the block can slide along one side of the bed until its
            // pictures have their room, all of it still on the bed.
            let slides = |burnt: (f64, f64), block: (f64, f64), bed: f64| {
                let least = (raster::RUN_UP_MM - burnt.0).max(-block.0);
                least <= (bed - raster::RUN_UP_MM - burnt.1).min(bed - block.1)
            };
            let across = slides(
                (burnt.x0, burnt.x1),
                (block.x0, block.x1),
                document.width_mm,
            );
            // Turned, what was its height lies along the width.
            let turned = slides(
                (burnt.y0, burnt.y1),
                (block.y0, block.y1),
                document.width_mm,
            ) && block.width() <= document.height_mm;
            let sheets = if across {
                &mut self.to_move
            } else if turned {
                &mut self.to_turn
            } else {
                &mut self.too_wide
            };
            sheets.push(sheet.id);
        }
        grouped(nodes, &ids, &mut document.groups);
        if !disabled.is_empty() {
            document.output_scopes.push(OutputScopeState {
                scope: OutputScope::PRIMARY,
                disabled_shape_ids: disabled,
            });
        }
        // Cuts run after everything else, whatever the file lists first.
        document.list_layers();
        document
            .layers
            .sort_by_key(|entry| entry.layer == CUT_LAYER);
        if let Some(over_edge) = machine.sheets.get_mut(over_edge) {
            over_edge.left_out = left_out;
            over_edge.over_edge = (document.shapes.iter())
                .filter(|shape| document.past_edge(shape, 0.))
                .count();
        }
        document.validate().map_err(document_error)?;
        Ok(document)
    }

    /// The size and power of an object's tabs. For a laser of another power they
    /// are left uncut.
    fn tab(&self, object: &Object) -> (f64, f64) {
        let config = (object.tab.as_ref()).and_then(|tab| tab.tab_config.as_ref());
        let size = config.and_then(|config| config.config_size).unwrap_or(0.5);
        let power = config
            .and_then(|config| config.config_power)
            .filter(|_| self.same_power)
            .unwrap_or(0.);
        (size.clamp(0.1, 10.), power.clamp(0., 100.))
    }

    /// An object as a shape with its tabs, or a note on why it was skipped.
    fn shape(&mut self, leaf: &Leaf) -> Result<Result<(Shape, Tabs), String>, DesignError> {
        let object = leaf.object;
        let skipped = |reason: &str| skipped(object, reason);
        let data = match object.kind.as_str() {
            "PathObject" | "MultiLineObject" | "TextObject" => object.path_data.as_deref(),
            // The outline of the bent text, not the text and arc it is made from.
            "CurvedTextGroup" => {
                (object.result_setting.as_ref()).and_then(|result| result.path_data.as_deref())
            }
            "RectObject" => {
                let place = Affine::translate((object.start_x, object.start_y));
                let Ok(transform) = CurveTransform::from_affine(leaf.transform * place) else {
                    return Ok(Err(skipped(GEOMETRY)));
                };
                let (width, height) = (object.width, object.height);
                let shape = Shape::Rectangle {
                    id: 1,
                    reflection: Default::default(),
                    corners: RectangleCorners::default(),
                    x: 0.,
                    y: 0.,
                    width,
                    height,
                    transform,
                };
                let mut path = BezPath::new();
                path.move_to((0., 0.));
                path.line_to((width, 0.));
                path.line_to((width, height));
                path.line_to((0., height));
                path.close_path();
                return Ok(Ok((shape, Self::tabs(object, &path))));
            }
            "RasterImage" => return Ok(self.picture(leaf).map_err(skipped)),
            kind => {
                let kind = plain(Some(kind), 40);
                return Ok(Err(format!(
                    "Objects of type {kind} aren't supported and were skipped"
                )));
            }
        };
        let Some(Ok(path)) = data.map(BezPath::from_svg) else {
            return Ok(Err(skipped(GEOMETRY)));
        };
        self.elements += path.elements().len();
        if self.elements > MAX_ELEMENTS {
            return Err(DesignError::ResourceLimit);
        }
        // Points left behind among the lines draw nothing and stop the job.
        let drawn = |contour: &OutlineContour| {
            let ends = contour.segments.iter().map(|segment| segment.to());
            let mut ends = ends.map(|p| leaf.transform * kurbo::Point::new(p.x, p.y));
            let start = leaf.transform * kurbo::Point::new(contour.start.x, contour.start.y);
            ends.any(|end| start.distance(end) > NOTHING_MM)
        };
        let outline = (crate::path_ops::path_contours(&path).ok())
            .map(|contours| CompoundOutline {
                contours: contours.into_iter().filter(drawn).collect(),
            })
            .filter(|outline| outline.contours.is_empty() || outline.validate().is_ok());
        let transform = CurveTransform::from_affine(leaf.transform).ok();
        let Some((outline, transform)) = outline.zip(transform) else {
            return Ok(Err(skipped(GEOMETRY)));
        };
        if outline.contours.is_empty() {
            return Ok(Err(skipped("it draws nothing")));
        }
        let shape = Shape::Outline {
            id: 1,
            outline,
            transform,
        };
        Ok(Ok((shape, Self::tabs(object, &path))))
    }

    /// Each line of `tab_points` names a piece of the path twice, by its number
    /// among the path's commands and by its number among the pieces alone, then
    /// says how far along the piece the tab is. The fourth number is 0 or 1; the
    /// program draws both alike. A line that does not agree with the path is
    /// left out.
    fn tabs(object: &Object, path: &BezPath) -> Tabs {
        let text = (object.tab.as_ref()).and_then(|tab| tab.tab_points.as_deref());
        let text = text.unwrap_or("").trim();
        if text.is_empty() {
            return Tabs::default();
        }
        // The piece each command draws, with the number of its outline from 1.
        let mut pieces: Vec<Option<(usize, PathSeg)>> = Vec::new();
        let mut closed: Vec<bool> = Vec::new();
        let (mut start, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
        for element in path.elements() {
            let piece = match *element {
                PathEl::MoveTo(to) => {
                    closed.push(false);
                    (start, last) = (to, to);
                    pieces.push(None);
                    continue;
                }
                PathEl::LineTo(to) => PathSeg::Line(kurbo::Line::new(last, to)),
                PathEl::QuadTo(a, to) => PathSeg::Quad(kurbo::QuadBez::new(last, a, to)),
                PathEl::CurveTo(a, b, to) => PathSeg::Cubic(kurbo::CubicBez::new(last, a, b, to)),
                PathEl::ClosePath => PathSeg::Line(kurbo::Line::new(last, start)),
            };
            last = piece.end();
            if let Some(closed) = closed.last_mut() {
                *closed = last == start;
            }
            pieces.push(Some((closed.len(), piece)));
        }
        let read = |line: &str| -> Option<(usize, kurbo::Point)> {
            let fields: Vec<&str> = line.split_whitespace().take(5).collect();
            let [command, piece, along, _] = fields[..] else {
                return None;
            };
            let (command, piece): (usize, usize) = (command.parse().ok()?, piece.parse().ok()?);
            let along = along.parse().ok().filter(|t| (0.0..=1.0).contains(t))?;
            let (outline, segment) = pieces.get(command).copied().flatten()?;
            (command.checked_sub(outline) == Some(piece)).then(|| (outline, segment.eval(along)))
        };
        let mut tabs = Tabs::default();
        for line in text.lines() {
            match read(line) {
                Some((outline, point)) if closed.get(outline.wrapping_sub(1)) == Some(&true) => {
                    tabs.points.push(point);
                }
                Some(_) => tabs.open += 1,
                None => tabs.unreadable += 1,
            }
        }
        tabs
    }

    /// A picture, whose transform goes from its pixels to millimetres.
    fn picture(&mut self, leaf: &Leaf) -> Result<(Shape, Tabs), &'static str> {
        let file = leaf.object.file_name.as_deref().ok_or(UNREADABLE)?;
        let [a, b, c, d, ..] = leaf.transform.as_coeffs();
        let pixels_per_cm = 10. / a.hypot(b).max(c.hypot(d));
        // With a margin, for a scale written with few digits.
        let halve = self.halve && pixels_per_cm > 1.99 * KEPT_PIXELS_PER_CM;
        let key = (file.to_owned(), halve);
        if !self.pictures.contains_key(&key) {
            let picture = if self.pictures.len() < raster::MAX_ASSETS {
                self.load(file, halve)
            } else {
                Err("the project has too many pictures")
            };
            self.pictures.insert(key.clone(), picture);
        }
        let asset = self.pictures[&key].clone()?;
        if halve {
            self.notes.note_once(
                "The pictures are too large together: the finest now have half as many pixels each way, still at least 100 per cm",
            );
        }
        let size = Affine::scale(if halve { 2. } else { 1. });
        let shape = Shape::Bitmap {
            id: 1,
            asset,
            transform: CurveTransform::from_affine(leaf.transform * size).map_err(|_| GEOMETRY)?,
            engrave: EngraveSettings::default(),
        };
        Ok((shape, Tabs::default()))
    }

    fn load(&mut self, file: &str, halve: bool) -> Result<RasterAssetRef, &'static str> {
        let why = |error| match error {
            raster::RasterError::ResourceLimit => TOO_LARGE,
            _ => UNREADABLE,
        };
        let path = format!("2D/Objects/{file}");
        let bytes = (self.archive.read(&path, raster::MAX_ENCODED_BYTES as u64))
            .map_err(|_| TOO_LARGE)?
            .ok_or("its image is missing")?;
        let png = if halve {
            let most = 4 * raster::MAX_PIXELS as u64;
            let picture = raster::decode_still(&bytes, raster::MAX_PIXELS, most)
                .map_err(why)?
                .into_rgba8();
            let (width, height) = picture.dimensions();
            let half = half(picture.as_raw(), width as usize);
            drop(picture);
            let png = raster::encode_png(width.div_ceil(2), height.div_ceil(2), &half);
            png.map_err(why)?.into()
        } else {
            raster::canonical_import_png(&bytes).map_err(why)?
        };
        let (width, height) = raster::inspect_png(&png).map_err(why)?;
        let rgba = self.rgba + width as usize * height as usize * 4;
        let encoded = self.encoded + png.len();
        if rgba > raster::MAX_DOCUMENT_RGBA || encoded > raster::MAX_DOCUMENT_ENCODED {
            return Err(TOO_LARGE);
        }
        let asset = RasterAssetRef::new(raster::decode_png(&png).map_err(why)?);
        (self.rgba, self.encoded) = (rgba, encoded);
        Ok(asset)
    }

    /// The power, speed and passes of a process; `None` when they were chosen
    /// for a laser of another power, `Err` when the file does not say them.
    fn strength(&self, values: &Map<String, Value>) -> Result<Option<(f64, f64, u8)>, ()> {
        if !self.same_power {
            return Ok(None);
        }
        let get = |key: &str| values.get(key).and_then(Value::as_f64);
        let passes = get("number_of_passes").map_or(1, |passes| passes as u8);
        let (power, speed) = get("max_power").zip(get("speed")).ok_or(())?;
        Ok(Some((power, speed, passes)))
    }

    /// Gives an object its operation and settings; false when they are unknown.
    fn vector(
        &mut self,
        binding: &mut VectorAssignment,
        kind: &str,
        values: &Map<String, Value>,
    ) -> bool {
        (binding.active_operation, binding.layer) = match kind {
            "LaserLineCut" => (VectorOperation::Cut, CUT_LAYER),
            "LaserLineEngrave" => (VectorOperation::Score, SCORE_LAYER),
            "LaserFillEngrave" => (VectorOperation::Fill, FILL_LAYER),
            _ => return false,
        };
        let (power, speed, passes) = match self.strength(values) {
            Ok(Some(strength)) => strength,
            Ok(None) => return true,
            Err(()) => return false,
        };
        let before = binding.clone();
        let get = |key: &str| values.get(key).and_then(Value::as_f64);
        if binding.active_operation == VectorOperation::Fill {
            let s = &mut binding.fill.settings;
            (s.power_percent, s.speed_mm_s, s.passes) = (power, speed, passes);
            s.density_lines_per_cm = self.density(values).unwrap_or(s.density_lines_per_cm);
            s.scan_angle_degrees = get("scanning_angle").unwrap_or(s.scan_angle_degrees);
            binding.fill.origin = ProfileOrigin::Custom;
        } else {
            let cuts = binding.active_operation == VectorOperation::Cut;
            let profile = if cuts {
                &mut binding.cut
            } else {
                &mut binding.score
            };
            let s = &mut profile.settings;
            (s.power_percent, s.speed_mm_s, s.passes) = (power, speed, passes);
            if let Some(overcut) = get("overcut").filter(|overcut| cuts && *overcut > 0.) {
                s.cut_options.overcut_enabled = true;
                s.cut_options.overcut_mm = overcut;
            }
            profile.origin = ProfileOrigin::Custom;
        }
        let valid = binding.validate().is_ok();
        if !valid {
            self.notes.note(OUT_OF_RANGE);
            *binding = before;
        }
        valid
    }

    /// Lines per cm, from the distance between two lines.
    fn density(&mut self, values: &Map<String, Value>) -> Option<u16> {
        let interval = values.get("scanning_interval").and_then(Value::as_f64);
        if interval.is_none() {
            self.notes.note_once(
                "The file does not say how close together the engraving lines are: check Lines per cm",
            );
        }
        let lines = (10. / interval?).round();
        (1.0..=300.0).contains(&lines).then_some(lines as u16)
    }

    /// Gives a picture its settings; false when they are unknown.
    fn engrave(
        &mut self,
        engrave: &mut EngraveSettings,
        picture: Option<&ImageSettings>,
        values: &Map<String, Value>,
    ) -> bool {
        let mode = values.get("img_mode").and_then(Value::as_str);
        if let Some(mode) = mode.or_else(|| picture?.img_mode.as_deref()) {
            let mut modes = BitmapMode::ALL.into_iter();
            match modes.find(|known| known.label().eq_ignore_ascii_case(mode)) {
                Some(mode) => engrave.mode = mode,
                None => {
                    let mode = plain(Some(mode), 40);
                    self.notes
                        .note(format!("Image mode {mode} was not imported"));
                }
            }
        }
        // Spelt so in the file.
        engrave.adjust.invert = values.get("negtive_image") == Some(&Value::Bool(true));
        if let Some(picture) = picture
            && picture.image_adjustment != Some(false)
        {
            if (picture.brightness_adjust, picture.contrast_adjust) != (0., 0.) {
                (engrave.adjust.brightness, engrave.adjust.contrast) =
                    tones(picture.brightness_adjust, picture.contrast_adjust);
                self.notes.note_once(
                    "The brightness and contrast of the pictures are close to the author's, not identical: look at Preview",
                );
            }
            if (picture.filtering_type.as_deref()).is_some_and(|filter| filter != "IF_None") {
                self.notes.note_once("Image filters were not imported");
            }
        }
        let before = *engrave;
        match self.strength(values) {
            Ok(Some((power, speed, passes))) => {
                (engrave.power_percent, engrave.speed_mm_s) = (power, speed);
                engrave.passes = passes;
                engrave.density_lines_cm = self.density(values).unwrap_or(engrave.density_lines_cm);
            }
            Ok(None) => {}
            Err(()) => return false,
        }
        let valid = engrave.validate().is_ok();
        if !valid {
            self.notes.note(OUT_OF_RANGE);
            *engrave = before;
        }
        valid
    }

    /// The area a picture burns, with its lines spread out when they are too many
    /// for a job. A picture that burns nothing would stop the job, so it is
    /// refused. `None` for an object that is not a picture.
    fn burnt(&mut self, shape: &mut Shape) -> Result<Option<kurbo::Rect>, &'static str> {
        let Shape::Bitmap {
            asset,
            transform,
            engrave,
            ..
        } = shape
        else {
            return Ok(None);
        };
        let (x, y, width, height) = asset.bounds(*transform).map_err(|_| GEOMETRY)?;
        let pixels = |density| {
            target_dimensions(width, height, density)
                .map_or(u64::MAX, |(w, h)| u64::from(w) * u64::from(h))
        };
        let wanted = engrave.density_lines_cm;
        while engrave.density_lines_cm > 1
            && pixels(engrave.density_lines_cm) > raster::MAX_SCAN_PIXELS
        {
            engrave.density_lines_cm -= 1;
        }
        if engrave.density_lines_cm != wanted {
            self.notes.note(format!(
                "A large picture has {} lines per cm instead of {wanted}, the most a job can hold at its size",
                engrave.density_lines_cm
            ));
        }
        let burnt = preprocess_affine(asset, *transform, *engrave).map_err(|_| GEOMETRY)?;
        let columns = burnt.dimensions().0 as usize;
        let mut area: Option<kurbo::Rect> = None;
        for (row, pixels) in burnt.pixels().chunks(columns).enumerate() {
            // The scan leaves out these lightest greys as well.
            let dark = |&value: &u8| value < 253;
            if let (Some(first), Some(last)) =
                (pixels.iter().position(dark), pixels.iter().rposition(dark))
            {
                let line =
                    kurbo::Rect::new(first as f64, row as f64, last as f64 + 1., row as f64 + 1.);
                area = Some(area.map_or(line, |area| area.union(line)));
            }
        }
        let place = Affine::translate((x, y)) * Affine::scale(engrave.pitch_mm());
        area.map(|area| Some(place.transform_rect_bbox(area)))
            .ok_or("there is nothing to engrave in it")
    }

    /// The settings of a process to name as left behind.
    fn other_settings(&self, values: &Map<String, Value>) -> Map<String, Value> {
        const KEYS: [&str; 11] = [
            "air_assistant",
            "clahe_enable",
            "is_cross_scanning",
            "cut_offset",
            "z_offset",
            "focus_offset",
            "lower_focus_enable",
            "perforation_mode",
            "start_pause_time",
            "end_pause_time",
            "min_power",
        ];
        (KEYS.into_iter())
            .filter(|key| self.same_power || *key != "min_power")
            .filter_map(|key| Some((key.to_owned(), values.get(key)?.clone())))
            .collect()
    }
}

/// The brightness and contrast, from -100 to 100, that come closest to the
/// file's. Measured on the previews the program saves in its files: there a
/// negative brightness multiplies the tones instead of lowering them all alike,
/// which would burn those pictures almost black.
fn tones(brightness: f64, contrast: f64) -> (f64, f64) {
    let share = |percent: f64| percent.clamp(-100., 100.) / 100.;
    let (brightness, contrast) = (share(brightness), share(contrast));
    if brightness >= 0. {
        return (brightness * 100., contrast * 100.);
    }
    // Lasercraft makes (tone + b - 0.5) × slope + 0.5. Wanted here:
    // (tone × kept - 0.5) × (1 + contrast) + 0.5.
    let kept = 1. + brightness;
    let (b, slope) = if kept >= 1. / 3. {
        (0.5 - 0.5 / kept, kept * (1. + contrast))
    } else {
        // Past the end of the scale: keep the lightest tone right.
        let lightest = (kept - 0.5) * (1. + contrast) + 0.5;
        (-1., 1. - 2. * lightest)
    };
    (b * 100., (slope - 1.).clamp(-1., 1.) * 100.)
}

/// A picture with half the pixels each way: each is the average of four, the
/// missing ones of an odd edge being transparent.
fn half(rgba: &[u8], width: usize) -> Vec<u8> {
    let row = width * 4;
    let mut out = Vec::with_capacity(rgba.len() / 4 + row * 2);
    for rows in rgba.chunks(row * 2) {
        for x in (0..row).step_by(8) {
            let mut sum = [0u32; 4];
            for line in rows.chunks(row) {
                for pixel in line[x..(x + 8).min(row)].as_chunks::<4>().0 {
                    let alpha = u32::from(pixel[3]);
                    for (sum, &value) in sum.iter_mut().zip(&pixel[..3]) {
                        *sum += u32::from(value) * alpha;
                    }
                    sum[3] += alpha;
                }
            }
            let [red, green, blue, alpha] = sum;
            for colour in [red, green, blue] {
                out.push((colour + alpha / 2).checked_div(alpha).unwrap_or(0) as u8);
            }
            out.push(((alpha + 2) / 4) as u8);
        }
    }
    out
}

/// A small project in the layout read from real files, with invented artwork.
/// The first plate has a square with a hole and tabs, a rectangle with a tab in
/// a group, bent text, a picture, an open line with a tab, a fill and an object of
/// an unknown type; it lies past the right edge of the bed. The second plate is
/// wider than the bed.
#[cfg(any(test, feature = "test-support"))]
pub fn sample_lac() -> Vec<u8> {
    sample_lac_with(|_, _| {})
}

/// The sample with its three JSON files passed through `edit` by name: `model`,
/// `plates` and `process`. One that becomes null is left out.
#[cfg(any(test, feature = "test-support"))]
pub fn sample_lac_with(edit: impl Fn(&str, &mut Value)) -> Vec<u8> {
    use serde_json::json;
    use std::io::Write;
    let tabs = |points: &str| {
        json!({"tab_config": {"config_size": 0.4, "config_power": 20.0, "config_interval": 10.0,
            "config_type": 0}, "tab_points": points})
    };
    let at = |id: u64, transform: &str| json!({"obj_id": id, "transform": transform});
    let model = json!({"Application": "Bambu Suite", "canvas_list": [{"index": 1, "obj_list": [
        // Commands 0 to 4 and 5 to 9, pieces 0 to 3 and 4 to 7.
        {"obj_id": 1, "type": "PathObject", "name": "part", "tab": tabs("2 1 0.25 1\n8 6 0.5 0\n"),
            "path_data": "M 0 0 L 40 0 L 40 40 L 0 40 Z M 10 10 L 30 10 L 30 30 L 10 30 Z"},
        {"obj_id": 2, "type": "RectObject", "name": "tag", "start_x": 2.0, "start_y": 3.0,
            "width": 20.0, "height": 10.0, "tab": tabs("1 0 0.5 1\n")},
        {"obj_id": 3, "type": "PathObject", "name": "slit", "tab": tabs("1 0 0.5 1\n"),
            "path_data": "M 0 0 L 30 0"},
        {"obj_id": 4, "type": "TextObject", "name": "text", "path_data": "M 0 0 L 900 0"},
        {"obj_id": 5, "type": "ArcForTextObject", "name": "arc"},
        {"obj_id": 6, "type": "CurvedTextGroup", "name": "bent", "components":
            [at(4, "1 0 0 1 0 0"), at(5, "1 0 0 1 0 0")],
            "result_setting": {"path_data": "M 0 0 C 5 -5 10 -5 15 0 M 20 0 L 20.0001 8"}},
        {"obj_id": 7, "type": "RasterImage", "name": "shade", "file_name": "shade 1.png",
            "width": 4, "height": 4, "image_settings":
            {"image_adjustment": true, "brightness_adjust": -50.0, "img_mode": "JARVIS"}},
        {"obj_id": 8, "type": "PathObject", "name": "disc", "path_data": "M 0 0 L 8 0 L 4 8 Z"},
        {"obj_id": 9, "type": "PatternObject", "name": "odd"},
        {"obj_id": 10, "type": "AttachedGroup", "components":
            [at(2, "0 1 -1 0 60 0"), at(8, "1 0 0 1 70 5")]},
        {"obj_id": 11, "type": "AttachedGroup", "components": [
            at(7, "2 0 0 2 5 30"), at(1, "1 0 0 1 0 0"), at(10, "1 0 0 1 0 0"),
            at(3, "1 0 0 1 0 60"), at(6, "1 0 0 1 40 60"), at(9, "1 0 0 1 0 0")]},
        {"obj_id": 12, "type": "PathObject", "name": "wide", "path_data": "M 0 0 L 340 0 L 340 9 Z"},
    ]}]});
    let own = |id: u64, kind: &str| json!({"obj_id": id, "process_type": kind});
    let batch = |plates: Value| {
        json!({"material_name": "3mm Test Wood", "material_settings_name": "3mm Test Wood",
            "batch_settings": {"processing_mode": "PLANE"}, "making_plate_list": plates})
    };
    let plates = json!({"project_settings": {"machine_settings_name": "Bambu Lab H2S-10W"},
    "canvas_settings": [{"index": 1, "making_batch_list": [
        batch(json!([{"components": [at(11, "1 0 0 1 250 20")], "plate_mirror": false}])),
        batch(json!([{"components": [at(12, "1 0 0 1 5 20")]}])),
    ], "object_settings": [
        own(1, "LaserLineCut"), own(2, "LaserLineCut"), own(3, "LaserLineCut"),
        own(6, "LaserLineEngrave"), own(8, "LaserFillEngrave"), own(12, "LaserLineCut"),
        {"obj_id": 7, "process_type": "LaserImageEngrave",
            "LaserImageEngrave": {"img_mode": "JARVIS", "speed": 150.0}},
    ]}]});
    let process = json!({"compatible_materials": ["3mm Test Wood"],
        "compatible_printers": ["Bambu Lab H2S-10W"],
        "LaserLineCut": {"max_power": 95, "speed": 5, "number_of_passes": 2, "air_assistant": true},
        "LaserLineEngrave": {"max_power": 30, "speed": 100},
        "LaserFillEngrave": {"max_power": 40, "speed": 200, "scanning_interval": 0.2},
        "LaserImageEngrave": {"max_power": 70, "min_power": 5, "speed": 200,
            "scanning_interval": 0.1, "img_mode": "GRAYSCALE"}});
    let picture = raster::encode_png(4, 4, &[60, 60, 60, 255].repeat(16)).unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, bytes: &[u8]| {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    };
    for (key, name, mut json) in [
        ("model", "2D/2dmodel.json", model),
        ("plates", "Metadata2D/project_settings.json", plates),
        (
            "process",
            "Metadata2D/3mm Test Wood Process.config",
            process,
        ),
    ] {
        edit(key, &mut json);
        if !json.is_null() {
            add(name, json.to_string().as_bytes());
        }
    }
    add("2D/Objects/shade 1.png", &picture);
    zip.finish().unwrap().into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opened(laser: LaserModule) -> LacImport {
        import_lac(&sample_lac(), Some("Shelf"), Some(laser)).unwrap()
    }
    fn edited(edit: impl Fn(&str, &mut Value)) -> LacImport {
        import_lac(&sample_lac_with(edit), None, Some(LaserModule::W10)).unwrap()
    }
    fn noted(import: &LacImport, text: &str) -> bool {
        import.notes.iter().any(|note| note.contains(text))
    }
    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }
    fn operation(document: &Document, id: u64) -> VectorOperation {
        document.vector_assignment(id).unwrap().active_operation
    }
    /// Object `id` of the sample's model.
    fn object(model: &mut Value, id: u64) -> &mut Value {
        let objects = model["canvas_list"][0]["obj_list"].as_array_mut().unwrap();
        objects.iter_mut().find(|o| o["obj_id"] == id).unwrap()
    }

    #[test]
    fn each_plate_is_a_sheet_with_its_artwork_where_it_was() {
        let import = opened(LaserModule::W10);
        import.design.validate().unwrap();
        assert_eq!(import.design.name.as_deref(), Some("Shelf"));
        let names: Vec<_> = import.design.sheets.iter().map(|s| &s.name).collect();
        assert_eq!(names, ["1 · 3mm Test Wood", "2 · 3mm Test Wood"]);
        let document = &import.design.sheets[0].document;
        // The picture, the part, the turned tag, the disc, the slit and the
        // outline of the bent text, without the text and arc it is made from.
        assert_eq!(document.shapes.len(), 6);
        let [first, _] = &import.machine.sheets[..] else {
            panic!("{:?}", import.machine.sheets)
        };
        let (dx, dy) = first.moved_mm.unwrap();
        assert_eq!((dy, first.over_edge, first.left_out), (0., 0, 0));
        let at = |index: usize| {
            let (x, y, width, height) = document.shapes[index].bounds();
            (x - 250. - dx, y - 20., width, height)
        };
        for (index, wanted) in [
            (0, (5., 30., 8., 8.)),
            (1, (0., 0., 40., 40.)),
            // A quarter turn, then 60 to the right, of a corner at 2, 3.
            (2, (47., 2., 10., 20.)),
            (3, (70., 5., 8., 8.)),
        ] {
            let found = at(index);
            assert!(
                near(found.0, wanted.0)
                    && near(found.1, wanted.1)
                    && near(found.2, wanted.2)
                    && near(found.3, wanted.3),
                "{index}: {found:?}"
            );
        }
        let Shape::Outline { outline, .. } = &document.shapes[1] else {
            panic!()
        };
        assert_eq!(outline.contours.len(), 2, "the hole is kept");
        // The group round the whole plate is left out, the one inside stays.
        assert_eq!(document.groups.len(), 1);
        assert_eq!(
            document.groups[0].members,
            [GroupMember::Shape { id: 3 }, GroupMember::Shape { id: 4 }]
        );
        assert!(noted(
            &import,
            "Objects of type PatternObject aren't supported"
        ));
    }

    #[test]
    fn a_plate_wider_than_the_bed_is_left_as_it_is() {
        let import = opened(LaserModule::W10);
        let wide = &import.machine.sheets[1];
        assert_eq!(wide.moved_mm, None);
        assert_eq!((wide.width_mm, wide.over_edge), (340., 1));
        let (x, _, width, _) = import.design.sheets[1].document.shapes[0].bounds();
        assert!(near(x, 5.) && near(width, 340.));
    }

    #[test]
    fn a_laser_of_the_same_power_keeps_the_files_settings() {
        let import = opened(LaserModule::W10);
        assert!(!import.machine.settings_left);
        assert_eq!(import.machine.name, "Bambu Lab H2S");
        assert_eq!(import.machine.laser.as_deref(), Some("10 W laser"));
        let document = &import.design.sheets[0].document;
        let cut = document.vector_assignment(2).unwrap();
        assert_eq!(cut.active_operation, VectorOperation::Cut);
        let s = &cut.cut.settings;
        assert_eq!((s.power_percent, s.speed_mm_s, s.passes), (95., 5., 2));
        assert_eq!(operation(document, 6), VectorOperation::Score);
        let fill = document.vector_assignment(4).unwrap();
        assert_eq!(fill.active_operation, VectorOperation::Fill);
        assert_eq!(fill.fill.settings.density_lines_per_cm, 50);
        let Shape::Bitmap { engrave, .. } = &document.shapes[0] else {
            panic!()
        };
        // The object's own speed and mode, the material's power.
        assert_eq!((engrave.power_percent, engrave.speed_mm_s), (70., 150.));
        assert_eq!(
            (engrave.mode, engrave.density_lines_cm),
            (BitmapMode::Jarvis, 100)
        );
        // Every cut follows its layer, and the layer that cuts runs last.
        let rows = document.cut_list();
        assert!(rows.iter().all(|row| row.own_settings == 0), "{rows:?}");
        assert_eq!(rows.last().unwrap().layer, CUT_LAYER);
        let tested: Vec<_> = (import.machine.to_test.iter())
            .map(|chosen| (chosen.operation.as_str(), chosen.power_percent))
            .collect();
        assert!(tested.contains(&("Cut", 95.)) && tested.contains(&("Image", 70.)));
        assert_eq!(import.machine.unused[0].label, "Air assist");
        assert_eq!(import.machine.not_imported[0].values, ["5%"]);
    }

    #[test]
    fn a_laser_of_another_power_gets_none_of_the_files_settings() {
        for import in [
            opened(LaserModule::W20),
            import_lac(&sample_lac(), None, None).unwrap(),
            edited(|key, json| {
                if key == "plates" {
                    json["project_settings"] = json!({"machine_settings_name": "Bambu Lab R1"});
                }
            }),
            edited(|key, json| {
                if key == "plates" {
                    json["project_settings"] = Value::Null;
                }
            }),
        ] {
            assert!(import.machine.settings_left);
            assert_eq!(import.machine.to_test, []);
            for sheet in &import.design.sheets {
                let document = &sheet.document;
                let plain = VectorAssignment::defaults(0);
                for binding in &document.processing_settings {
                    assert_eq!(binding.score, plain.score);
                    assert_eq!(binding.fill, plain.fill);
                    let (own, plain) = (&binding.cut.settings, &plain.cut.settings);
                    assert_eq!(own.power_percent, plain.power_percent);
                    assert_eq!(own.speed_mm_s, plain.speed_mm_s);
                    assert_eq!(own.passes, plain.passes);
                    assert_eq!(own.cut_options.tab_power_percent, 0., "tabs stay uncut");
                }
                for shape in &document.shapes {
                    if let Shape::Bitmap { engrave, .. } = shape {
                        assert_eq!(engrave.power_percent, 1.);
                    }
                }
            }
            let document = &import.design.sheets[0].document;
            assert_eq!(operation(document, 2), VectorOperation::Cut);
        }
        assert_eq!(
            edited(|_, _| {}).machine.laser.as_deref(),
            Some("10 W laser")
        );
    }

    #[test]
    fn tabs_stay_where_the_author_put_them() {
        let import = opened(LaserModule::W10);
        let document = &import.design.sheets[0].document;
        let tabs = |id: u64| {
            let shape = &document.shapes[id as usize - 1];
            let binding = document.vector_assignment(id).unwrap();
            let options = binding.cut.settings.cut_options;
            assert!(options.tabs_enabled);
            assert_eq!(options.tab_placement, TabPlacement::Placed);
            assert_eq!((options.tab_size_mm, options.tab_power_percent), (0.4, 20.));
            let (dx, _) = import.machine.sheets[0].moved_mm.unwrap();
            hand_tabs::positions(shape, &binding.hand_tabs)
                .into_iter()
                .map(|p| (p.x - 250. - dx, p.y - 20.))
                .collect::<Vec<_>>()
        };
        let same = |found: Vec<(f64, f64)>, wanted: &[(f64, f64)]| {
            assert_eq!(found.len(), wanted.len(), "{found:?}");
            for (a, b) in found.iter().zip(wanted) {
                assert!(near(a.0, b.0) && near(a.1, b.1), "{found:?}");
            }
        };
        // A quarter down the right side, and in the middle of the hole's bottom.
        same(tabs(2), &[(40., 10.), (20., 30.)]);
        same(tabs(3), &[(57., 12.)]);
        // The line does not close: its tab is counted and named.
        assert!(
            noted(&import, "Tabs missing on sheets: 1 (1)."),
            "{:?}",
            import.notes
        );
    }

    #[test]
    fn tabs_that_do_not_agree_with_the_path_are_not_guessed() {
        for points in [
            "2 2 0.5 1",
            "5 3 0.5 1",
            "99 97 0.5 1",
            "2 1 1.5 1",
            "x",
            "2 1 NaN 1",
        ] {
            let import = edited(|key, json| {
                if key == "model" {
                    object(json, 1)["tab"]["tab_points"] = json!(points);
                }
            });
            let document = &import.design.sheets[0].document;
            let binding = document.vector_assignment(2).unwrap();
            assert!(binding.hand_tabs.is_empty(), "{points}");
            assert!(
                noted(&import, "could not be read or placed on sheets: 1 (1)"),
                "{points}: {:?}",
                import.notes
            );
        }
    }

    #[test]
    fn objects_without_known_settings_have_output_off() {
        let off = |import: &LacImport, id| {
            let document = &import.design.sheets[0].document;
            !document.output_enabled(OutputScope::PRIMARY, id)
        };
        let import = edited(|key, json| {
            if key == "plates" {
                json["canvas_settings"][0]["object_settings"][0]["process_type"] =
                    json!("KCBasicCut");
            }
        });
        assert!(off(&import, 2) && !off(&import, 3));
        assert!(noted(&import, UNKNOWN_SETTINGS));
        // No file for the material: the power of nothing is known.
        let import = edited(|key, json| {
            if key == "process" {
                *json = Value::Null;
            }
        });
        assert!((1..=6).all(|id| off(&import, id)));
        let import = edited(|key, json| {
            if key == "plates" {
                json["canvas_settings"][0]["making_batch_list"][0]["batch_settings"] =
                    json!({"processing_mode": "ROTARY"});
            }
        });
        assert!((1..=6).all(|id| off(&import, id)));
        assert!(noted(&import, "isn't meant for flat material"));
    }

    #[test]
    fn a_darkened_picture_keeps_its_tones_apart() {
        // What Lasercraft makes of a tone, as `raster_preprocess::adjust` does.
        let drawn = |(b, c): (f64, f64), tone: f64| {
            ((tone / 255. + b / 100. - 0.5) * (1. + c / 100.) + 0.5).clamp(0., 1.) * 255.
        };
        // Tones measured on the previews of real files: a brightness of -61
        // takes 184 to about 58 and 104 to about 41, and one of -68 takes 200 to
        // about 59.
        for (brightness, tone, wanted) in
            [(-61.1, 184., 58.), (-61.1, 104., 41.), (-67.8, 200., 59.)]
        {
            let found = drawn(tones(brightness, 0.), tone);
            assert!((found - wanted).abs() < 16., "{brightness} {tone}: {found}");
        }
        for brightness in [-100., -90., -50., 0., 23.8, 100., 900.] {
            for contrast in [-100., 0., 60., 100.] {
                let (b, c) = tones(brightness, contrast);
                assert!((-100.0..=100.).contains(&b) && (-100.0..=100.).contains(&c));
            }
        }
        assert_eq!(tones(23.8, 12.2), (23.8, 12.2));
    }

    #[test]
    fn a_picture_that_burns_nothing_is_left_out() {
        let import = edited(|key, json| {
            if key == "model" {
                object(json, 7)["image_settings"]["brightness_adjust"] = json!(100.);
            }
        });
        assert!(noted(
            &import,
            "\"shade\" was skipped: there is nothing to engrave"
        ));
        assert_eq!(import.design.sheets[0].document.shapes.len(), 5);
        let import = edited(|key, json| {
            if key == "model" {
                object(json, 7)["file_name"] = json!("gone.png");
            }
        });
        assert!(noted(
            &import,
            "\"shade\" was skipped: its image is missing"
        ));
    }

    #[test]
    fn a_picture_near_the_sides_says_how_to_process_the_sheet() {
        let stretched = |left: f64, width: f64, height: f64| {
            let transform = format!("{width} 0 0 {height} {left} 5");
            let import = edited(move |key, json| {
                if key == "plates" {
                    json["canvas_settings"][0]["making_batch_list"][1]["making_plate_list"][0]["components"] =
                        json!([{"obj_id": 7, "transform": transform}]);
                }
            });
            import.notes
        };
        let says = |notes: &[String], text: &str| notes.iter().any(|note| note.starts_with(text));
        let notes = stretched(2., 73., 30.);
        assert!(
            says(
                &notes,
                "Sheets to turn by 90° and put in the middle of the bed before processing: 2."
            ),
            "{notes:?}"
        );
        // 292 by 288 mm is also more than 2048 by 2048 lines at 100 per cm.
        let notes = stretched(2., 73., 72.);
        assert!(
            says(&notes, "Sheets whose pictures are too large"),
            "{notes:?}"
        );
        assert!(says(&notes, "A large picture has "), "{notes:?}");
        assert!(says(&stretched(2., 50., 72.), "Sheets to move"));
        assert!(!says(&stretched(20., 50., 50.), "Sheets"));
    }

    #[test]
    fn halving_a_picture_keeps_its_ink_and_place() {
        // Three by one: black, white, then clear beside half-clear red.
        let rgba = [[0, 0, 0, 255], [255, 255, 255, 255], [255, 0, 0, 128]].concat();
        assert_eq!(half(&rgba, 3), [128, 128, 128, 128, 255, 0, 0, 32]);
    }

    #[test]
    fn damaged_and_hostile_files_are_refused() {
        let refused = |bytes: &[u8]| import_lac(bytes, None, Some(LaserModule::W10)).err();
        assert_eq!(refused(b"not a zip"), Some(not_lac()));
        let whole = sample_lac();
        assert!(refused(&whole[..whole.len() / 2]).is_some());
        let without = |name: &'static str| {
            sample_lac_with(move |key, json| {
                if key == name {
                    *json = Value::Null;
                }
            })
        };
        assert_eq!(refused(&without("model")), Some(not_lac()));
        assert_eq!(refused(&without("plates")), Some(not_lac()));
        // A group that holds itself, and one that doubles at every level.
        let endless = sample_lac_with(|key, json| {
            if key == "model" {
                object(json, 10)["components"] =
                    json!([{"obj_id": 10, "transform": "1 0 0 1 0 0"}]);
            }
        });
        assert_eq!(refused(&endless), Some(DesignError::ResourceLimit));
        let doubling = sample_lac_with(|key, json| {
            if key == "model" {
                let objects = json["canvas_list"][0]["obj_list"].as_array_mut().unwrap();
                for id in 100..130 {
                    let twice = json!({"obj_id": id + 1, "transform": "1 0 0 1 0 0"});
                    objects.push(json!({"obj_id": id, "type": "AttachedGroup",
                        "components": [twice, twice]}));
                }
            }
            if key == "plates" {
                json["canvas_settings"][0]["making_batch_list"][0]["making_plate_list"][0]["components"] =
                    json!([{"obj_id": 100, "transform": "1 0 0 1 0 0"}]);
            }
        });
        assert_eq!(refused(&doubling), Some(DesignError::ResourceLimit));
        // More entries than any project has, before the reader makes room.
        let entries = [whole, b"PK\x01\x02".repeat(MAX_ENTRIES + 1)].concat();
        assert_eq!(refused(&entries), Some(DesignError::ResourceLimit));
    }

    #[test]
    fn a_file_that_unpacks_without_end_is_refused() {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("2D/2dmodel.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        let zeros = vec![b' '; 1 << 20];
        for _ in 0..=MAX_MODEL_BYTES >> 20 {
            zip.write_all(&zeros).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        assert!(bytes.len() < 1 << 20);
        let error = import_lac(&bytes, None, Some(LaserModule::W10)).err();
        assert_eq!(error, Some(DesignError::ResourceLimit));
    }

    #[test]
    fn broken_objects_are_named_and_the_rest_opens() {
        let import = edited(|key, json| {
            if key == "model" {
                object(json, 1)["path_data"] = json!("M 0 0 L oops");
                object(json, 8)["path_data"] = json!("M 5 5 L 5 5");
                object(json, 11)["components"][4]["transform"] = json!("1 0 0 1 0");
                object(json, 2)["name"] = json!("line\nbreak");
                object(json, 2)["width"] = json!(-5.);
            }
        });
        let document = &import.design.sheets[0].document;
        assert_eq!(document.shapes.len(), 2, "{:?}", import.notes);
        assert!(noted(
            &import,
            "\"part\" was skipped: its geometry can't be read"
        ));
        assert!(noted(&import, "\"disc\" was skipped: it draws nothing"));
        assert!(noted(&import, "missing or damaged in the file"));
        assert!(document.groups.is_empty());
    }
}
