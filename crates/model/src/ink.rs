//! How the inkjet module prints a layer.
use crate::model::DocumentError;
use serde::{Deserialize, Serialize};

/// The settings of one print layer, with the limits of the machine's range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkSettings {
    /// How much ink a full tone takes, in steps of 10.
    #[schemars(range(min = 10, max = 100), extend("multipleOf" = 10))]
    pub intensity_percent: u8,
    /// How many times every line is printed over.
    #[schemars(range(min = 1, max = 10))]
    pub passes: u8,
}
impl Default for InkSettings {
    fn default() -> Self {
        Self {
            intensity_percent: 60,
            passes: 1,
        }
    }
}
impl InkSettings {
    pub fn validate(&self) -> Result<(), DocumentError> {
        if !(10..=100).contains(&self.intensity_percent)
            || !self.intensity_percent.is_multiple_of(10)
        {
            return Err("Print intensity must be 10 to 100 %, in steps of 10".into());
        }
        if !(1..=10).contains(&self.passes) {
            return Err("Print passes must be 1 to 10".into());
        }
        Ok(())
    }
}

/// A change of some of the settings.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct InkSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 10, max = 100), extend("multipleOf" = 10))]
    pub intensity_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 10))]
    pub passes: Option<u8>,
}
impl InkSettingsPatch {
    pub fn apply(&self, settings: InkSettings) -> Result<InkSettings, DocumentError> {
        let next = InkSettings {
            intensity_percent: self.intensity_percent.unwrap_or(settings.intensity_percent),
            passes: self.passes.unwrap_or(settings.passes),
        };
        next.validate()?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_stay_in_the_machines_range() {
        let check = |intensity_percent, passes| {
            InkSettings {
                intensity_percent,
                passes,
            }
            .validate()
            .is_ok()
        };
        assert!(InkSettings::default().validate().is_ok());
        assert!(check(10, 1) && check(100, 10));
        for (intensity, passes) in [(0, 1), (65, 1), (110, 1), (60, 0), (60, 11)] {
            assert!(!check(intensity, passes), "{intensity} {passes}");
        }
    }
}
