//! Several laser operations on one layer. A layer's first operation is its own
//! settings, which its objects follow; the further ones are listed here and run
//! after it on the same objects, each with its own settings and switch.
//!
//! The project keeps one copy of the artwork. [`Document::for_output`] gives
//! every further operation its own copy of the objects just before planning, so
//! Preview, times, order and the job all come from the same list.
use crate::layers::Layer;
use crate::material_context::{ProfileOrigin, RetainedProfile, VectorAssignment, VectorOperation};
use crate::model::{Document, DocumentError, MAX_SHAPES};
use crate::output::OutputScope;
use crate::tool::Tool;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;

/// Operations of one layer, the first included.
pub const MAX_OPERATIONS: usize = 8;

/// Copies have the top bit set, then the operation's place, then the id of the
/// object they stand for. They exist only while a job is prepared.
const COPY: u64 = 1 << 63;
const STEP_SHIFT: u32 = 56;
const SOURCE: u64 = (1 << STEP_SHIFT) - 1;

/// The object a prepared item comes from.
pub fn source_id(id: u64) -> u64 {
    if id & COPY == 0 { id } else { id & SOURCE }
}
/// The place of a prepared item's operation in its layer, 0 first.
pub fn operation_index(id: u64) -> usize {
    if id & COPY == 0 {
        0
    } else {
        ((id & !COPY) >> STEP_SHIFT) as usize
    }
}
fn copy_id(id: u64, index: usize) -> u64 {
    COPY | (index as u64) << STEP_SHIFT | id
}

/// An operation a layer runs after its first one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerOperation {
    /// Whether it goes out with the job.
    #[serde(
        default = "crate::layers::yes",
        skip_serializing_if = "crate::layers::is_yes"
    )]
    pub output: bool,
    /// Its settings; `shape_id` is 0.
    pub settings: VectorAssignment,
    #[serde(default, skip_serializing_if = "crate::air::OperationAir::is_default")]
    pub air: crate::air::OperationAir,
}

impl LayerOperation {
    /// Operations after the first never carry a material recipe's name: the
    /// recipe was checked for the first one only.
    pub fn new(settings: &VectorAssignment, output: bool) -> Self {
        fn detach<T>(profile: &mut RetainedProfile<T>) {
            if matches!(profile.origin, ProfileOrigin::OfficialRecipe { .. }) {
                profile.origin = ProfileOrigin::Custom;
            }
        }
        let mut settings = settings.clone();
        settings.shape_id = 0;
        settings.follow_layer = true;
        settings.hand_tabs = Vec::new();
        settings.start_points = Vec::new();
        detach(&mut settings.score);
        detach(&mut settings.fill);
        detach(&mut settings.cut);
        detach(&mut settings.foil);
        detach(&mut settings.blade);
        detach(&mut settings.cutting_blade);
        detach(&mut settings.rotary_blade);
        detach(&mut settings.pen);
        Self {
            output,
            settings,
            air: Default::default(),
        }
    }
}

