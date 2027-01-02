//! Layers (the cut list). Every vector object is on one of 16 colours, and each
//! colour in use is a layer with its own settings and Output switch. Objects
//! follow their layer's settings unless they have their own (a per-object
//! override). The order of `Document::layers` is the order the job runs in.
use crate::air::{AirChoice, OperationAir};
use crate::ink::{InkSettings, InkSettingsPatch};
use crate::layer_material::{LayerMaterial, LinkedMaterial};
use crate::layer_operations::{LayerOperation, MAX_OPERATIONS, operation_index};
use crate::material_context::{
    FillSettingsPatch, ProfileOrigin, VectorAssignment, VectorOperation,
};
use crate::model::{Document, DocumentError, ProcessSettingsPatch};
use crate::tool::Tool;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const LAYER_COUNT: u8 = 16;
pub const DEFAULT_LAYER: u8 = 1;
pub const MAX_LAYER_NAME_CHARS: usize = 64;
/// The 16 layer colours, numbered 1-16 as in Studio's Move to menu. Studio's
/// colour 3 (#FF7F56) and 10 (#00BEFE) are recorded from Studio; the rest are
/// Lasercraft's own, distinct on the white canvas and clear of each other.
pub const LAYER_COLOURS: [u32; 16] = [
    0x000000, 0xe5322d, 0xff7f56, 0xf5a623, 0xc9a800, 0x00c715, 0x0b7a3e, 0x00a3a3, 0x1a237e,
    0x00befe, 0x6a3fd9, 0xc23fd9, 0xe0409a, 0x8b5a2b, 0x7a7a7a, 0x6b8e23,
];

pub(crate) fn default_layer() -> u8 {
    DEFAULT_LAYER
}
pub(crate) fn is_default_layer(layer: &u8) -> bool {
    *layer == DEFAULT_LAYER
}
pub(crate) fn yes() -> bool {
    true
}
pub(crate) fn is_yes(value: &bool) -> bool {
    *value
}

/// The 0xRRGGBB colour of a layer number (1-16).
pub fn colour(layer: u8) -> u32 {
    LAYER_COLOURS[usize::from(layer.clamp(1, LAYER_COUNT)) - 1]
}

/// Layers for the colours of a multicolour import, in first-seen order: each
/// colour takes the nearest layer colour not in `used` and not already taken.
/// Once no layer is free, a colour shares the nearest layer, and `overflow`
/// reports it. One colour (or none) maps to nothing:
/// a single-colour import stays on the default layer.
pub fn layers_for_colours(colours: &[u32], used: &HashSet<u8>) -> (HashMap<u32, u8>, bool) {
    let mut distinct: Vec<u32> = Vec::new();
    for colour in colours {
        if !distinct.contains(colour) {
            distinct.push(*colour);
        }
    }
    let mut map = HashMap::new();
    if distinct.len() < 2 {
        return (map, false);
    }
    let distance = |a: u32, b: u32| {
        [16, 8, 0]
            .into_iter()
            .map(|shift| {
                let d = i64::from((a >> shift) & 0xff) - i64::from((b >> shift) & 0xff);
                d * d
            })
            .sum::<i64>()
    };
    let nearest = |c: u32, layers: &mut dyn Iterator<Item = u8>| {
        layers.min_by_key(|layer| distance(c, colour(*layer)))
    };
    let mut overflow = false;
    for c in distinct {
        let taken: HashSet<u8> = map.values().copied().collect();
        let free = nearest(
            c,
            &mut (1..=LAYER_COUNT).filter(|l| !used.contains(l) && !taken.contains(l)),
        );
        let layer = free.or_else(|| {
            overflow = true;
            // No layer is free: share the nearest layer of all.
            nearest(c, &mut (1..=LAYER_COUNT))
        });
        if let Some(layer) = layer {
            map.insert(c, layer);
        }
    }
    (map, overflow)
}

/// A layer name as stored, or `None` when `name` is blank.
pub fn normalize_layer_name(name: &str) -> Result<Option<String>, DocumentError> {
    let name = name.trim();
    if name.chars().count() > MAX_LAYER_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(
            format!("Layer name must contain at most {MAX_LAYER_NAME_CHARS} characters").into(),
        );
    }
    Ok((!name.is_empty()).then(|| name.to_owned()))
}

