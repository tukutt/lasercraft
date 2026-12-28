//! The slowest speed the laser may run at. Nearly standing still at high power
//! can start a fire, so a slower speed is refused when it is entered and again
//! when a job is prepared. A project that already has one still opens as it is.
//! The blade and the pens have their own limits.
use crate::layer_operations::{operation_index, source_id};
use crate::material_context::{VectorAssignment, VectorOperation};
use crate::model::{Document, DocumentError, GroupMember, Shape};
use crate::output::OutputScope;

pub const MIN_LASER_SPEED_MM_S: f64 = 1.;

/// Refuse a speed entered for the laser.
pub fn check(speed_mm_s: f64) -> Result<(), DocumentError> {
    if speed_mm_s < MIN_LASER_SPEED_MM_S {
        return Err("The slowest laser speed is 1 mm/s".into());
    }
    Ok(())
}

fn refusal(operation: VectorOperation, place: &str) -> DocumentError {
    let operation = operation.label();
    format!("The {operation} speed of {place} is under 1 mm/s, the slowest allowed for the laser")
        .into()
}

/// The speed of each operation the settings hold, in use or not.
fn speeds(settings: &VectorAssignment) -> [(VectorOperation, f64); 3] {
    [
        VectorOperation::Score,
        VectorOperation::Fill,
        VectorOperation::Cut,
    ]
    .map(|operation| (operation, speed(settings, operation)))
}
fn speed(settings: &VectorAssignment, operation: VectorOperation) -> f64 {
    match operation {
        VectorOperation::Fill => settings.fill.settings.speed_mm_s,
        VectorOperation::Cut => settings.cut.settings.speed_mm_s,
        VectorOperation::Score | VectorOperation::Info => settings.score.settings.speed_mm_s,
    }
}

impl VectorAssignment {
    /// Refuse settings whose own operation is too slow.
    pub fn check_laser_speed(&self) -> Result<(), DocumentError> {
        check(speed(self, self.active_operation))
    }
}

impl Document {
    fn object_place(&self, id: u64) -> String {
        self.object_name(GroupMember::Shape { id })
            .map_or_else(|| format!("object #{id}"), str::to_owned)
    }
    /// Operation `index` (0 first) of a layer, as a refusal names it.
    fn operation_place(&self, layer: u8, index: usize) -> String {
        let title = self.layer_title(layer);
        match self.layer(layer) {
            Some(entry) if !entry.more.is_empty() => {
                format!("operation {} of {title}", index + 1)
            }
            _ => title,
        }
    }

    /// Where to correct the settings an object runs as operation `index`: its
    /// layer, or the object when they are its own.
    fn settings_place(&self, a: &VectorAssignment, index: usize) -> String {
        let shared = index > 0
            || a.follow_layer
                && (self.layer(a.layer)).is_none_or(|entry| entry.settings.same_settings(a));
        if shared {
            self.operation_place(a.layer, index)
        } else {
            self.object_place(source_id(a.shape_id))
        }
    }

    /// Refuse an edit from `before` that gives a layer or an object a speed
    /// under the limit. Slow speeds that were there already may stay, and new
    /// objects may bring theirs, as pasted and imported artwork does.
    pub fn check_entered_laser_speeds(&self, before: &Self) -> Result<(), DocumentError> {
        let of_layer = |layer: u8, operation: VectorOperation, value: f64| {
            before.layer(layer).is_some_and(|entry| {
                std::iter::once(&entry.settings)
                    .chain(entry.more.iter().map(|o| &o.settings))
                    .any(|settings| speed(settings, operation) == value)
            })
        };
        let slow = |settings: &VectorAssignment| {
            (speeds(settings).into_iter()).filter(|(_, value)| *value < MIN_LASER_SPEED_MM_S)
        };
        for entry in &self.layers {
            // A layer that just started takes its objects' settings.
            if before.layer(entry.layer).is_none() {
                continue;
            }
            let all =
                std::iter::once(&entry.settings).chain(entry.more.iter().map(|o| &o.settings));
            for (index, settings) in all.enumerate() {
                for (operation, value) in slow(settings) {
                    let had = of_layer(entry.layer, operation, value)
                        || before
                            .processing_settings
                            .iter()
                            .any(|a| a.layer == entry.layer && speed(a, operation) == value);
                    if !had {
                        return Err(refusal(
                            operation,
                            &self.operation_place(entry.layer, index),
                        ));
                    }
                }
            }
        }
        for a in &self.processing_settings {
            for (operation, value) in slow(a) {
                let Ok(old) = before.vector_assignment(a.shape_id) else {
                    break;
                };
                if speed(old, operation) != value && !of_layer(a.layer, operation, value) {
                    return Err(refusal(operation, &self.settings_place(a, 0)));
                }
            }
        }
        for shape in &self.shapes {
            let Shape::Bitmap { id, engrave, .. } = shape else {
                continue;
            };
            if engrave.speed_mm_s >= MIN_LASER_SPEED_MM_S {
                continue;
            }
            let old = before.shapes.iter().find(|old| old.id() == *id);
            if matches!(old, Some(Shape::Bitmap { engrave: old, .. }) if old.speed_mm_s != engrave.speed_mm_s)
            {
                return Err(refusal(VectorOperation::Fill, &self.object_place(*id)));
            }
        }
        Ok(())
    }

    /// Refuse a job with a speed under the limit. `expanded` is what the job
    /// runs, from [`Document::for_output`]; `self` names the layer or object.
    pub fn check_job_laser_speeds(&self, expanded: &Self) -> Result<(), DocumentError> {
        if !self.tool.is_laser() {
            return Ok(());
        }
        let settings: std::collections::HashMap<u64, &VectorAssignment> =
            (expanded.processing_settings.iter())
                .map(|a| (a.shape_id, a))
                .collect();
        for shape in expanded.output_shapes(OutputScope::PRIMARY) {
            let id = source_id(shape.id());
            if let Shape::Bitmap { engrave, .. } = shape {
                if engrave.speed_mm_s < MIN_LASER_SPEED_MM_S {
                    return Err(refusal(VectorOperation::Fill, &self.object_place(id)));
                }
                continue;
            }
            let Some(a) = settings.get(&shape.id()) else {
                continue;
            };
            let operation = a.active_operation;
            if speed(a, operation) >= MIN_LASER_SPEED_MM_S {
                continue;
            }
            let index = operation_index(shape.id());
            return Err(refusal(operation, &self.settings_place(a, index)));
        }
        Ok(())
    }
}