impl Layer {
    /// How many operations the layer runs.
    pub fn operation_count(&self) -> usize {
        1 + self.more.len()
    }
    /// The same layer as another colour.
    pub fn on_colour(&self, layer: u8) -> Self {
        let mut entry = self.clone();
        entry.layer = layer;
        entry.settings.layer = layer;
        for operation in &mut entry.more {
            operation.settings.layer = layer;
        }
        entry
    }
    /// Whether both run the same operations, switched on and off alike.
    fn same_operations(&self, other: &Self) -> bool {
        (self.tool, self.on_mat()) == (other.tool, other.on_mat())
            && self.first_output == other.first_output
            && self.air == other.air
            && self.settings.same_settings(&other.settings)
            && (self.more.iter().map(|o| o.output)).eq(other.more.iter().map(|o| o.output))
            && (self.more.iter().zip(&other.more))
                .all(|(a, b)| a.air == b.air && a.settings.same_settings(&b.settings))
    }
    /// With every operation off, the layer is off as a whole, whatever its tool.
    pub(crate) fn any_operation_on(&self) -> bool {
        self.first_output || self.more.iter().any(|o| o.output)
    }
    fn index(&self, number: usize) -> Result<usize, DocumentError> {
        (1..=self.operation_count())
            .contains(&number)
            .then(|| number - 1)
            .ok_or_else(|| "The layer has no operation with that number".into())
    }
    fn operations(&self) -> Vec<LayerOperation> {
        std::iter::once(LayerOperation {
            output: self.first_output,
            settings: self.settings.clone(),
            air: self.air,
        })
        .chain(self.more.iter().cloned())
        .collect()
    }
    fn set_operations(&mut self, mut operations: Vec<LayerOperation>) {
        let first = operations.remove(0);
        self.settings.take_settings(&first.settings);
        self.first_output = first.output;
        self.air = first.air;
        self.more = operations
            .into_iter()
            .map(|operation| LayerOperation {
                air: operation.air,
                ..LayerOperation::new(&operation.settings, operation.output)
            })
            .collect();
        for operation in &mut self.more {
            operation.settings.layer = self.layer;
        }
        // A single operation has only the layer's own switch.
        if self.more.is_empty() {
            self.output &= std::mem::replace(&mut self.first_output, true);
        }
    }
    pub fn validate_operations(&self) -> Result<(), DocumentError> {
        if self.more.is_empty() {
            return if self.first_output {
                Ok(())
            } else {
                Err("A layer with one operation is switched off as a whole".into())
            };
        }
        if self.operation_count() > MAX_OPERATIONS {
            return Err(format!("A layer runs at most {MAX_OPERATIONS} operations").into());
        }
        if !self.settings.active_operation.is_output() {
            return Err("Info can't be combined with other operations; remove those first".into());
        }
        for operation in &self.more {
            let settings = &operation.settings;
            if !settings.active_operation.is_output() {
                return Err("Info can't be one of several operations".into());
            }
            if settings != &LayerOperation::new(settings, true).settings
                || settings.layer != self.layer
            {
                return Err("A layer operation has settings that belong to an object".into());
            }
            settings.validate()?;
        }
        Ok(())
    }
}

impl Document {
    fn layer_mut(&mut self, layer: u8) -> Result<&mut Layer, DocumentError> {
        (self.layers.iter_mut())
            .find(|entry| entry.layer == layer)
            .ok_or_else(|| "No objects are on that layer".into())
    }
    /// Change a layer's list; its objects follow the operation now first.
    fn edit_operations(
        &mut self,
        layer: u8,
        edit: impl FnOnce(&Layer, &mut Vec<LayerOperation>) -> Result<(), DocumentError>,
    ) -> Result<(), DocumentError> {
        let entry = self.layer_mut(layer)?;
        let mut operations = entry.operations();
        edit(entry, &mut operations)?;
        entry.set_operations(operations);
        entry.validate_operations()?;
        let settings = entry.settings.clone();
        for a in &mut self.processing_settings {
            if a.layer == layer && a.follow_layer {
                a.take_settings(&settings);
            }
        }
        Ok(())
    }
    /// Run `operation` on the layer after the ones it has, starting with the
    /// settings the layer keeps for it.
    pub fn add_layer_operation(
        &mut self,
        layer: u8,
        operation: VectorOperation,
    ) -> Result<(), DocumentError> {
        self.edit_operations(layer, |entry, operations| {
            let mut added = LayerOperation::new(&entry.settings, true);
            added.settings.active_operation = operation;
            operations.push(added);
            Ok(())
        })
    }
    /// Remove operation `number` (1 first); the last one stays.
    pub fn remove_layer_operation(
        &mut self,
        layer: u8,
        number: usize,
    ) -> Result<(), DocumentError> {
        self.edit_operations(layer, |entry, operations| {
            let index = entry.index(number)?;
            if operations.len() == 1 {
                return Err("A layer needs at least one operation".into());
            }
            operations.remove(index);
            Ok(())
        })
    }
    /// Move operation `number` to place `to` in its layer (1 first).
    pub fn move_layer_operation(
        &mut self,
        layer: u8,
        number: usize,
        to: usize,
    ) -> Result<(), DocumentError> {
        self.edit_operations(layer, |entry, operations| {
            let (from, to) = (entry.index(number)?, entry.index(to)?);
            let moved = operations.remove(from);
            operations.insert(to, moved);
            Ok(())
        })
    }

