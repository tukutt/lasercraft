//! The cut list: put objects on a layer, edit a layer and reorder layers,
//! each in one history step.
use super::*;
use crate::layer_material::{LayerMaterial, MaterialState};
use crate::layers::{CutListRow, Layer, LayerEdit, validate_layer_number};

/// Line `number` of the run order, 1 first.
fn run_line(
    document: &Document,
    number: usize,
) -> Result<crate::run_order::WorkLine, CompositionError> {
    (number.checked_sub(1))
        .and_then(|index| document.work_plan().lines.into_iter().nth(index))
        .ok_or_else(|| CompositionError::validation("The run order has no line with that number"))
}

impl Controller {
    /// The layers in use, in the order the job runs them.
    pub fn cut_list(&self) -> Vec<CutListRow> {
        let states = self.layer_material_states();
        let mut rows = self.document().cut_list();
        for row in &mut rows {
            if let Some(material) = &mut row.material {
                material.state = states
                    .iter()
                    .find(|(layer, _)| *layer == row.layer)
                    .map(|(_, state)| *state);
            }
        }
        rows
    }

    /// A linked material as this computer has it now, for the fitted module.
    fn material_now(&self, link: &LayerMaterial) -> Option<LayerMaterial> {
        let shared = self.recipes.0.lock().expect("recipe library lock");
        let recipes = shared
            .as_ref()
            .map(|library| library.listed(false))
            .unwrap_or_default();
        link.now(&recipes, self.material_catalogue(), self.laser_module())
    }

