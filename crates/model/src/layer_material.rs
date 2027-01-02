//! The material a layer's settings came from. The layer keeps the values the
//! material gave, so it can say what was changed since; it takes new values
//! only when asked to.
use crate::layer_operations::LayerOperation;
use crate::layers::Layer;
use crate::material_catalogue::Catalogue;
use crate::material_context::{
    ApplyCanvasMaterial, FillSettings, LaserModule, MaterialChoice, MaterialContext, ProfileOrigin,
    RetainedProfile, VectorAssignment, VectorOperation, project_context,
};
use crate::model::{Document, DocumentError, ProcessSettings};
use crate::output::OutputScope;
use crate::recipe_library::{RecipeSettings, UserRecipe};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_NAME_CHARS: usize = 256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MaterialSource {
    /// One of the owner's recipes. Ids belong to one computer's library, so
    /// the names must match too.
    Recipe { id: u64, name: String },
    /// A material of the catalogue.
    Catalogue { material_id: i64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerMaterial {
    pub source: MaterialSource,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_mm: Option<f64>,
    /// What the material gave for each operation it has settings for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<RetainedProfile<ProcessSettings>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<RetainedProfile<FillSettings>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<RetainedProfile<ProcessSettings>>,
}

/// A setting that is no longer what the material gave.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MaterialChange {
    /// The setting's field, such as `power_percent`.
    pub setting: String,
    pub material: serde_json::Value,
    pub now: serde_json::Value,
}

/// The material now, beside what the layer was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialState {
    Same,
    /// It has other settings since, or for the laser module now fitted.
    Changed,
    /// Not in this computer's library, or without settings for the layer's
    /// operation and the laser module now fitted.
    Unavailable,
}

/// Operation `number` of a layer (1 first) and what was changed in it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChangedOperation {
    pub number: usize,
    pub changed: Vec<MaterialChange>,
}

/// A layer's link as the cut list tells it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinkedMaterial {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thickness_mm: Option<f64>,
    /// The first operation's settings changed since; empty when they match.
    pub changed: Vec<MaterialChange>,
    /// The layer's further operations that were changed since.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed_operations: Vec<ChangedOperation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<MaterialState>,
}

impl LayerMaterial {
    pub fn from_recipe(recipe: &UserRecipe) -> Self {
        fn custom<T>(settings: T) -> Option<RetainedProfile<T>> {
            Some(RetainedProfile {
                settings,
                origin: ProfileOrigin::Custom,
            })
        }
        let mut link = Self {
            source: MaterialSource::Recipe {
                id: recipe.id,
                name: recipe.details.name.clone(),
            },
            name: recipe.details.material.clone(),
            thickness_mm: recipe.details.thickness_mm,
            score: None,
            fill: None,
            cut: None,
        };
        for process in recipe.processes() {
            match process {
                RecipeSettings::Score(settings) => link.score = custom(*settings),
                RecipeSettings::Fill(settings) => link.fill = custom(settings.clone()),
                RecipeSettings::Cut(settings) => link.cut = custom(*settings),
                RecipeSettings::Bitmap(_) => {}
            }
        }
        link
    }

    /// The catalogue material a context holds, with its recipes.
    pub fn from_context(context: &MaterialContext) -> Option<Self> {
        fn official<T: Clone>(profile: &RetainedProfile<T>) -> Option<RetainedProfile<T>> {
            matches!(profile.origin, ProfileOrigin::OfficialRecipe { .. }).then(|| profile.clone())
        }
        let material = context.material.as_ref()?;
        let given = context.defaults.as_ref()?;
        Some(Self {
            source: MaterialSource::Catalogue {
                material_id: material.id,
            },
            name: material.name.clone(),
            thickness_mm: Some(context.effective_thickness_mm).filter(|mm| *mm > 0.),
            score: official(&given.score),
            fill: official(&given.fill),
            cut: official(&given.cut),
        })
    }