pub fn validate_layer_number(layer: u8) -> Result<(), DocumentError> {
    if (1..=LAYER_COUNT).contains(&layer) {
        Ok(())
    } else {
        Err("Layer must be a colour number from 1 to 16".into())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// Colour number 1-16.
    pub layer: u8,
    /// The name given to it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether the layer's objects go out with the job.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub output: bool,
    /// What the layer is made with.
    #[serde(default, skip_serializing_if = "Tool::is_laser")]
    pub tool: Tool,
    /// The material lies on the electrostatic mat. Kept when the layer takes a
    /// tool that can't work there; [`Document::layer_on_mat`] says what counts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub electrostatic_mat: bool,
    /// How the inkjet module prints it, when that was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ink: Option<InkSettings>,
    /// The settings following objects take; `shape_id` is 0.
    pub settings: VectorAssignment,
    /// Whether the first operation, `settings`, goes out; only off beside others.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub first_output: bool,
    /// The operations run after the first, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<LayerOperation>,
    /// The air assist of the first operation, and of objects with their own
    /// settings.
    #[serde(default, skip_serializing_if = "OperationAir::is_default")]
    pub air: OperationAir,
    /// The material the first operation's settings came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<LayerMaterial>,
}

impl Layer {
    /// A layer with a whole list of operations, as a colour's default gives it.
    pub fn with_operations(
        layer: u8,
        settings: &VectorAssignment,
        first_output: bool,
        more: Vec<LayerOperation>,
    ) -> Self {
        Self {
            first_output,
            more,
            ..Self::new(layer, settings)
        }
    }
    /// Whether its material lies on the electrostatic mat.
    pub fn on_mat(&self) -> bool {
        self.electrostatic_mat && self.tool.works_on_mat()
    }
    pub fn new(layer: u8, settings: &VectorAssignment) -> Self {
        let mut settings = settings.clone();
        settings.shape_id = 0;
        settings.layer = layer;
        settings.follow_layer = true;
        settings.hand_tabs = Vec::new();
        settings.start_points = Vec::new();
        Self {
            layer,
            ink: None,
            name: None,
            output: true,
            tool: Tool::Laser,
            electrostatic_mat: false,
            settings,
            first_output: true,
            more: Vec::new(),
            air: OperationAir::default(),
            material: None,
        }
    }
}

/// One row of the cut list, in output order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CutListRow {
    pub layer: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `#RRGGBB`.
    pub colour: String,
    pub output: bool,
    #[serde(skip_serializing_if = "Tool::is_laser")]
    pub tool: Tool,
    /// The material lies on the electrostatic mat.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub electrostatic_mat: bool,
    pub settings: VectorAssignment,
    /// The material the settings came from and what changed since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<LinkedMaterial>,
    /// Whether the first operation goes out; only off beside others.
    #[serde(skip_serializing_if = "is_yes")]
    pub first_output: bool,
    /// The operations run after the first, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<LayerOperation>,
    /// The air assist chosen for the first operation; left out as in the job.
    #[serde(skip_serializing_if = "OperationAir::is_default")]
    pub air: OperationAir,
    pub objects: usize,
    /// Objects on the layer with their own settings.
    pub own_settings: usize,
}

