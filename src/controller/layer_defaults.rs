//! The owner's default settings per layer colour and laser module. A colour
//! takes its default when it is first used on a sheet; layers already in use
//! never change by themselves.
use super::*;
use crate::air::OperationAir;
use crate::layer_operations::LayerOperation;
use crate::layers::{DEFAULT_LAYER, Layer, validate_layer_number};
use crate::material_context::{
    LaserModule, ProfileOrigin, RetainedProfile, VectorAssignment, VectorOperation,
};
use std::collections::HashSet;
use std::sync::Mutex;

/// One colour's saved settings for one laser module.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerDefault {
    pub module: LaserModule,
    /// Colour number 1-16.
    pub layer: u8,
    pub settings: VectorAssignment,
    /// Whether its first operation goes out; only off beside others.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub first_output: bool,
    /// The operations run after the first, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<LayerOperation>,
    /// Whether the material lies on the electrostatic mat, when the layer's
    /// tool could work there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electrostatic_mat: Option<bool>,
    /// The air assist of the first operation.
    #[serde(default, skip_serializing_if = "OperationAir::is_default")]
    pub air: OperationAir,
}
fn yes() -> bool {
    true
}
impl LayerDefault {
    pub(super) fn entry(&self) -> Layer {
        Layer {
            electrostatic_mat: self.electrostatic_mat.unwrap_or(false),
            air: self.air,
            ..Layer::with_operations(
                self.layer,
                &self.settings,
                self.first_output,
                self.more.clone(),
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LayerDefaults {
    schema_version: u32,
    entries: Vec<LayerDefault>,
}
impl Default for LayerDefaults {
    fn default() -> Self {
        Self {
            schema_version: 1,
            entries: Vec::new(),
        }
    }
}
impl LayerDefaults {
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, DocumentError> {
        let value: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if value.schema_version != 1 {
            return Err("Unknown colour defaults version".into());
        }
        let mut seen = std::collections::HashSet::new();
        for entry in &value.entries {
            validate_layer_number(entry.layer)?;
            entry.settings.validate()?;
            entry.entry().validate_operations()?;
            if !seen.insert((entry.module.code(), entry.layer)) {
                return Err("A colour default is saved twice".into());
            }
        }
        Ok(value)
    }
}

/// The defaults, or why they could not be read. Clones share one list, so
/// every open project sees a change.
#[derive(Clone)]
pub(super) struct SharedLayerDefaults(Arc<Mutex<Result<LayerDefaults, String>>>);
impl Default for SharedLayerDefaults {
    fn default() -> Self {
        Self::new(Ok(LayerDefaults::default()))
    }
}
impl SharedLayerDefaults {
    pub(super) fn new(defaults: Result<LayerDefaults, String>) -> Self {
        Self(Arc::new(Mutex::new(defaults)))
    }
}

/// Which layer objects without settings go on.
#[derive(Clone, Copy)]
pub(super) enum NewLayers<'a> {
    /// With the remembered settings.
    Remembered,
    /// On one layer, following it.
    On(u8),
    /// Each on its own layer, by object id; the others on the first one.
    Each(&'a HashMap<u64, u8>),
}

fn detach<T>(profile: &mut RetainedProfile<T>) {
    if matches!(profile.origin, ProfileOrigin::OfficialRecipe { .. }) {
        profile.origin = ProfileOrigin::Custom;
    }
}

impl Controller {
    /// Follow the machine's laser module, which decides whose defaults apply.
    pub(crate) fn follow_laser_module(&mut self, module: crate::machine::LaserChoice) {
        self.laser_module = module;
    }
    /// Follow what My machine says about the lasers; none leaves the choice to
    /// the last one read.
    pub(crate) fn tick_laser(&self, laser: Option<LaserModule>) {
        self.laser_module.tick(laser);
    }
    pub fn laser_module(&self) -> LaserModule {
        self.laser_module.or_default()
    }

    /// The saved defaults of the fitted laser module, by colour number.
    pub fn layer_defaults(&self) -> Result<Vec<LayerDefault>, DocumentError> {
        let module = self.laser_module();
        let shared = self.layer_defaults.0.lock().expect("colour defaults lock");
        let mut entries = shared.clone()?.entries;
        entries.retain(|entry| entry.module == module);
        entries.sort_by_key(|entry| entry.layer);
        Ok(entries)
    }

    /// The colours with a default for the fitted laser module.
    pub fn layers_with_defaults(&self) -> Vec<u8> {
        self.layer_defaults()
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.layer)
            .collect()
    }

    pub(super) fn layer_default(&self, layer: u8) -> Option<LayerDefault> {
        let module = self.laser_module();
        let shared = self.layer_defaults.0.lock().expect("colour defaults lock");
        let defaults = shared.as_ref().ok()?;
        defaults
            .entries
            .iter()
            .find(|entry| entry.module == module && entry.layer == layer)
            .cloned()
    }

    /// Store the changed list before publishing it, so a failed write changes
    /// nothing.
    fn edit_layer_defaults(
        &self,
        edit: impl FnOnce(&mut Vec<LayerDefault>),
    ) -> Result<bool, DocumentError> {
        let mut shared = self.layer_defaults.0.lock().expect("colour defaults lock");
        let mut next = shared.clone()?;
        edit(&mut next.entries);
        if shared.as_ref() == Ok(&next) {
            return Ok(false);
        }
        if let Some(path) = &self.application_storage {
            let bytes = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
            crate::application_storage::save_layer_defaults(path, &bytes)
                .map_err(|e| e.to_string())?;
        }
        *shared = Ok(next);
        Ok(true)
    }

    /// Keep a layer's operation and settings as its colour's default for the
    /// fitted laser module. The document stays as it is.
    pub fn save_layer_default(&mut self, layer: u8) -> Result<bool, DocumentError> {
        validate_layer_number(layer)?;
        let row = self
            .document()
            .cut_list()
            .into_iter()
            .find(|row| row.layer == layer)
            .ok_or("No objects are on that layer")?;
        for settings in std::iter::once(&row.settings).chain(row.more.iter().map(|o| &o.settings)) {
            settings.check_laser_speed()?;
        }
        let mut settings = row.settings;
        // A default serves every project, whatever its material.
        detach(&mut settings.score);
        detach(&mut settings.fill);
        detach(&mut settings.cut);
        detach(&mut settings.foil);
        detach(&mut settings.blade);
        detach(&mut settings.cutting_blade);
        detach(&mut settings.rotary_blade);
        detach(&mut settings.pen);
        let module = self.laser_module();
        self.edit_layer_defaults(|entries| {
            entries.retain(|entry| entry.module != module || entry.layer != layer);
            entries.push(LayerDefault {
                module,
                layer,
                settings,
                first_output: row.first_output,
                more: row.more,
                air: row.air,
                electrostatic_mat: (row.tool.works_on_mat()).then_some(row.electrostatic_mat),
            });
            entries.sort_by_key(|entry| (entry.module.code(), entry.layer));
        })
    }

    /// Forget a colour's default for the fitted laser module.
    pub fn clear_layer_default(&mut self, layer: u8) -> Result<bool, DocumentError> {
        validate_layer_number(layer)?;
        let module = self.laser_module();
        self.edit_layer_defaults(|entries| {
            entries.retain(|entry| entry.module != module || entry.layer != layer);
        })
    }

    /// Give a layer its colour's default settings again, or the app's own when
    /// it has none. Objects with their own settings keep them. One undo step.
    pub fn reset_layer(&mut self, layer: u8) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        validate_layer_number(layer)?;
        let mut next = self.document().clone();
        next.list_layers();
        let default = self.layer_default(layer);
        let on_mat = default.as_ref().and_then(|d| d.electrostatic_mat);
        let default = default.map(|default| default.entry());
        let settings = default.as_ref().map_or_else(
            || VectorAssignment::defaults(0),
            |entry| entry.settings.clone(),
        );
        let entry = (next.layers.iter_mut())
            .find(|entry| entry.layer == layer)
            .ok_or(DocumentError::from("No objects are on that layer"))?;
        entry.settings.take_settings(&settings);
        entry.material = None;
        entry.electrostatic_mat = on_mat.unwrap_or(entry.electrostatic_mat);
        (entry.first_output, entry.more) =
            default.map_or((true, Vec::new()), |entry| (entry.first_output, entry.more));
        for binding in &mut next.processing_settings {
            if binding.layer == layer && binding.follow_layer {
                binding.take_settings(&settings);
            }
        }
        self.remember_processing_changes(&next)?;
        self.commit_layers(next)
    }

    /// Settings for objects that have none. An object joins the layer asked
    /// for; a colour not in use yet starts with its default; the rest take the
    /// remembered settings.
    pub(super) fn bind_new_objects(&mut self, next: &mut Document, layers: NewLayers) {
        let bound: HashSet<u64> = next
            .processing_settings
            .iter()
            .map(|b| b.shape_id)
            .collect();
        let missing: HashSet<u64> = next
            .shapes
            .iter()
            .filter(|s| !matches!(s, Shape::Bitmap { .. }) && !bound.contains(&s.id()))
            .map(Shape::id)
            .collect();
        let used = next.cut_list();
        // Also keeps the bindings in shape id order.
        next.initialize_vector_bindings();
        if missing.is_empty() {
            return;
        }
        let remembered = self.active_processing_defaults().clone();
        let shapes: HashMap<u64, &Shape> = next.shapes.iter().map(|s| (s.id(), s)).collect();
        let mut fresh: HashMap<u8, Option<VectorAssignment>> = HashMap::new();
        let mut joined = HashSet::new();
        for binding in &mut next.processing_settings {
            let id = binding.shape_id;
            if !missing.contains(&id) {
                continue;
            }
            let layer = match layers {
                NewLayers::Remembered => DEFAULT_LAYER,
                NewLayers::On(layer) => layer,
                NewLayers::Each(map) => map.get(&id).copied().unwrap_or(DEFAULT_LAYER),
            };
            let row = used.iter().find(|row| row.layer == layer);
            let default = fresh.entry(layer).or_insert_with(|| {
                let default = self.layer_default(layer).filter(|_| row.is_none())?;
                if !default.more.is_empty()
                    || default.electrostatic_mat == Some(true)
                    || !default.air.is_default()
                {
                    next.layers.push(default.entry());
                }
                Some(default.settings)
            });
            *binding = default.as_ref().unwrap_or(&remembered).clone();
            binding.shape_id = id;
            binding.layer = layer;
            if !matches!(layers, NewLayers::Remembered) || default.is_some() {
                binding.follow_layer = true;
            }
            if let (NewLayers::On(_), Some(row)) = (layers, row) {
                binding.take_settings(&row.settings);
                joined.insert(layer);
                continue;
            }
            // Fill falls back to Outline for shapes that can't be filled.
            if binding.active_operation == VectorOperation::Fill
                && shapes.get(&id).is_some_and(|shape| {
                    crate::engraving_geometry::shape_geometry(shape).is_ok_and(|g| !g.fill_eligible)
                })
            {
                binding.fill.settings.engraving_style =
                    crate::material_context::EngravingStyle::Outline;
                binding.fill.origin = ProfileOrigin::Custom;
            }
            // A profile can originate in another open project. Do not attribute its
            // values to this document's selected material.
            for origin in [
                &mut binding.score.origin,
                &mut binding.fill.origin,
                &mut binding.cut.origin,
            ] {
                if let ProfileOrigin::OfficialRecipe { provenance } = origin {
                    let matches = next
                        .material_contexts
                        .first()
                        .and_then(|c| c.material.as_ref())
                        .is_some_and(|m| {
                            m.id == provenance.recipe_key.material_id
                                && m.catalogue_snapshot_sha256
                                    == provenance.catalogue_snapshot_sha256
                                && m.source_detail_sha256 == provenance.source_detail_sha256
                        });
                    if !matches {
                        *origin = ProfileOrigin::Custom;
                    }
                }
            }
        }
        for layer in joined {
            next.outline_open_paths(layer);
        }
        // What is drawn next matches the layer that just started. Notes are
        // never remembered: artwork drawn after one still goes out.
        if matches!(layers, NewLayers::Remembered)
            && let Some(Some(mut default)) = fresh.remove(&DEFAULT_LAYER)
            && default.active_operation.is_output()
        {
            default.shape_id = 0;
            default.layer = DEFAULT_LAYER;
            *self.active_processing_defaults_mut() = default;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(controller: &Controller, id: u64) -> (u8, VectorOperation, f64) {
        let a = controller.document().vector_assignment(id).unwrap();
        (a.layer, a.active_operation, a.cut.settings.power_percent)
    }

    fn cut(controller: &mut Controller, layer: u8, power: f64) {
        let edit = serde_json::json!({
            "layer": layer, "operation": "cut", "cut": {"power_percent": power},
        });
        controller
            .set_layer(&serde_json::from_value(edit).unwrap())
            .unwrap();
    }

    fn draw(controller: &mut Controller, layer: Option<u8>) -> u64 {
        controller
            .on_layer(layer, |c| c.add_rectangle(10., 10., 20., 20.))
            .unwrap()
    }

    #[test]
    fn a_colour_starts_with_its_default_and_used_layers_never_change() {
        let mut c = Controller::new();
        let first = draw(&mut c, Some(3));
        cut(&mut c, 3, 64.);
        let before = c.document().clone();
        assert!(c.save_layer_default(3).unwrap());
        assert!(!c.save_layer_default(3).unwrap(), "saved already");
        assert_eq!(c.document(), &before);
        assert_eq!(c.layers_with_defaults(), [3]);
        assert!(c.save_layer_default(5).is_err(), "no such layer");
        cut(&mut c, 3, 20.);
        let second = draw(&mut c, Some(3));
        assert_eq!(power(&c, first), power(&c, second));

        // Another project: drawn on it, or moved to it.
        let mut other = c.application_peer();
        let drawn = draw(&mut other, Some(3));
        assert_eq!(power(&other, drawn), (3, VectorOperation::Cut, 64.));
        assert!(other.undo());
        let moved = draw(&mut other, None);
        assert_ne!(power(&other, moved).1, VectorOperation::Cut);
        let targets = [SelectionTarget::Shape { id: moved }];
        other.set_targets_layer(&targets, 3).unwrap();
        assert_eq!(power(&other, moved), (3, VectorOperation::Cut, 64.));

        // Reset gives the default back, then the app's own once forgotten.
        assert!(c.reset_layer(3).unwrap());
        assert_eq!(power(&c, second).2, 64.);
        assert!(c.clear_layer_default(3).unwrap());
        assert!(!c.clear_layer_default(3).unwrap());
        assert!(c.reset_layer(3).unwrap());
        assert_eq!(
            power(&c, second).1,
            VectorAssignment::defaults(0).active_operation
        );
        assert!(c.undo());
        assert_eq!(power(&c, second).2, 64.);
        assert!(c.reset_layer(9).is_err());
    }

    #[test]
    fn the_first_colour_default_also_serves_what_is_drawn_next() {
        let mut c = Controller::new();
        draw(&mut c, None);
        cut(&mut c, 1, 77.);
        c.save_layer_default(1).unwrap();
        let mut other = c.application_peer();
        let ids = [draw(&mut other, None), draw(&mut other, None)];
        for id in ids {
            assert_eq!(power(&other, id), (1, VectorOperation::Cut, 77.));
            assert!(other.document().vector_assignment(id).unwrap().follow_layer);
        }
    }

    #[test]
    fn each_laser_module_has_its_own_defaults() {
        let mut c = Controller::new();
        let module = crate::machine::LaserChoice::default();
        c.follow_laser_module(module.clone());
        draw(&mut c, Some(2));
        cut(&mut c, 2, 30.);
        c.save_layer_default(2).unwrap();
        module.read(Some(LaserModule::W10), true);
        assert!(c.layers_with_defaults().is_empty());
        cut(&mut c, 2, 90.);
        c.save_layer_default(2).unwrap();
        let mut other = c.application_peer();
        let id = draw(&mut other, Some(2));
        assert_eq!(power(&other, id).2, 90.);
        assert!(other.undo());
        module.read(Some(LaserModule::W20), true);
        let id = draw(&mut other, Some(2));
        assert_eq!(power(&other, id).2, 30.);
    }

    #[test]
    fn an_imported_colour_takes_its_default_and_the_others_do_not() {
        let mut c = Controller::new();
        draw(&mut c, Some(2));
        cut(&mut c, 2, 55.);
        c.save_layer_default(2).unwrap();
        draw(&mut c, None);
        cut(&mut c, 1, 11.);
        c.save_layer_default(1).unwrap();
        let mut other = c.application_peer();
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none"><rect x="10" y="10" width="30" height="20" stroke="#f00"/><rect x="50" y="10" width="30" height="20" stroke="blue"/></svg>"##;
        let ids = other.import_svg_design(svg).unwrap().shape_ids;
        assert_eq!(power(&other, ids[0]), (2, VectorOperation::Cut, 55.));
        let blue = power(&other, ids[1]);
        assert_eq!(blue.0, 11);
        assert_ne!(blue.2, 11., "the first colour's default stays with it");
    }

    #[test]
    fn defaults_survive_a_restart_and_unreadable_ones_are_kept() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("layer-defaults-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("application.sqlite3");
        let mut c = Controller::new();
        c.use_application_storage(path.clone()).unwrap();
        draw(&mut c, Some(4));
        cut(&mut c, 4, 42.);
        c.save_layer_default(4).unwrap();
        let mut restarted = Controller::new();
        restarted.use_application_storage(path.clone()).unwrap();
        let id = draw(&mut restarted, Some(4));
        assert_eq!(power(&restarted, id).2, 42.);

        crate::application_storage::save_layer_defaults(&path, b"{\"schema_version\":2}").unwrap();
        let mut broken = Controller::new();
        assert!(broken.use_application_storage(path.clone()).is_err());
        draw(&mut broken, Some(4));
        assert!(broken.save_layer_default(4).is_err());
        assert_eq!(
            crate::application_storage::layer_defaults(&path)
                .unwrap()
                .unwrap(),
            b"{\"schema_version\":2}"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