    /// "Birch plywood · Clean cut", or the catalogue's name alone.
    pub fn title(&self) -> String {
        match &self.source {
            MaterialSource::Recipe { name, .. } => format!("{} · {name}", self.name),
            MaterialSource::Catalogue { .. } => self.name.clone(),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), DocumentError> {
        let label = |text: &str| {
            !text.trim().is_empty()
                && text.chars().count() <= MAX_NAME_CHARS
                && !text.chars().any(char::is_control)
        };
        let named = match &self.source {
            MaterialSource::Recipe { id, name } => *id > 0 && label(name),
            MaterialSource::Catalogue { material_id } => *material_id >= 0,
        };
        if !named || !label(&self.name) {
            return Err("A layer's material needs a name".into());
        }
        if self
            .thickness_mm
            .is_some_and(|mm| !mm.is_finite() || mm <= 0. || mm > 10_000.)
        {
            return Err("A layer's material has an invalid thickness".into());
        }
        // The same limits as the settings of an object.
        let mut given = VectorAssignment::defaults(0);
        if let Some(score) = &self.score {
            given.score = score.clone();
        }
        if let Some(fill) = &self.fill {
            given.fill = fill.clone();
        }
        if let Some(cut) = &self.cut {
            given.cut = cut.clone();
        }
        given.validate()
    }

    fn has(&self, operation: VectorOperation) -> bool {
        match operation {
            VectorOperation::Score => self.score.is_some(),
            VectorOperation::Fill => self.fill.is_some(),
            VectorOperation::Cut => self.cut.is_some(),
            VectorOperation::Info => false,
        }
    }

    /// `given` as this material sets it on a layer that has `now`: tabs, leads
    /// and the like belong to the design and stay.
    fn scalar(&self, given: &ProcessSettings, now: &ProcessSettings) -> ProcessSettings {
        let mut settings = *given;
        settings.cut_options = now.cut_options;
        if matches!(self.source, MaterialSource::Recipe { .. }) {
            settings.cut_options.kerf_enabled = given.cut_options.kerf_enabled;
            settings.cut_options.kerf_distance_mm = given.cut_options.kerf_distance_mm;
        }
        settings
    }

    /// Filling or outlining is a choice of the design too.
    fn filled(given: &FillSettings, now: &FillSettings) -> FillSettings {
        let mut settings = given.clone();
        settings.engraving_style = now.engraving_style;
        settings.outline_width_mm = now.outline_width_mm;
        settings
    }

    /// Put the material's values in a layer's settings.
    fn give(&self, to: &mut VectorAssignment) {
        fn set<T: PartialEq>(
            profile: &mut RetainedProfile<T>,
            settings: T,
            from: &RetainedProfile<T>,
        ) {
            // Only settings exactly as the catalogue has them are its recipe.
            profile.origin = if settings == from.settings {
                from.origin.clone()
            } else {
                ProfileOrigin::Custom
            };
            profile.settings = settings;
        }
        if let Some(from) = &self.score {
            let settings = self.scalar(&from.settings, &to.score.settings);
            set(&mut to.score, settings, from);
        }
        if let Some(from) = &self.fill {
            let settings = Self::filled(&from.settings, &to.fill.settings);
            set(&mut to.fill, settings, from);
        }
        if let Some(from) = &self.cut {
            let settings = self.scalar(&from.settings, &to.cut.settings);
            set(&mut to.cut, settings, from);
        }
    }

    /// The settings of the layer's operation that are not what the material
    /// gave. `None` when it gave nothing for that operation.
    pub fn changes(&self, layer: &VectorAssignment) -> Option<Vec<MaterialChange>> {
        fn compare<T: Serialize>(given: &T, now: &T) -> Vec<MaterialChange> {
            let fields = |settings: &T| {
                let mut fields = serde_json::Map::new();
                if let Ok(serde_json::Value::Object(value)) = serde_json::to_value(settings) {
                    for (key, value) in value {
                        match value {
                            serde_json::Value::Object(nested) => fields.extend(nested),
                            value => {
                                fields.insert(key, value);
                            }
                        }
                    }
                }
                fields
            };
            let (given, now) = (fields(given), fields(now));
            let get = |from: &serde_json::Map<_, _>, key: &str| {
                from.get(key).cloned().unwrap_or(serde_json::Value::Null)
            };
            let keys: std::collections::BTreeSet<_> = given.keys().chain(now.keys()).collect();
            keys.into_iter()
                .filter(|key| given.get(*key) != now.get(*key))
                .map(|key| MaterialChange {
                    setting: key.clone(),
                    material: get(&given, key),
                    now: get(&now, key),
                })
                .collect()
        }
        Some(match layer.active_operation {
            VectorOperation::Score => {
                let now = &layer.score.settings;
                compare(&self.scalar(&self.score.as_ref()?.settings, now), now)
            }
            VectorOperation::Fill => {
                let now = &layer.fill.settings;
                compare(&Self::filled(&self.fill.as_ref()?.settings, now), now)
            }
            VectorOperation::Cut => {
                let now = &layer.cut.settings;
                compare(&self.scalar(&self.cut.as_ref()?.settings, now), now)
            }
            VectorOperation::Info => return None,
        })
    }

    /// This material as the layer was just given it: with the recipes picked
    /// for the layer when they are not the material's first choice. `None`
    /// when the layer's settings are not the material's.
    fn given_to(&self, layer: &VectorAssignment) -> Option<Self> {
        let mut link = self.clone();
        if let MaterialSource::Catalogue { material_id } = self.source {
            let own = |origin: &ProfileOrigin| {
                matches!(origin, ProfileOrigin::OfficialRecipe { provenance }
                    if provenance.recipe_key.material_id == material_id)
            };
            if own(&layer.score.origin) {
                link.score = Some(layer.score.clone());
            }
            if own(&layer.fill.origin) {
                link.fill = Some(layer.fill.clone());
            }
            if own(&layer.cut.origin) {
                link.cut = Some(layer.cut.clone());
            }
        }
        link.changes(layer)?.is_empty().then_some(link)
    }

    /// The same material as the library or the catalogue has it now, for the
    /// fitted laser module.
    pub fn now(
        &self,
        recipes: &[&UserRecipe],
        catalogue: Option<(&Catalogue, &str)>,
        module: LaserModule,
    ) -> Option<Self> {
        match &self.source {
            MaterialSource::Recipe { id, name } => recipes
                .iter()
                .find(|recipe| {
                    recipe.id == *id
                        && recipe.details.name == *name
                        && recipe.details.material == self.name
                })
                .map(|recipe| Self::from_recipe(recipe)),
            MaterialSource::Catalogue { material_id } => {
                let (catalogue, digest) = catalogue?;
                // The recipes the layer has stay picked while they still fit.
                let mut defaults = VectorAssignment::defaults(0);
                if let Some(score) = &self.score {
                    defaults.score = score.clone();
                }
                if let Some(fill) = &self.fill {
                    defaults.fill = fill.clone();
                }
                if let Some(cut) = &self.cut {
                    defaults.cut = cut.clone();
                }
                let request = ApplyCanvasMaterial {
                    scope: OutputScope::PRIMARY,
                    material_choice: MaterialChoice::Catalogue {
                        material_id: *material_id,
                    },
                    explicit_variants: Vec::new(),
                    laser_power_code: Some(module),
                    expected_catalogue_sha256: Some(digest.into()),
                    expected_selection_epoch: 0,
                    expected_context_fingerprint: String::new(),
                };
                let old = MaterialContext {
                    material: Some(crate::material_context::MaterialIdentity {
                        id: *material_id,
                        name: self.name.clone(),
                        category: String::new(),
                        catalogue_snapshot_sha256: digest.into(),
                        source_manifest_sha256: String::new(),
                        source_detail_sha256: String::new(),
                    }),
                    effective_thickness_mm: self.thickness_mm.unwrap_or(0.),
                    defaults: Some(defaults),
                    ..Default::default()
                };
                let context = project_context(catalogue, digest, &request, Some(&old)).ok()?;
                Self::from_context(&context)
            }
        }
    }

    /// Whether an operation still has exactly what this material gave.
    fn gave(&self, operation: &VectorAssignment) -> bool {
        self.changes(operation)
            .is_some_and(|changes| changes.is_empty())
    }

    /// Whether there are settings for one of the layer's operations.
    fn serves(&self, layer: &Layer) -> bool {
        std::iter::once(&layer.settings)
            .chain(layer.more.iter().map(|operation| &operation.settings))
            .any(|settings| self.has(settings.active_operation))
    }

    /// How the material `now` compares with what `layer` was given.
    pub fn state(&self, now: Option<&Self>, layer: &Layer) -> MaterialState {
        let settings = |link: &Self| {
            (
                link.thickness_mm,
                link.score.as_ref().map(|p| p.settings),
                link.fill.as_ref().map(|p| p.settings.clone()),
                link.cut.as_ref().map(|p| p.settings),
            )
        };
        match now {
            Some(now) if now.serves(layer) => {
                if settings(now) == settings(self) {
                    MaterialState::Same
                } else {
                    MaterialState::Changed
                }
            }
            _ => MaterialState::Unavailable,
        }
    }
}

impl Layer {
    pub fn linked_material(&self) -> Option<LinkedMaterial> {
        let link = self.material.as_ref()?;
        Some(LinkedMaterial {
            title: link.title(),
            thickness_mm: link.thickness_mm,
            changed: link.changes(&self.settings).unwrap_or_default(),
            changed_operations: (self.more.iter().zip(2..))
                .filter_map(|(operation, number)| {
                    let changed = link.changes(&operation.settings)?;
                    (!changed.is_empty()).then_some(ChangedOperation { number, changed })
                })
                .collect(),
            state: None,
        })
    }