    /// The library's settings for each blade the layers use, on the sheet's
    /// material.
    pub fn material_blade_settings(
        &self,
    ) -> Vec<(crate::tool::Tool, crate::material_context::BladeSettings)> {
        let document = self.document();
        let blades = (crate::tool::Tool::ALL.into_iter())
            .filter(|tool| tool.is_blade() && document.layers.iter().any(|e| e.tool == *tool));
        let material = (document.material_contexts.first())
            .and_then(|context| context.material.as_ref())
            .map(|material| material.id);
        match (material, self.material_catalogue()) {
            (Some(id), Some((catalogue, _))) => blades
                .flat_map(|blade| {
                    let offered = catalogue.blade_settings(id, blade);
                    offered.into_iter().map(move |settings| (blade, settings))
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether each linked layer's material still has the settings it gave.
    pub fn layer_material_states(&self) -> Vec<(u8, MaterialState)> {
        (self.document().layers.iter())
            .filter_map(|entry| {
                let link = entry.material.as_ref()?;
                let now = self.material_now(link);
                Some((entry.layer, link.state(now.as_ref(), entry)))
            })
            .collect()
    }

    /// Give a layer the settings its material has now, for the fitted laser
    /// module. Only ever on request; one undo step.
    pub fn update_layer_material(&mut self, layer: u8) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        self.document().require_laser_layer(layer)?;
        validate_layer_number(layer)?;
        let link = self.layer_link(layer)?;
        let now = self.material_now(&link).ok_or_else(|| {
            CompositionError::validation(format!(
                "{} is not in this computer's materials",
                link.title()
            ))
        })?;
        let mut next = self.document().clone();
        next.update_layer_material(layer, now)?;
        self.remember_processing_changes(&next)?;
        self.commit_layers(next)
    }

    /// Forget which material a layer's settings came from; they stay.
    pub fn unlink_layer_material(&mut self, layer: u8) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        validate_layer_number(layer)?;
        self.layer_link(layer)?;
        let mut next = self.document().clone();
        for entry in &mut next.layers {
            if entry.layer == layer {
                entry.material = None;
            }
        }
        self.commit_layers(next)
    }

    fn layer_link(&self, layer: u8) -> Result<LayerMaterial, CompositionError> {
        self.document()
            .layer(layer)
            .and_then(|entry| entry.material.clone())
            .ok_or_else(|| CompositionError::validation("That layer is not linked to a material"))
    }

    /// Put the targets' vector objects on `layer` (colour 1-16) following its
    /// settings. A colour not in use yet becomes a layer with its saved
    /// default, or else with everything the objects' own layer runs; its
    /// Output switch comes from their layer either way.
    pub fn set_targets_layer(
        &mut self,
        targets: &[SelectionTarget],
        layer: u8,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        validate_layer_number(layer)?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        next.list_layers();
        let mut settings = next.layer(layer).map(|entry| entry.settings.clone());
        let mut runs_list = false;
        if settings.is_none() {
            let default = self.layer_default(layer);
            let default_mat = default.as_ref().and_then(|d| d.electrostatic_mat);
            let default = default.map(|default| default.entry());
            let (list, tool, on_mat, output) = next.list_for_new_colour(&ids, default.is_some())?;
            runs_list = list.is_some();
            let entry = default.or_else(|| list.map(|list| list.on_colour(layer)));
            settings = entry.as_ref().map(|entry| entry.settings.clone());
            let first = (next.processing_settings.iter()).find(|a| ids.contains(&a.shape_id));
            let entry =
                entry.or_else(|| first.map(|a| Layer::with_operations(layer, a, true, vec![])));
            if let Some(entry) =
                entry.filter(|entry| !entry.more.is_empty() || !output || !tool.is_laser())
            {
                next.layers.push(Layer {
                    output,
                    tool,
                    electrostatic_mat: default_mat.unwrap_or(on_mat),
                    name: None,
                    ..entry
                });
            }
        }
        let (mut link, mut air) = (None, None);
        for a in &mut next.processing_settings {
            if ids.contains(&a.shape_id) {
                if settings.is_none() && a.follow_layer {
                    let from = self.document().layer(a.layer);
                    link = from.and_then(|from| from.material.clone());
                    air = from.map(|from| from.air);
                }
                let settings = settings.get_or_insert_with(|| a.clone());
                a.layer = layer;
                // Beside a list, an object with its own settings runs just those.
                if a.follow_layer || !runs_list {
                    a.follow_layer = true;
                    a.take_settings(settings);
                }
            }
        }
        let shapes = ids.iter().any(|id| next.vector_operation(*id).is_some());
        let printed: Vec<u64> = (ids.iter().copied())
            .filter(|id| next.image_print_layer(*id).is_some())
            .collect();
        if !printed.is_empty() && (!shapes || next.layer_tool(layer).prints()) {
            next.print_images(&printed, Some(layer))?;
        } else if !shapes {
            return Err(CompositionError::validation("Select vector objects"));
        }
        // A new colour that keeps the object's settings keeps their material and air.
        if link.is_some() || air.is_some() {
            next.list_layers();
            for entry in &mut next.layers {
                if entry.layer == layer {
                    entry.air = air.take().unwrap_or(entry.air);
                    entry.material = link.take();
                }
            }
        }
        self.commit_layers(next)
    }

    /// Change a layer's Output switch or settings; its following objects
    /// take the new settings.
    pub fn set_layer(&mut self, edit: &LayerEdit) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        edit.apply(&mut next)?;
        if edit.operation.is_some() || edit.fill.is_some() {
            next.outline_open_paths(edit.layer);
        }
        if next == *self.document {
            return Ok(false);
        }
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        if edit.remember {
            self.remember_processing_changes(&next)?;
        }
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(true)
    }

    /// Give the targets' vector objects settings of their own, which start as
    /// their layer's, or make them follow their layer again.
    pub fn customise_targets(
        &mut self,
        targets: &[SelectionTarget],
        customise: bool,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut next = self.document().clone();
        next.list_layers();
        let on: Vec<(u64, u8)> = (next.processing_settings.iter())
            .filter(|a| ids.contains(&a.shape_id))
            .map(|a| (a.shape_id, a.layer))
            .collect();
        if on.is_empty() {
            return Err(CompositionError::validation("Select vector objects"));
        }
        if (on.iter()).any(|(_, layer)| next.layer_tool(*layer).prints()) {
            return Err(CompositionError::validation(
                "A layer is printed in one go: put the object on another layer to print it with other settings",
            ));
        }
        for a in &mut next.processing_settings {
            if !ids.contains(&a.shape_id) {
                continue;
            }
            a.follow_layer = !customise;
            if let Some(entry) = (next.layers.iter()).find(|entry| entry.layer == a.layer)
                && !customise
            {
                a.take_settings(&entry.settings);
            }
        }
        if !customise {
            for layer in on.iter().map(|(_, layer)| *layer) {
                next.outline_open_paths(layer);
            }
            if (next.processing_settings.iter())
                .any(|a| ids.contains(&a.shape_id) && !a.follow_layer)
            {
                return Err(CompositionError::validation(
                    "An open line can't be filled like the rest of its layer, so it keeps its own settings",
                ));
            }
        }
        self.commit_layers(next)
    }

    /// List a layer without objects: `layer`, or the first free colour. It has
    /// its colour's saved default, or else the remembered settings. Returns it.
    pub fn add_layer(
        &mut self,
        layer: Option<u8>,
        name: Option<&str>,
    ) -> Result<u8, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        let free = |layer: &u8| next.layer(*layer).is_none();
        let layer = layer
            .or_else(|| (1..=crate::layers::LAYER_COUNT).find(free))
            .ok_or_else(|| CompositionError::validation("All 16 layer colours are in use"))?;
        validate_layer_number(layer)?;
        let mut entry = match self.layer_default(layer) {
            Some(default) => Layer {
                electrostatic_mat: default.electrostatic_mat.unwrap_or(false),
                ..default.entry()
            },
            None => Layer::new(layer, self.active_processing_defaults()),
        };
        if let Some(name) = name {
            entry.name = crate::layers::normalize_layer_name(name)?;
        }
        next.add_layer(entry)?;
        self.commit_layers(next)?;
        Ok(layer)
    }

