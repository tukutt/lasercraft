//! Power scale: a percentage on one object that raises or lowers every laser
//! power its settings give, without a layer or a copy of the settings. It
//! belongs to the object, so layers, materials and pasted settings leave it
//! alone, and it is applied once, where a design is prepared for output.
use crate::model::{Document, DocumentError, ProcessSettings, Shape};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashSet;

/// The scale that changes nothing; it is never stored.
pub const FULL_PERCENT: f64 = 100.;
pub const MIN_PERCENT: f64 = 1.;
pub const MAX_PERCENT: f64 = 200.;

/// The scale of one object, when it is not 100%.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerScale {
    pub shape_id: u64,
    pub percent: f64,
}

pub fn valid(percent: f64) -> bool {
    (MIN_PERCENT..=MAX_PERCENT).contains(&percent)
}

/// `power` at `percent`, to the 0.1% the machine takes and within 1 to 100%.
/// Off stays off, and a power set below 1% is never raised by a lower scale.
pub fn scaled(power: f64, percent: f64) -> f64 {
    if power == 0. {
        return 0.;
    }
    ((power * percent / 10.).round() / 10.).clamp(power.min(1.), 100.)
}

impl Document {
    /// The power scale of shape `id` in percent; 100 unless it was changed.
    pub fn power_scale(&self, id: u64) -> f64 {
        self.power_scales
            .binary_search_by_key(&id, |entry| entry.shape_id)
            .map_or(FULL_PERCENT, |at| self.power_scales[at].percent)
    }

    /// Scale the laser power of `ids`; 100 goes back to the settings' own.
    pub fn set_power_scale(&mut self, ids: &[u64], percent: f64) {
        self.power_scales
            .retain(|entry| !ids.contains(&entry.shape_id));
        if percent != FULL_PERCENT {
            self.power_scales
                .extend(ids.iter().map(|&shape_id| PowerScale { shape_id, percent }));
            self.power_scales.sort_by_key(|entry| entry.shape_id);
        }
    }

    /// The document with every scale worked into the settings it changes, as
    /// it is output. Borrowed when no object is scaled.
    pub fn with_scaled_power(&self) -> Cow<'_, Self> {
        if self.power_scales.is_empty() {
            return Cow::Borrowed(self);
        }
        let mut next = self.clone();
        next.apply_power_scales();
        Cow::Owned(next)
    }

    pub(crate) fn apply_power_scales(&mut self) {
        let scales = std::mem::take(&mut self.power_scales);
        let scale = |id: u64| {
            let at = scales.binary_search_by_key(&id, |entry| entry.shape_id);
            at.ok().map(|at| scales[at].percent)
        };
        for binding in &mut self.processing_settings {
            let Some(percent) = scale(binding.shape_id) else {
                continue;
            };
            let line = |settings: &mut ProcessSettings| {
                settings.power_percent = scaled(settings.power_percent, percent);
                let tab = &mut settings.cut_options.tab_power_percent;
                *tab = scaled(*tab, percent);
            };
            line(&mut binding.score.settings);
            line(&mut binding.cut.settings);
            let fill = &mut binding.fill.settings;
            fill.power_percent = scaled(fill.power_percent, percent);
            // A ramp still starts below the power it climbs to.
            fill.ramp_min_power_percent = scaled(fill.ramp_min_power_percent, percent)
                .min(fill.power_percent - 1.)
                .max(1.);
        }
        for shape in &mut self.shapes {
            if let Shape::Bitmap { id, engrave, .. } = shape
                && let Some(percent) = scale(*id)
            {
                engrave.power_percent = scaled(engrave.power_percent, percent);
            }
        }
    }

    pub(crate) fn validate_power_scales(&self) -> Result<(), DocumentError> {
        if self.power_scales.is_empty() {
            return Ok(());
        }
        let ids: HashSet<_> = self.shapes.iter().map(Shape::id).collect();
        if !self
            .power_scales
            .is_sorted_by(|a, b| a.shape_id < b.shape_id)
            || self
                .power_scales
                .iter()
                .any(|entry| !ids.contains(&entry.shape_id))
        {
            return Err("Power scale references a missing or duplicate shape".into());
        }
        if self
            .power_scales
            .iter()
            .any(|entry| !valid(entry.percent) || entry.percent == FULL_PERCENT)
        {
            return Err("Power scale must be 1 to 200%, and is left out at 100%".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material_context::VectorAssignment;

    fn document() -> Document {
        let rectangle = |id: u64| Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: Default::default(),
            x: 10. * id as f64,
            y: 10.,
            width: 5.,
            height: 5.,
            transform: Default::default(),
        };
        Document {
            shapes: (1..=3).map(rectangle).collect(),
            processing_settings: (1..=3).map(VectorAssignment::defaults).collect(),
            ..Document::default()
        }
    }

    #[test]
    fn a_scaled_power_stays_within_the_allowed_range() {
        assert_eq!(scaled(40., 50.), 20.);
        assert_eq!(scaled(33., 50.), 16.5);
        assert_eq!(scaled(12.3, 45.), 5.5);
        assert_eq!(scaled(80., 150.), 100.);
        assert_eq!(scaled(10., 1.), 1.);
        assert_eq!(scaled(0., 150.), 0.);
        assert_eq!(scaled(0.5, 50.), 0.5);
    }

    #[test]
    fn scales_are_sorted_dropped_at_100_and_checked() {
        let mut document = document();
        document.set_power_scale(&[3, 1], 80.);
        document.validate_power_scales().unwrap();
        assert_eq!(
            [1, 2, 3].map(|id| document.power_scale(id)),
            [80., 100., 80.]
        );
        document.set_power_scale(&[3], 100.);
        assert_eq!(document.power_scales.len(), 1);
        for (shape_id, percent) in [(9, 80.), (1, 0.), (1, 201.), (1, 100.), (1, f64::NAN)] {
            document.power_scales = vec![PowerScale { shape_id, percent }];
            assert!(document.validate_power_scales().is_err());
        }
    }

    #[test]
    fn every_laser_power_of_the_object_is_scaled_once() {
        let mut document = document();
        for binding in &mut document.processing_settings {
            binding.score.settings.power_percent = 10.;
            binding.cut.settings.power_percent = 60.;
            binding.cut.settings.cut_options.tab_power_percent = 20.;
            binding.fill.settings.power_percent = 30.;
            binding.fill.settings.ramp_min_power_percent = 8.;
        }
        assert!(matches!(document.with_scaled_power(), Cow::Borrowed(_)));
        document.set_power_scale(&[2], 50.);
        let output = document.masked().unwrap().into_owned();
        let powers = |at: usize| {
            let binding = &output.processing_settings[at];
            [
                binding.score.settings.power_percent,
                binding.cut.settings.power_percent,
                binding.cut.settings.cut_options.tab_power_percent,
                binding.fill.settings.power_percent,
                binding.fill.settings.ramp_min_power_percent,
            ]
        };
        assert_eq!(powers(0), [10., 60., 20., 30., 8.]);
        assert_eq!(powers(1), [5., 30., 10., 15., 4.]);
        assert_eq!(output.masked().unwrap().as_ref(), &output, "scaled once");
        output.validate().unwrap();
        // A ramp that would start at or above the scaled power still climbs.
        document.set_power_scale(&[2], 1.);
        document.with_scaled_power().validate().unwrap();
    }
}