    /// Whether an update could change something: with several operations, only
    /// those as the material gave them take its new settings.
    pub fn takes_material_update(&self, state: Option<MaterialState>) -> bool {
        let Some(link) = &self.material else {
            return false;
        };
        let changed = state == Some(MaterialState::Changed);
        if self.more.is_empty() {
            return changed
                || state != Some(MaterialState::Unavailable)
                    && link
                        .changes(&self.settings)
                        .is_some_and(|changes| !changes.is_empty());
        }
        changed && (link.gave(&self.settings) || self.more.iter().any(|o| link.gave(&o.settings)))
    }
}

impl Document {
    /// Link the layers of `ids` whose settings are now `material`'s. A sheet
    /// that never used layers gets its one layer listed for it, unless its
    /// objects differ: then no single link would be true.
    pub fn link_layers(&mut self, ids: &HashSet<u64>, material: &LayerMaterial) {
        if self.layers.is_empty() {
            let mut all = self.processing_settings.iter();
            let first = all.next();
            if first.is_none_or(|first| !all.all(|a| a.same_settings(first))) {
                return;
            }
        }
        self.list_layers();
        let followers = |layer: u8| {
            self.processing_settings
                .iter()
                .any(|a| a.layer == layer && a.follow_layer && ids.contains(&a.shape_id))
        };
        for entry in &mut self.layers {
            if !followers(entry.layer) {
                continue;
            }
            let catalogue =
                |link: &LayerMaterial| matches!(link.source, MaterialSource::Catalogue { .. });
            match material.given_to(&entry.settings) {
                Some(link) => entry.material = Some(link),
                // The sheet has one catalogue material; the old one is gone.
                None if catalogue(material) && entry.material.as_ref().is_some_and(catalogue) => {
                    entry.material = None;
                }
                None => {}
            }
        }
    }