    /// What the vector objects of `ids` bring to a colour that is not in use
    /// yet: the list their layer runs, if it has several operations, its tool,
    /// whether it is on the electrostatic mat and whether they go out. Objects with their own settings run no list.
    /// Refused when the objects come from layers that differ in either, since
    /// one colour can't keep both; `replaced` says that the colour's saved
    /// default takes the place of the operations. Layers are listed already.
    pub fn list_for_new_colour(
        &self,
        ids: &[u64],
        replaced: bool,
    ) -> Result<(Option<Layer>, Tool, bool, bool), DocumentError> {
        // What the followers run: a list or one operation, and whether that is
        // Info, which never burns.
        let mut found: Option<(Option<&Layer>, bool)> = None;
        let mut output = None;
        let mut tool = None;
        let mut same = true;
        for entry in &self.layers {
            let objects = || {
                (self.processing_settings.iter())
                    .filter(|a| a.layer == entry.layer && ids.contains(&a.shape_id))
            };
            if objects().next().is_none() {
                continue;
            }
            let made = (entry.tool, entry.on_mat());
            same &= *tool.get_or_insert(made) == made;
            let mut on = self.layer_output(entry.layer);
            if objects().any(|a| a.follow_layer) {
                let runs = (!replaced && !entry.more.is_empty()).then_some(entry);
                // The list brings its own switches along.
                on = runs.map_or(on, |entry| entry.output);
                let info = !replaced && !entry.settings.active_operation.is_output();
                let (list, was_info) = *found.get_or_insert((runs, info));
                same &= info == was_info;
                same &= match (list, runs) {
                    (Some(a), Some(b)) => a.same_operations(b),
                    (a, b) => a.is_none() && b.is_none(),
                };
            }
            same &= *output.get_or_insert(on) == on;
        }
        if !same {
            return Err(
                "These objects come from layers with different tools, mat settings, operations or Output. \
                        Move them to the new colour one layer at a time."
                    .into(),
            );
        }
        let list = found.and_then(|(list, _)| list);
        let (tool, on_mat) = tool.unwrap_or_default();
        Ok((list.cloned(), tool, on_mat, output.unwrap_or(true)))
    }

    /// Objects that come with an operation of their own, such as a test's
    /// labels, run only that one where their layer has a list.
    pub fn keep_own_operation(&mut self, ids: &[u64]) {
        for a in &mut self.processing_settings {
            if ids.contains(&a.shape_id)
                && (self.layers.iter()).any(|e| e.layer == a.layer && !e.more.is_empty())
            {
                a.follow_layer = false;
            }
        }
    }