/// A change to one layer; omitted fields keep the layer's values.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerEdit {
    /// The layer's colour number, 1-16.
    #[schemars(range(min = 1, max = 16))]
    pub layer: u8,
    /// A name for the layer, up to 64 characters; an empty one removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether the layer's objects go out with the job; with `number`, whether
    /// that operation does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<bool>,
    /// The operation to change, 1 first; needed only when the layer runs
    /// several. Without it the first one changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 8))]
    pub number: Option<usize>,
    /// The layer's operation: score, fill (Engrave), cut
    /// or info (notes that never reach the laser).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<VectorOperation>,
    /// Score power, speed or passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<Box<ProcessSettingsPatch>>,
    /// Cut power, speed, passes, kerf offset, overcut, leads or tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<Box<ProcessSettingsPatch>>,
    /// Engrave (Fill) settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<FillSettingsPatch>,
    /// Hot foil pen settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foil: Option<crate::material_context::FoilSettingsPatch>,
    /// Fine-point blade settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blade: Option<crate::material_context::BladeSettingsPatch>,
    /// Cutting blade settings: 45 to 500 g, 1 to 100 mm/s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutting_blade: Option<crate::material_context::BladeSettingsPatch>,
    /// Rotary blade settings: 45 to 2800 g, 1 to 100 mm/s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotary_blade: Option<crate::material_context::BladeSettingsPatch>,
    /// Drawing pen settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen: Option<crate::material_context::PenSettingsPatch>,
    /// Inkjet settings: intensity 10 to 100 % in steps of 10, 1 to 10 passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ink: Option<InkSettingsPatch>,
    /// What is drawn next starts with the layer's new settings, as after an
    /// edit in the window; no without it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remember: bool,
    /// Air assist of the operation, laser layers only: "as_in_job", or in the
    /// unit of the machine's pump. {"level":0-4} is for the first model and
    /// {"flow_percent":1-100}, cuts only, for the second. Neither is converted
    /// into the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air: Option<AirChoice>,
}

impl LayerEdit {
    /// Apply to the layer; the following objects then take its settings.
    pub fn apply(&self, document: &mut Document) -> Result<(), DocumentError> {
        let layer = self.layer;
        let laser = document.layer_tool(layer).is_laser();
        if self.name.is_none()
            && self.output.is_none()
            && self.operation.is_none()
            && self.score.is_none()
            && self.cut.is_none()
            && self.fill.is_none()
            && self.foil.is_none()
            && self.blade.is_none()
            && self.cutting_blade.is_none()
            && self.rotary_blade.is_none()
            && self.pen.is_none()
            && self.ink.is_none()
            && self.air.is_none()
        {
            return Err("Nothing to change on the layer".into());
        }
        let entry = document
            .layers
            .iter_mut()
            .find(|entry| entry.layer == layer)
            .ok_or("No objects are on that layer")?;
        if let Some(name) = &self.name {
            entry.name = normalize_layer_name(name)?;
        }
        if let Some(patch) = &self.ink {
            entry.ink = Some(patch.apply(entry.ink.unwrap_or_default())?);
        }
        // Only the laser runs the operations one by one; a layer of another
        // tool is on or off as a whole.
        let several = laser && !entry.more.is_empty();
        let index = match self.number {
            Some(number) if number == 0 || number > entry.operation_count() => {
                return Err("The layer has no operation with that number".into());
            }
            Some(number) => number - 1,
            None => 0,
        };
        if let Some(output) = self.output {
            *match (self.number, index.checked_sub(1)) {
                (_, Some(later)) => &mut entry.more[later].output,
                (Some(_), None) if several => &mut entry.first_output,
                _ => &mut entry.output,
            } = output;
            if !laser && index == 0 && output && !entry.any_operation_on() {
                entry.first_output = true;
            }
        }
        let s = match index.checked_sub(1) {
            Some(later) => &mut entry.more[later].settings,
            None => &mut entry.settings,
        };
        if let Some(operation) = self.operation {
            s.active_operation = operation;
        }
        for (patch, profile) in [(&self.score, &mut s.score), (&self.cut, &mut s.cut)] {
            if let Some(patch) = patch {
                let settings = patch.apply(profile.settings)?;
                if settings != profile.settings {
                    profile.settings = settings;
                    profile.origin = ProfileOrigin::Custom;
                }
            }
        }
        if let Some(patch) = &self.fill {
            let settings = patch.apply(s.fill.settings.clone())?;
            if settings != s.fill.settings {
                s.fill.settings = settings;
                s.fill.origin = ProfileOrigin::Custom;
            }
        }
        if let Some(patch) = &self.pen {
            let settings = patch.apply(s.pen.settings)?;
            if settings != s.pen.settings {
                s.pen.settings = settings;
                s.pen.origin = ProfileOrigin::Custom;
            }
        }
        for (tool, patch) in [
            (Tool::FineBlade, &self.blade),
            (Tool::CuttingBlade, &self.cutting_blade),
            (Tool::RotaryBlade, &self.rotary_blade),
        ] {
            if let Some(patch) = patch {
                let profile = s.blade_mut(tool);
                let settings = patch.apply(tool, profile.settings)?;
                if settings != profile.settings {
                    profile.settings = settings;
                    profile.origin = ProfileOrigin::Custom;
                }
            }
        }
        if let Some(patch) = &self.foil {
            let settings = patch.apply(s.foil.settings)?;
            if settings != s.foil.settings {
                s.foil.settings = settings;
                s.foil.origin = ProfileOrigin::Custom;
            }
        }
        s.validate()?;
        if let Some(choice) = self.air {
            if !laser {
                return Err("Only laser layers have air assist".into());
            }
            let operation = s.active_operation;
            match index.checked_sub(1) {
                Some(later) => &mut entry.more[later].air,
                None => &mut entry.air,
            }
            .set(operation, choice.into())?;
        }
        entry.validate_operations()?;
        let settings = entry.settings.clone();
        for a in &mut document.processing_settings {
            if a.layer == layer && a.follow_layer {
                a.take_settings(&settings);
            }
        }
        Ok(())
    }
}