    /// Give a layer the values its material has now. In a list, operations
    /// that were changed by hand stay as they are.
    pub fn update_layer_material(
        &mut self,
        layer: u8,
        now: LayerMaterial,
    ) -> Result<(), DocumentError> {
        let entry = self
            .layers
            .iter_mut()
            .find(|entry| entry.layer == layer)
            .ok_or("No objects are on that layer")?;
        if !now.serves(entry) {
            return Err(format!(
                "{} has no {} settings for this laser module",
                now.title(),
                entry.settings.active_operation.label()
            )
            .into());
        }
        let old = entry.material.replace(now.clone());
        let list = !entry.more.is_empty();
        let update = |settings: &VectorAssignment| {
            now.has(settings.active_operation)
                && (!list || old.as_ref().is_some_and(|old| old.gave(settings)))
        };
        let mut updated = false;
        if update(&entry.settings) {
            now.give(&mut entry.settings);
            updated = true;
        }
        for operation in &mut entry.more {
            if update(&operation.settings) {
                now.give(&mut operation.settings);
                *operation = LayerOperation {
                    air: operation.air,
                    ..LayerOperation::new(&operation.settings, operation.output)
                };
                updated = true;
            }
        }
        if !updated {
            return Err(
                "Nothing to update: the operations this material has settings for were changed by hand"
                    .into(),
            );
        }
        entry.settings.validate()?;
        entry.validate_operations()?;
        let settings = entry.settings.clone();
        for a in &mut self.processing_settings {
            if a.layer == layer && a.follow_layer {
                a.take_settings(&settings);
            }
        }
        Ok(())
    }
}
