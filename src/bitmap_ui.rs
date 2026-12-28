//! A local edit buffer only; shared raster controllers own committed settings.
use crate::{manual_setup_ui::accept_native_draft, selection_ui::Observed};
use lasercraft::app_preferences::decimal;
use lasercraft::laser_speed::MIN_LASER_SPEED_MM_S;
use lasercraft::raster::{BitmapMode, EngraveSettings, Halftone, ImageAdjustments};
#[derive(Clone, Debug, PartialEq)]
pub struct BitmapDraft {
    pub origin: Observed,
    pub generation: u64,
    pub shape_id: u64,
    pub values: [String; 4],
    pub mode: BitmapMode,
    pub adjust: ImageAdjustments,
    pub threshold: f64,
    pub halftone: Halftone,
    initial: EngraveSettings,
}
/// One stepper of the image settings: label, increment and range.
pub struct ImageControl {
    pub label: &'static str,
    pub step: f64,
    pub min: f64,
    pub max: f64,
}
/// Adjust image, then the options of single modes.
pub const IMAGE_CONTROLS: [ImageControl; 7] = [
    ImageControl {
        label: "Brightness",
        step: 10.0,
        min: -100.0,
        max: 100.0,
    },
    ImageControl {
        label: "Contrast",
        step: 10.0,
        min: -100.0,
        max: 100.0,
    },
    ImageControl {
        label: "Gamma",
        step: 0.1,
        min: 0.1,
        max: 10.0,
    },
    ImageControl {
        label: "Sharpen",
        step: 10.0,
        min: 0.0,
        max: 100.0,
    },
    ImageControl {
        label: "Burn darker than (1–255)",
        step: 5.0,
        min: 1.0,
        max: 255.0,
    },
    ImageControl {
        label: "Dot spacing",
        step: 0.1,
        min: 0.1,
        max: 10.0,
    },
    ImageControl {
        label: "Dot angle (°)",
        step: 5.0,
        min: 0.0,
        max: 90.0,
    },
];
pub const ADJUST_CONTROLS: std::ops::Range<usize> = 0..4;
pub const DOT_SPACING: usize = 5;
/// The steppers of `mode`'s own options.
pub fn mode_controls(mode: BitmapMode) -> std::ops::Range<usize> {
    match mode {
        BitmapMode::Threshold => 4..5,
        BitmapMode::Halftone => DOT_SPACING..7,
        _ => 0..0,
    }
}
impl BitmapDraft {
    pub fn new(
        origin: Observed,
        generation: u64,
        shape_id: u64,
        settings: EngraveSettings,
    ) -> Self {
        let values = [
            settings.power_percent.to_string(),
            settings.speed_mm_s.to_string(),
            settings.passes.to_string(),
            settings.density_lines_cm.to_string(),
        ];
        Self {
            origin,
            generation,
            shape_id,
            values,
            mode: settings.mode,
            adjust: settings.adjust,
            threshold: settings.threshold,
            halftone: settings.halftone,
            initial: settings,
        }
    }
    fn image_value(&mut self, control: usize) -> &mut f64 {
        match control {
            0 => &mut self.adjust.brightness,
            1 => &mut self.adjust.contrast,
            2 => &mut self.adjust.gamma,
            3 => &mut self.adjust.sharpen,
            4 => &mut self.threshold,
            DOT_SPACING => &mut self.halftone.spacing_mm,
            _ => &mut self.halftone.angle_degrees,
        }
    }
    /// Current value of an image control.
    pub fn image_setting(&self, control: usize) -> f64 {
        *self.clone().image_value(control)
    }
    /// Step an image control by `steps` increments, within its range.
    pub fn step_image_setting(&mut self, control: usize, steps: f64) {
        let c = &IMAGE_CONTROLS[control];
        let value = self.image_value(control);
        // Every step is a whole number of tenths; rounding keeps 0.1 + 0.2 exact.
        *value = (((*value + steps * c.step) * 10.0).round() / 10.0).clamp(c.min, c.max);
    }
    pub fn matches(&self, origin: &Observed, generation: u64, id: u64) -> bool {
        self.origin == *origin && self.generation == generation && self.shape_id == id
    }
    pub fn pending(&self) -> bool {
        !self.settings().is_ok_and(|s| s == self.initial)
    }
    pub fn replace(&mut self, field: usize, value: &str) {
        if field < 4 && accept_native_draft(value) {
            self.values[field] = value.into();
        }
    }
    fn value(&self, field: usize) -> Result<f64, String> {
        let raw = self.values[field].trim();
        let parsed = if field < 2 {
            decimal(raw).parse::<f64>().ok()
        } else {
            raw.parse::<u16>().ok().map(f64::from)
        };
        let (valid, message) = match (field, parsed) {
            (0, Some(v)) => (
                v.is_finite() && (0. ..=100.).contains(&v),
                "Power must be 0–100%.",
            ),
            (1, Some(v)) => (
                v >= MIN_LASER_SPEED_MM_S && (v * 60.).is_finite(),
                "Speed must be at least 1 mm/s.",
            ),
            (2, Some(v)) => (
                (1. ..=10.).contains(&v),
                "Pass must be a whole number, 1–10.",
            ),
            (3, Some(v)) => (
                (1. ..=300.).contains(&v),
                "Lines per cm must be a whole number, 1–300.",
            ),
            (0, _) => (false, "Power must be 0–100%."),
            (1, _) => (false, "Speed must be at least 1 mm/s."),
            (2, _) => (false, "Pass must be a whole number, 1–10."),
            _ => (false, "Lines per cm must be a whole number, 1–300."),
        };
        if valid {
            Ok(parsed.unwrap())
        } else {
            Err(message.into())
        }
    }
    pub fn field_error(&self, field: usize) -> Option<String> {
        self.value(field).err()
    }
    pub fn settings(&self) -> Result<EngraveSettings, String> {
        let settings = EngraveSettings {
            power_percent: self.value(0)?,
            speed_mm_s: self.value(1)?,
            passes: self.value(2)? as u8,
            density_lines_cm: self.value(3)? as u16,
            mode: self.mode,
            adjust: self.adjust,
            threshold: self.threshold,
            halftone: self.halftone,
        };
        settings.validate().map_err(|e| e.to_string())?;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bitmap_ranges_preserve_shared_contract_and_bad_fields() {
        let mut draft = BitmapDraft::new(Observed::default(), 3, 7, EngraveSettings::default());
        assert!(!draft.pending());
        for (field, value) in [(0, "40"), (1, "200"), (2, "2")] {
            draft.replace(field, value);
        }
        assert_eq!(
            draft.settings().unwrap(),
            EngraveSettings {
                power_percent: 40.,
                speed_mm_s: 200.,
                passes: 2,
                ..Default::default()
            }
        );
        draft.replace(3, "20");
        draft.mode = BitmapMode::Floyd;
        draft.step_image_setting(2, 3.0);
        draft.step_image_setting(0, -20.0);
        let settings = draft.settings().unwrap();
        assert_eq!(
            (settings.density_lines_cm, settings.mode),
            (20, BitmapMode::Floyd)
        );
        assert_eq!(settings.adjust.gamma, 1.3);
        assert_eq!(settings.adjust.brightness, -100.0);
        let mut options = draft.clone();
        options.step_image_setting(4, -2.0);
        options.step_image_setting(DOT_SPACING, 2.0);
        options.step_image_setting(6, 20.0);
        let settings = options.settings().unwrap();
        assert_eq!(settings.threshold, 118.0);
        assert_eq!(
            settings.halftone,
            Halftone {
                spacing_mm: 1.2,
                angle_degrees: 90.0
            }
        );
        // Dots closer than two of the 0.5 mm scan lines can't be drawn.
        options.mode = BitmapMode::Halftone;
        options.step_image_setting(DOT_SPACING, -4.0);
        assert!(options.settings().unwrap_err().contains("two scan lines"));
        assert!(draft.pending());
        for (field, value) in [(0, "101"), (1, "0"), (2, "1.5"), (3, "301"), (3, "0")] {
            let mut invalid = draft.clone();
            invalid.replace(field, value);
            assert!(invalid.settings().is_err());
            assert!(invalid.field_error(field).is_some());
            assert_eq!(invalid.values[field], value);
        }
        assert!(draft.matches(&Observed::default(), 3, 7));
        assert!(!draft.matches(&Observed::default(), 4, 7));
    }
}