/// Move a layer to `position` (0 = first) in the cut list.
pub fn move_layer(
    document: &mut Document,
    layer: u8,
    position: usize,
) -> Result<(), DocumentError> {
    let from = document
        .layers
        .iter()
        .position(|entry| entry.layer == layer)
        .ok_or("No objects are on that layer")?;
    if position >= document.layers.len() {
        return Err("The cut list is shorter than that position".into());
    }
    let entry = document.layers.remove(from);
    document.layers.insert(position, entry);
    Ok(())
}

/// The settings of a layer that holds nothing but images.
fn image_layer_settings(layer: u8) -> VectorAssignment {
    VectorAssignment {
        layer,
        ..VectorAssignment::defaults(0)
    }
}

impl VectorAssignment {
    /// Same operation and profiles; the shape and layer are not compared.
    pub fn same_settings(&self, other: &Self) -> bool {
        self.active_operation == other.active_operation
            && self.score == other.score
            && self.fill == other.fill
            && self.cut == other.cut
            && self.foil == other.foil
            && self.blade == other.blade
            && self.cutting_blade == other.cutting_blade
            && self.rotary_blade == other.rotary_blade
            && self.pen == other.pen
    }
    pub fn take_settings(&mut self, from: &Self) {
        self.active_operation = from.active_operation;
        self.score = from.score.clone();
        self.fill = from.fill.clone();
        self.cut = from.cut.clone();
        self.foil = from.foil.clone();
        self.blade = from.blade.clone();
        self.cutting_blade = from.cutting_blade.clone();
        self.rotary_blade = from.rotary_blade.clone();
        self.pen = from.pen.clone();
    }
}