    /// Take a layer without objects off the list.
    pub fn remove_layer(&mut self, layer: u8) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        next.remove_layer(layer)?;
        self.commit_layers(next)
    }

    /// Move a layer to `position` (0 = first) in the cut list.
    pub fn move_layer(&mut self, layer: u8, position: usize) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        crate::layers::move_layer(&mut next, layer, position)?;
        self.commit_layers(next)
    }

    /// Choose the air assist of the images, which are on no layer.
    pub fn set_image_air(&mut self, air: crate::air::AirChoice) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.image_air = air.into();
        self.commit_layers(next)
    }

    /// Have the app order the work, or keep the present order by hand.
    pub fn set_run_order(&mut self, automatic: bool) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.set_run_order(automatic);
        self.commit_layers(next)
    }

    /// Keep the present order by hand, with inner cuts before outer ones.
    pub fn put_inner_cuts_first(&mut self) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        next.put_inner_cuts_first();
        self.commit_layers(next)
    }

    /// Move a line of the run order, 1 first; it is a person's from then on.
    pub fn move_run_order_line(
        &mut self,
        line: usize,
        to: usize,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        next.move_work_line(line, to)?;
        self.commit_layers(next)
    }

    /// Move an object to place `to`, 1 first, among those of a line of the run
    /// order. That line's objects keep a person's order from then on.
    pub fn move_run_order_object(
        &mut self,
        line: usize,
        object: u64,
        to: usize,
    ) -> Result<bool, CompositionError> {
        self.order_line_objects(line, |objects| {
            let from = (objects.iter().position(|id| *id == object))
                .ok_or("The object is not in this line: its layer and operation decide that")?;
            if !(1..=objects.len()).contains(&to) {
                return Err("The line has no such place");
            }
            let object = objects.remove(from);
            objects.insert(to - 1, object);
            Ok(())
        })
    }

    /// Leave the objects of a line to the planner, or keep their present order.
    pub fn set_line_order(
        &mut self,
        line: usize,
        automatic: bool,
    ) -> Result<bool, CompositionError> {
        if !automatic {
            return self.order_line_objects(line, |_| Ok(()));
        }
        self.composition_edit()?;
        let mut next = self.document().clone();
        let key = run_line(&next, line)?.key;
        if next.object_order(&key).is_none() {
            return Ok(false);
        }
        next.set_object_order(key, None);
        self.commit_layers(next)
    }

    fn order_line_objects(
        &mut self,
        line: usize,
        change: impl FnOnce(&mut Vec<u64>) -> Result<(), &'static str>,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        let mut next = self.document().clone();
        next.list_layers();
        let shown = run_line(&next, line)?;
        if !shown.orders_objects() {
            return Err(CompositionError::validation(
                "A print is one picture, so its objects have no order",
            ));
        }
        let mut objects = if shown.objects_by_hand {
            next.line_objects(&shown.key)
        } else {
            // What the job does now is the order to start from.
            let check = crate::job::check_run_order_line(&next, line).unwrap_or_default();
            if let Some(problem) = check.problem {
                return Err(CompositionError::validation(format!(
                    "The line can't be made yet, so its objects have no order: {problem}"
                )));
            }
            [check.objects, check.left_out].concat()
        };
        change(&mut objects).map_err(CompositionError::validation)?;
        next.set_object_order(shown.key, Some(objects));
        self.commit_layers(next)
    }

    /// Run another operation on a layer, after the ones it has.
    pub fn add_layer_operation(
        &mut self,
        layer: u8,
        operation: crate::material_context::VectorOperation,
    ) -> Result<bool, CompositionError> {
        self.edit_layer_operations(layer, |next| next.add_layer_operation(layer, operation))
    }

    /// Remove a layer's operation `number`, 1 first.
    pub fn remove_layer_operation(
        &mut self,
        layer: u8,
        number: usize,
    ) -> Result<bool, CompositionError> {
        self.edit_layer_operations(layer, |next| next.remove_layer_operation(layer, number))
    }

    /// Move a layer's operation `number` to place `to`, 1 first.
    pub fn move_layer_operation(
        &mut self,
        layer: u8,
        number: usize,
        to: usize,
    ) -> Result<bool, CompositionError> {
        self.edit_layer_operations(layer, |next| next.move_layer_operation(layer, number, to))
    }

    fn edit_layer_operations(
        &mut self,
        layer: u8,
        edit: impl FnOnce(&mut Document) -> Result<(), DocumentError>,
    ) -> Result<bool, CompositionError> {
        self.composition_edit()?;
        self.document().require_laser_layer(layer)?;
        let mut next = self.document().clone();
        next.list_layers();
        edit(&mut next)?;
        self.commit_layers(next)
    }

    pub(super) fn commit_layers(&mut self, next: Document) -> Result<bool, CompositionError> {
        if next == *self.document {
            return Ok(false);
        }
        self.commit_transformed_target(next).map_err(Into::into)
    }
}