    /// Make `source`, artwork about to be pasted here, be made as it was where
    /// it was copied. Where a colour's lists differ, artwork with a list moves
    /// to a free colour with it, and artwork with one operation keeps just that
    /// one. Where its tools or mat settings differ, the artwork always moves.
    pub fn fit_pasted_operations(&mut self, source: &mut Document) -> Result<(), DocumentError> {
        let lists = |d: &Document| {
            (d.layers.iter()).any(|entry| !entry.more.is_empty() || !entry.tool.is_laser())
        };
        if !lists(self) && !lists(source) {
            return Ok(());
        }
        self.list_layers();
        source.list_layers();
        for index in 0..source.layers.len() {
            let entry = &source.layers[index];
            let Some(here) = self.layer(entry.layer) else {
                continue;
            };
            let same = entry.same_operations(here);
            let same_tool = entry.tool == here.tool && entry.on_mat() == here.on_mat();
            if same || (same_tool && entry.more.is_empty() && here.more.is_empty()) {
                continue;
            }
            let from = entry.layer;
            if same_tool && entry.more.is_empty() {
                for a in &mut source.processing_settings {
                    a.follow_layer &= a.layer != from;
                }
                continue;
            }
            let free = (1..=crate::layers::LAYER_COUNT)
                .find(|layer| self.layer(*layer).is_none() && source.layer(*layer).is_none())
                .ok_or(
                    "The copied layer has its own tool or operations and no colour is free for it here",
                )?;
            let entry = &mut source.layers[index];
            *entry = entry.on_colour(free);
            for a in &mut source.processing_settings {
                if a.layer == from {
                    a.layer = free;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn validate_layer_operations(&self) -> Result<(), DocumentError> {
        let more: HashMap<u8, usize> = (self.layers.iter())
            .filter(|entry| !entry.more.is_empty())
            .map(|entry| (entry.layer, entry.more.len()))
            .collect();
        if more.is_empty() {
            return Ok(());
        }
        let copies: usize = (self.processing_settings.iter())
            .filter(|a| a.follow_layer)
            .filter_map(|a| more.get(&a.layer))
            .sum();
        if self.shapes.len() + copies > MAX_SHAPES {
            return Err(format!(
                "The layers' operations add up to more than {MAX_SHAPES} objects to process"
            )
            .into());
        }
        if self.shapes.iter().any(|shape| shape.id() > SOURCE) {
            return Err("Object ids are too large for several operations on a layer".into());
        }
        Ok(())
    }

    /// The document as the job runs it: [`Document::masked`], with a copy of
    /// the objects for each further operation of their layer. Prepared items
    /// keep the copies' ids; [`source_id`] gives the object back. Objects with
    /// their own settings run those only, and tools other than the laser only
    /// know the first operation.
    pub fn for_output(&self) -> Result<Cow<'_, Self>, DocumentError> {
        let listed =
            |entry: &Layer| !entry.more.is_empty() && self.layer_tool(entry.layer).is_laser();
        if !self.layers.iter().any(listed) {
            return self.masked();
        }
        let mut next = self.clone();
        next.several_operations = true;
        // Every copy of an object, for what refers to it.
        let mut copies: HashMap<u64, Vec<u64>> = HashMap::new();
        let mut switched_off = Vec::new();
        let places: HashMap<u64, usize> = (self.shapes.iter().enumerate())
            .map(|(at, shape)| (shape.id(), at))
            .collect();
        for entry in &mut next.layers {
            entry.output &= entry.any_operation_on();
            if !self.layer_tool(entry.layer).is_laser() {
                // Kept in the project for when the layer is lasered again.
                entry.more.clear();
                entry.first_output = true;
                continue;
            }
            let more = std::mem::take(&mut entry.more);
            let first_output = std::mem::replace(&mut entry.first_output, true);
            if more.is_empty() {
                continue;
            }
            for object in &self.processing_settings {
                if object.layer != entry.layer || !object.follow_layer {
                    continue;
                }
                let id = object.shape_id;
                // A clipping mask runs none of them.
                if self.clip_masks.iter().any(|clip| clip.mask == id) {
                    continue;
                }
                let Some(&at) = places.get(&id) else {
                    continue;
                };
                if !first_output {
                    switched_off.push(id);
                }
                for (index, operation) in more.iter().enumerate() {
                    if !operation.output {
                        continue;
                    }
                    let copy = copy_id(id, index + 1);
                    let mut shape = self.shapes[at].clone();
                    shape.set_id(copy);
                    next.shapes.push(shape);
                    let mut settings = object.clone();
                    settings.shape_id = copy;
                    settings.take_settings(&operation.settings);
                    next.processing_settings.push(settings);
                    copies.entry(id).or_default().push(copy);
                }
            }
        }
        next.processing_settings.sort_by_key(|a| a.shape_id);
        let of = |ids: &[u64]| -> Vec<u64> {
            (ids.iter().filter_map(|id| copies.get(id)).flatten())
                .copied()
                .collect()
        };
        for clip in &mut next.clip_masks {
            clip.members.extend(of(&clip.members));
        }
        let hidden = of(&next.hidden_shape_ids);
        crate::object_state::set_ids(&mut next.hidden_shape_ids, &hidden, true);
        let off: Vec<u64> = (next.output_scopes.iter())
            .flat_map(|scope| of(&scope.disabled_shape_ids))
            .chain(switched_off)
            .collect();
        next.set_output_ids(OutputScope::PRIMARY, &off, false);
        for scale in &self.power_scales {
            for &shape_id in copies.get(&scale.shape_id).into_iter().flatten() {
                next.power_scales
                    .push(crate::power_scale::PowerScale { shape_id, ..*scale });
            }
        }
        next.power_scales.sort_by_key(|scale| scale.shape_id);
        for key in &self.planning_assignments {
            for &shape_id in copies.get(&key.shape_id).into_iter().flatten() {
                next.planning_assignments
                    .push(crate::model::PlanningAssignment { shape_id, ..*key });
            }
        }
        Ok(Cow::Owned(next.masked()?.into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Shape;

    fn document() -> Document {
        let square = |id: u64| Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x: 20. * id as f64,
            y: 10.,
            width: 10.,
            height: 10.,
            transform: Default::default(),
        };
        let mut document = Document {
            shapes: (1..=3).map(square).collect(),
            processing_settings: (1..=3).map(VectorAssignment::defaults).collect(),
            ..Document::default()
        };
        document.list_layers();
        document
    }
    fn operations(document: &Document) -> Vec<(VectorOperation, bool)> {
        (document.layers[0].operations().iter())
            .map(|o| (o.settings.active_operation, o.output))
            .collect()
    }

    #[test]
    fn a_single_operation_is_saved_and_output_as_before() {
        let document = document();
        let json = serde_json::to_value(&document).unwrap();
        for field in ["more", "first_output"] {
            assert!(json["layers"][0].get(field).is_none());
        }
        assert!(json.get("several_operations").is_none());
        assert!(matches!(document.for_output().unwrap(), Cow::Borrowed(_)));
        // Adding and removing an operation leaves no trace.
        let mut edited = document.clone();
        edited.add_layer_operation(1, VectorOperation::Cut).unwrap();
        edited.remove_layer_operation(1, 2).unwrap();
        assert_eq!(edited, document);
    }

    #[test]
    fn the_list_is_edited_in_order_and_objects_follow_the_first() {
        use VectorOperation::*;
        let mut d = document();
        d.add_layer_operation(1, Fill).unwrap();
        d.add_layer_operation(1, Cut).unwrap();
        assert_eq!(operations(&d), [(Score, true), (Fill, true), (Cut, true)]);
        d.move_layer_operation(1, 3, 1).unwrap();
        assert_eq!(operations(&d), [(Cut, true), (Score, true), (Fill, true)]);
        assert!(
            d.processing_settings
                .iter()
                .all(|a| a.active_operation == Cut)
        );
        d.validate().unwrap();
        let json = serde_json::to_vec(&d).unwrap();
        assert_eq!(serde_json::from_slice::<Document>(&json).unwrap(), d);
        for bad in [0, 4] {
            assert!(d.remove_layer_operation(1, bad).is_err());
            assert!(d.move_layer_operation(1, 1, bad).is_err());
        }
        assert!(d.clone().add_layer_operation(1, Info).is_err());
        assert!(d.clone().add_layer_operation(9, Cut).is_err());
        // Removing the first leaves the next one in its place, and a switched
        // off survivor switches the layer off.
        d.layers[0].more[1].output = false;
        d.remove_layer_operation(1, 1).unwrap();
        d.remove_layer_operation(1, 1).unwrap();
        assert_eq!(operations(&d), [(Fill, true)]);
        assert!(!d.layers[0].output);
        assert!(d.remove_layer_operation(1, 1).is_err());
        for _ in 1..MAX_OPERATIONS {
            d.add_layer_operation(1, Cut).unwrap();
        }
        assert!(d.add_layer_operation(1, Cut).is_err());
    }

    #[test]
    fn output_gives_each_operation_its_objects_with_their_own_state() {
        use VectorOperation::*;
        let mut d = document();
        d.add_layer_operation(1, Fill).unwrap();
        d.add_layer_operation(1, Cut).unwrap();
        d.layers[0].more[1].settings.cut.settings.power_percent = 60.;
        // The second object has its own settings, the third is hidden.
        d.processing_settings[1].follow_layer = false;
        d.hidden_shape_ids = vec![3];
        d.set_power_scale(&[1], 50.);
        let run = |d: &Document| -> Vec<(u64, VectorOperation)> {
            let output = d.for_output().unwrap();
            output.validate().unwrap();
            assert_eq!(output.for_output().unwrap(), output, "expanded once");
            (output.output_shapes(OutputScope::PRIMARY))
                .map(|shape| {
                    let binding = output.vector_assignment(shape.id()).unwrap();
                    (source_id(shape.id()), binding.active_operation)
                })
                .collect()
        };
        assert_eq!(run(&d), [(1, Score), (2, Score), (1, Fill), (1, Cut)]);
        let output = d.for_output().unwrap().into_owned();
        let cut = output.vector_assignment(copy_id(1, 2)).unwrap();
        assert_eq!(cut.cut.settings.power_percent, 30., "scaled once");
        d.layers[0].first_output = false;
        d.layers[0].more[0].output = false;
        d.validate().unwrap();
        assert_eq!(run(&d), [(2, Score), (1, Cut)]);
        d.set_output_ids(OutputScope::PRIMARY, &[1], false);
        assert_eq!(run(&d), [(2, Score)]);
        d.layers[0].output = false;
        assert_eq!(run(&d), []);
        // Other tools only know the first operation.
        d.tool = crate::tool::Tool::Pen;
        assert!(d.for_output().unwrap().shapes.len() == 3);
    }

    #[test]
    fn unusable_lists_in_a_file_are_refused() {
        let good = {
            let mut d = document();
            d.add_layer_operation(1, VectorOperation::Cut).unwrap();
            d
        };
        good.validate().unwrap();
        let refused = |edit: &dyn Fn(&mut Document)| {
            let mut d = good.clone();
            edit(&mut d);
            assert!(d.validate().is_err());
        };
        refused(&|d| d.layers[0].settings.active_operation = VectorOperation::Info);
        refused(&|d| d.layers[0].more[0].settings.active_operation = VectorOperation::Info);
        refused(&|d| d.layers[0].more[0].settings.shape_id = 4);
        refused(&|d| d.layers[0].more[0].settings.layer = 2);
        refused(&|d| d.layers[0].more[0].settings.cut.settings.power_percent = 400.);
        refused(&|d| {
            let one = d.layers[0].more[0].clone();
            d.layers[0].more = vec![one; MAX_OPERATIONS];
        });
        refused(&|d| {
            d.layers[0].more.clear();
            d.layers[0].first_output = false;
        });
        refused(&|d| {
            d.shapes[0].set_id(SOURCE + 1);
            d.processing_settings[0].shape_id = SOURCE + 1;
            d.processing_settings.sort_by_key(|a| a.shape_id);
        });
    }
}