impl Document {
    pub fn layer(&self, layer: u8) -> Option<&Layer> {
        self.layers.iter().find(|entry| entry.layer == layer)
    }
    /// How the inkjet module prints a layer.
    pub fn layer_ink(&self, layer: u8) -> InkSettings {
        (self.layer(layer).and_then(|entry| entry.ink)).unwrap_or_default()
    }
    /// Place in the output order: listed layers first, the rest by number.
    pub fn layer_rank(&self, layer: u8) -> usize {
        self.layers
            .iter()
            .position(|entry| entry.layer == layer)
            .unwrap_or(self.layers.len() + usize::from(layer.saturating_sub(1)))
    }
    /// What to call a layer: its name, or its number.
    pub fn layer_title(&self, layer: u8) -> String {
        self.layer(layer)
            .and_then(|entry| entry.name.clone())
            .unwrap_or_else(|| format!("Layer {layer}"))
    }
    pub fn layer_output(&self, layer: u8) -> bool {
        self.layer(layer)
            .is_none_or(|entry| entry.output && entry.any_operation_on())
    }
    /// The layer of each vector shape and of each image that is printed.
    pub fn shape_layers(&self) -> HashMap<u64, u8> {
        self.processing_settings
            .iter()
            .map(|a| (a.shape_id, a.layer))
            .chain((self.image_layers()).filter(|(_, layer)| self.layer_tool(*layer).prints()))
            .collect()
    }
    /// The output rank of each shape: its line in the order of the work. In the
    /// earlier order its layer's place, which images share with the first one.
    pub fn output_rank(&self) -> impl Fn(u64) -> usize + '_ {
        let places = self.line_places();
        let layers = self.shape_layers();
        move |id| {
            if let Some(places) = &places {
                return places.get(&id).copied().unwrap_or(usize::MAX);
            }
            let Some(layer) = layers.get(&id) else {
                return 0;
            };
            let rank = self.layer_rank(*layer);
            if self.several_operations {
                rank * MAX_OPERATIONS + operation_index(id)
            } else {
                rank
            }
        }
    }
    /// The settings of a layer in use, whatever its objects have of their own.
    pub fn layer_settings(&self, layer: u8) -> Option<&VectorAssignment> {
        (self.layer(layer).map(|entry| &entry.settings))
            .or_else(|| self.processing_settings.iter().find(|a| a.layer == layer))
    }
    /// Whether the object has settings of its own instead of its layer's.
    pub fn is_customised(&self, a: &VectorAssignment) -> bool {
        !a.follow_layer
            || (self.layer_settings(a.layer)).is_some_and(|settings| !a.same_settings(settings))
    }
    /// An open path can't be filled. Where a layer engraves filled areas, its
    /// open paths are engraved as outlines: as the layer's setting when it has
    /// nothing else, and as settings of their own beside filled objects.
    pub fn outline_open_paths(&mut self, layer: u8) {
        use crate::material_context::EngravingStyle;
        let fills = |a: &VectorAssignment| {
            a.active_operation == VectorOperation::Fill
                && a.fill.settings.engraving_style == EngravingStyle::Fill
        };
        if !self.layer_tool(layer).is_laser() || !self.layer_settings(layer).is_some_and(fills) {
            return;
        }
        let open: HashSet<u64> = (self.processing_settings.iter())
            .filter(|a| a.layer == layer && a.follow_layer)
            .filter(|a| !self.can_fill(a.shape_id))
            .map(|a| a.shape_id)
            .collect();
        let followers = (self.processing_settings.iter())
            .filter(|a| a.layer == layer && a.follow_layer)
            .count();
        let outline = |a: &mut VectorAssignment| {
            a.fill.settings.engraving_style = EngravingStyle::Outline;
            a.fill.origin = ProfileOrigin::Custom;
        };
        let all = open.len() == followers;
        for entry in &mut self.layers {
            if all && !open.is_empty() && entry.layer == layer {
                outline(&mut entry.settings);
            }
        }
        for a in &mut self.processing_settings {
            if open.contains(&a.shape_id) {
                outline(a);
                a.follow_layer = all;
            }
        }
    }
    /// Whether a shape is closed, so its area can be filled.
    pub fn can_fill(&self, id: u64) -> bool {
        (self.shapes.iter().find(|shape| shape.id() == id)).is_none_or(|shape| {
            crate::engraving_geometry::shape_geometry(shape).is_ok_and(|g| g.fill_eligible)
        })
    }
    /// The row of the layer `first` is on, before its objects are counted.
    fn cut_list_row(&self, first: &VectorAssignment) -> CutListRow {
        let layer = first.layer;
        let entry = (self.layer(layer).cloned()).unwrap_or_else(|| Layer::new(layer, first));
        CutListRow {
            layer,
            colour: format!("#{:06X}", colour(layer)),
            output: entry.output,
            tool: self.layer_tool(layer),
            electrostatic_mat: self.layer_on_mat(layer),
            material: entry.linked_material(),
            name: entry.name,
            settings: entry.settings,
            first_output: entry.first_output,
            more: entry.more,
            air: entry.air,
            objects: 0,
            own_settings: 0,
        }
    }
    /// The layers, in output order, also those without objects.
    pub fn cut_list(&self) -> Vec<CutListRow> {
        let mut rows: Vec<CutListRow> = Vec::new();
        for a in &self.processing_settings {
            let row = match rows.iter().position(|row| row.layer == a.layer) {
                Some(index) => &mut rows[index],
                None => {
                    rows.push(self.cut_list_row(a));
                    rows.last_mut().expect("just pushed")
                }
            };
            row.objects += 1;
            row.own_settings += usize::from(!a.follow_layer || !a.same_settings(&row.settings));
        }
        for (_, layer) in self.image_layers() {
            let index = rows.iter().position(|row| row.layer == layer);
            let index = index.unwrap_or_else(|| {
                rows.push(self.cut_list_row(&image_layer_settings(layer)));
                rows.len() - 1
            });
            rows[index].objects += 1;
        }
        // A layer is listed until it is removed, with or without objects.
        for entry in &self.layers {
            if !rows.iter().any(|row| row.layer == entry.layer) {
                let settings = VectorAssignment {
                    layer: entry.layer,
                    ..entry.settings.clone()
                };
                rows.push(self.cut_list_row(&settings));
            }
        }
        rows.sort_by_key(|row| self.layer_rank(row.layer));
        rows
    }
    pub(crate) fn validate_layers(&self) -> Result<(), DocumentError> {
        let mut seen = HashSet::new();
        for entry in &self.layers {
            validate_layer_number(entry.layer)?;
            if !seen.insert(entry.layer) || entry.settings.shape_id != 0 {
                return Err("Layers must be listed once each".into());
            }
            if let Some(name) = &entry.name
                && normalize_layer_name(name)?.as_ref() != Some(name)
            {
                return Err("Layer names must not start or end with a space".into());
            }
            entry.settings.validate()?;
            entry.validate_operations()?;
            if let Some(material) = &entry.material {
                material.validate()?;
            }
        }
        self.validate_layer_operations()
    }

    /// Bring the layers in line with an edit from `prev` to `self`:
    /// - when every object that followed a layer was changed the same way,
    ///   the layer takes the new settings;
    /// - an object that followed its layer and was changed on its own keeps
    ///   its settings as an override;
    /// - a new follower (added, pasted) joins the layer with its settings, or
    ///   keeps its own settings on its layer;
    /// - followers then share their layer's settings and every colour in use
    ///   has a layer. A layer whose last object left stays until it is removed.
    ///
    /// A document that has never used layers (everything on layer 1, none
    /// listed) is left alone until a layer command lists its layers, or its
    /// last object goes.
    pub fn sync_layers(&mut self, prev: &Document) {
        if self.layers.is_empty()
            && prev.layers.is_empty()
            && self.processing_settings.is_empty()
            && let Some(last) = prev.processing_settings.first()
        {
            self.layers.push(Layer::new(last.layer, last));
        }
        if !self.layers.is_empty()
            || self.image_layers().next().is_some()
            || self
                .processing_settings
                .iter()
                .any(|a| a.layer != DEFAULT_LAYER || !a.follow_layer)
        {
            self.sync(prev.followers());
        }
    }
    /// List the layers in use as they are: objects that differ from their
    /// layer keep their settings, so nothing changes for the job.
    pub fn list_layers(&mut self) {
        self.sync(self.followers());
    }
    fn followers(&self) -> HashSet<(u64, u8)> {
        self.processing_settings
            .iter()
            .filter(|a| a.follow_layer)
            .map(|a| (a.shape_id, a.layer))
            .collect()
    }
    fn sync(&mut self, followed: HashSet<(u64, u8)>) {
        for entry in &mut self.layers {
            let mut kept = self.processing_settings.iter().filter(|a| {
                a.follow_layer
                    && a.layer == entry.layer
                    && followed.contains(&(a.shape_id, a.layer))
            });
            if let Some(first) = kept.next()
                && !first.same_settings(&entry.settings)
                && kept.all(|a| a.same_settings(first))
            {
                entry.settings.take_settings(first);
            }
        }
        for a in &mut self.processing_settings {
            if !a.follow_layer {
                continue;
            }
            match self.layers.iter().position(|entry| entry.layer == a.layer) {
                None => self.layers.push(Layer::new(a.layer, a)),
                Some(j) if self.layers[j].settings.same_settings(a) => {}
                // A new follower joins the layer that has its settings.
                Some(j) if !followed.contains(&(a.shape_id, a.layer)) => {
                    // Not one with further operations, another tool or another
                    // mat setting, which nobody asked for.
                    let made = |e: &Layer| (e.tool, e.on_mat());
                    let own = made(&self.layers[j]);
                    let mut single =
                        (self.layers.iter()).filter(|e| e.more.is_empty() && made(e) == own);
                    match single.find(|e| e.settings.same_settings(a)) {
                        Some(entry) => a.layer = entry.layer,
                        None => a.follow_layer = false,
                    }
                }
                Some(_) => a.follow_layer = false,
            }
        }
        for a in &self.processing_settings {
            if !self.layers.iter().any(|entry| entry.layer == a.layer) {
                self.layers.push(Layer::new(a.layer, a));
            }
        }
        let images: Vec<u8> = self.image_layers().map(|(_, layer)| layer).collect();
        for layer in &images {
            if !self.layers.iter().any(|entry| entry.layer == *layer) {
                (self.layers).push(Layer::new(*layer, &image_layer_settings(*layer)));
            }
        }
    }

    /// Whether any object is on a layer, whether or not it goes out.
    pub fn layer_has_objects(&self, layer: u8) -> bool {
        self.processing_settings.iter().any(|a| a.layer == layer)
            || self.image_layers().any(|(_, other)| other == layer)
    }
    /// List a layer that has no objects yet, after the others.
    pub fn add_layer(&mut self, entry: Layer) -> Result<(), DocumentError> {
        validate_layer_number(entry.layer)?;
        self.list_layers();
        if self.layer(entry.layer).is_some() {
            return Err("That layer colour is in use already".into());
        }
        self.layers.push(entry);
        Ok(())
    }
    /// Take a layer without objects off the list.
    pub fn remove_layer(&mut self, layer: u8) -> Result<(), DocumentError> {
        if self.layer_has_objects(layer) {
            return Err(
                "Only an empty layer can be removed: move or delete its objects first".into(),
            );
        }
        let at = (self.layers.iter().position(|entry| entry.layer == layer))
            .ok_or("There is no such layer")?;
        self.layers.remove(at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_colours_take_the_nearest_free_layers() {
        let none = HashSet::new();
        // One colour stays on the default layer.
        assert!(
            layers_for_colours(&[0xff0000, 0xff0000], &none)
                .0
                .is_empty()
        );
        let (map, overflow) = layers_for_colours(&[0x000000, 0xff0000, 0x0000ff], &none);
        assert!(!overflow);
        assert_eq!(map[&0x000000], 1);
        assert_eq!(map[&0xff0000], 2);
        assert_eq!(map[&0x0000ff], 11);
        // A used layer is skipped: black goes to the next nearest (navy 9).
        let (map, _) = layers_for_colours(&[0x000000, 0xff0000], &HashSet::from([1]));
        assert_eq!(map[&0x000000], 9);
        // Seventeen colours: the last joins the nearest layer already taken.
        let colours: Vec<u32> = (0..17).map(|i| i * 0x0f0f0f).collect();
        let (map, overflow) = layers_for_colours(&colours, &none);
        assert!(overflow);
        assert_eq!(map.len(), 17);
        assert_eq!(map.values().copied().collect::<HashSet<_>>().len(), 16);
        // Every layer already in use: colours still separate, with a warning.
        let all: HashSet<u8> = (1..=LAYER_COUNT).collect();
        let (map, overflow) = layers_for_colours(&[0x000000, 0xff0000], &all);
        assert!(overflow);
        assert_eq!((map[&0x000000], map[&0xff0000]), (1, 2));
    }

    fn doc(ops: &[VectorOperation]) -> Document {
        let mut d = Document::default();
        for (i, op) in ops.iter().enumerate() {
            let mut a = VectorAssignment::defaults(i as u64 + 1);
            a.active_operation = *op;
            d.processing_settings.push(a);
        }
        d
    }

    #[test]
    fn new_objects_join_the_layer_with_their_settings_or_keep_their_own() {
        use VectorOperation::*;
        let mut d = doc(&[Score, Score]);
        d.list_layers();
        d.layers.push(Layer::new(5, &{
            let mut cut = VectorAssignment::defaults(0);
            cut.active_operation = Cut;
            cut
        }));
        let prev = d.clone();
        let mut added = doc(&[Score, Score, Cut, Fill]);
        added.layers = d.layers.clone();
        added.sync_layers(&prev);
        let placed: Vec<_> = added
            .processing_settings
            .iter()
            .map(|a| (a.layer, a.follow_layer))
            .collect();
        assert_eq!(placed, [(1, true), (1, true), (5, true), (1, false)]);
        let rows = added.cut_list();
        assert_eq!(
            (rows[0].objects, rows[0].own_settings, rows[1].objects),
            (3, 1, 1)
        );
        assert_eq!(rows[1].colour, "#C9A800");
    }

    #[test]
    fn editing_one_follower_is_an_override_and_editing_all_edits_the_layer() {
        use VectorOperation::*;
        let mut d = doc(&[Score, Score]);
        d.list_layers();
        let prev = d.clone();
        d.processing_settings[0].score.settings.power_percent = 50.;
        d.sync_layers(&prev);
        assert!(!d.processing_settings[0].follow_layer);
        assert!(d.processing_settings[1].follow_layer);
        assert_eq!(d.cut_list()[0].own_settings, 1);
        let prev = d.clone();
        d.processing_settings[1].active_operation = Cut;
        d.sync_layers(&prev);
        assert!(d.processing_settings[1].follow_layer);
        assert_eq!(d.layers[0].settings.active_operation, Cut);
    }

    #[test]
    fn a_layer_name_is_edited_saved_and_kept_while_the_layer_is_in_use() {
        use VectorOperation::*;
        let mut d = doc(&[Score, Cut]);
        d.processing_settings[1].layer = 2;
        d.list_layers();
        let name = |d: &mut Document, name: &str| {
            let edit = serde_json::json!({"layer": 2, "name": name});
            serde_json::from_value::<LayerEdit>(edit).unwrap().apply(d)
        };
        name(&mut d, "  Outline ").unwrap();
        assert_eq!(
            (d.layer_title(2), d.layer_title(1)),
            ("Outline".into(), "Layer 1".into())
        );
        assert_eq!(d.cut_list()[1].name.as_deref(), Some("Outline"));
        d.validate_layers().unwrap();
        // Changing its settings or its objects keeps the name.
        let prev = d.clone();
        d.processing_settings[1].active_operation = Fill;
        d.sync_layers(&prev);
        assert_eq!(d.layer_title(2), "Outline");
        // Refused names change nothing; a blank one removes it.
        for bad in ["a\nb".to_owned(), "x".repeat(65)] {
            assert!(name(&mut d, &bad).is_err());
        }
        assert_eq!(d.layer_title(2), "Outline");
        let json = serde_json::to_value(&d.layers).unwrap();
        assert_eq!(json[1]["name"], "Outline");
        assert!(json[0].get("name").is_none());
        name(&mut d, " ").unwrap();
        assert_eq!(d.layers[1].name, None);
        d.layers[1].name = Some(" x".into());
        assert!(d.validate_layers().is_err());
    }

    #[test]
    fn empty_layers_stay_until_removed_and_rank_follows_the_list() {
        use VectorOperation::*;
        let mut d = doc(&[Score, Cut]);
        d.processing_settings[1].layer = 2;
        d.sync_layers(&Document::default());
        assert_eq!(d.layers[1].settings.active_operation, Cut);
        d.layers.reverse();
        assert_eq!(d.layer_rank(2), 0);
        {
            let rank = d.output_rank();
            assert!(rank(2) < rank(1));
        }
        let prev = d.clone();
        d.processing_settings.remove(1);
        d.sync_layers(&prev);
        // Empty, it keeps its place and settings and is no work.
        assert_eq!(d.layers.len(), 2);
        let empty = &d.cut_list()[0];
        assert_eq!((empty.layer, empty.objects), (2, 0));
        assert_eq!(empty.settings.active_operation, Cut);
        assert!(d.remove_layer(1).is_err());
        d.remove_layer(2).unwrap();
        assert!(d.remove_layer(2).is_err());
        assert_eq!(d.layers.len(), 1);
        // The last object of a sheet that never listed its layers.
        let mut d = doc(&[Cut]);
        let prev = d.clone();
        d.processing_settings.clear();
        d.sync_layers(&prev);
        assert_eq!(d.cut_list()[0].settings.active_operation, Cut);
        assert!(validate_layer_number(0).is_err() && validate_layer_number(17).is_err());
    }
}
