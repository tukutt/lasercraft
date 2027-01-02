//! The air assist of each laser operation. The two models of the pump count
//! in units of their own, which are never converted into each other: the first
//! has levels from 0 to 4, the second a flow in percent, known for cuts only.
//! Without a choice an operation has the air of the job.
use crate::layer_operations::operation_index;
use crate::material_context::VectorOperation;
use crate::model::{Document, DocumentError};
use crate::run_order::WorkKey;
use serde::{Deserialize, Serialize};

pub const MAX_LEVEL: u8 = 4;

/// Air chosen for one operation, in the unit of one pump.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AirAssist {
    /// First pump model: 0 (off) to 4.
    Level(#[schemars(range(max = 4))] u8),
    /// Second pump model, cuts only: 1 to 100 percent.
    FlowPercent(#[schemars(range(min = 1, max = 100))] u8),
}

/// A change of the air: a value, or back to the job's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AirChoice {
    /// What the machine is set to when the job is sent.
    AsInJob,
    /// First pump model: 0 (off) to 4.
    Level(#[schemars(range(max = 4))] u8),
    /// Second pump model, cuts only: 1 to 100 percent.
    FlowPercent(#[schemars(range(min = 1, max = 100))] u8),
}
impl From<AirChoice> for Option<AirAssist> {
    fn from(choice: AirChoice) -> Self {
        match choice {
            AirChoice::AsInJob => None,
            AirChoice::Level(level) => Some(AirAssist::Level(level)),
            AirChoice::FlowPercent(percent) => Some(AirAssist::FlowPercent(percent)),
        }
    }
}

impl AirAssist {
    pub fn validate(self, cut: bool) -> Result<(), DocumentError> {
        match self {
            Self::Level(0..=MAX_LEVEL) => Ok(()),
            Self::Level(_) => Err("The air assist level goes from 0 to 4".into()),
            Self::FlowPercent(1..=100) if cut => Ok(()),
            Self::FlowPercent(1..=100) => {
                Err("The air flow in percent is for cuts only; the second pump has a fixed flow for other work".into())
            }
            Self::FlowPercent(_) => Err("The air flow goes from 1 to 100 %".into()),
        }
    }
}

/// The choices of one place in a layer's list, one for each operation it can
/// hold, so that turning a cut into a score does not take the cut's air along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationAir {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<AirAssist>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<AirAssist>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<AirAssist>,
}
impl OperationAir {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn of(&self, operation: VectorOperation) -> Option<AirAssist> {
        match operation {
            VectorOperation::Score => self.score,
            VectorOperation::Fill => self.fill,
            VectorOperation::Cut => self.cut,
            VectorOperation::Info => None,
        }
    }
    pub fn set(
        &mut self,
        operation: VectorOperation,
        air: Option<AirAssist>,
    ) -> Result<(), DocumentError> {
        if let Some(air) = air {
            air.validate(operation == VectorOperation::Cut)?;
        }
        *match operation {
            VectorOperation::Score => &mut self.score,
            VectorOperation::Fill => &mut self.fill,
            VectorOperation::Cut => &mut self.cut,
            VectorOperation::Info => return Err("Info objects are notes and have no air".into()),
        } = air;
        Ok(())
    }
    pub fn validate(&self) -> Result<(), DocumentError> {
        for (air, cut) in [(self.score, false), (self.fill, false), (self.cut, true)] {
            if let Some(air) = air {
                air.validate(cut)?;
            }
        }
        Ok(())
    }
}

impl Document {
    /// The air chosen for a line of the run order. Objects with their own
    /// settings have their layer's air for what they do.
    pub fn line_air(&self, key: &WorkKey) -> Option<AirAssist> {
        if key.is_images() {
            return self.image_air;
        }
        let entry = self.layer(key.layer)?;
        if !self.layer_tool(key.layer).is_laser() {
            return None;
        }
        match usize::from(key.number).checked_sub(2) {
            None => entry.air.of(key.operation),
            Some(later) => entry.more.get(later)?.air.of(key.operation),
        }
    }

    /// The air chosen for an object as `prepared`, this project made ready for
    /// a job, does it.
    pub fn prepared_air(&self, prepared: &Self, id: u64) -> Option<AirAssist> {
        let Ok(binding) = prepared.vector_assignment(id) else {
            return self.image_air;
        };
        self.line_air(&WorkKey {
            layer: binding.layer,
            number: operation_index(id) as u8 + 1,
            operation: binding.active_operation,
        })
    }

    /// Refuse a job whose cuts have their air in the unit of the other pump.
    pub fn check_air_for_pump(&self, second_model: bool) -> Result<(), DocumentError> {
        for line in self.work_plan().lines {
            if !line.cuts() || !line.tool.is_laser() {
                continue;
            }
            let title = self.layer_title(line.key.layer);
            match line.air {
                Some(AirAssist::Level(_)) if second_model => {
                    return Err(format!("The air assist of the cut of {title} is a level from 0 to 4, for the first pump model, and this machine has the second. Choose a flow in percent, or As in the job, in the Layer tab.").into());
                }
                Some(AirAssist::FlowPercent(_)) if !second_model => {
                    return Err(format!("The air assist of the cut of {title} is a flow in percent, for the second pump model, and this machine has the first. Choose a level from 0 to 4, or As in the job, in the Layer tab.").into());
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(crate) fn validate_air(&self) -> Result<(), DocumentError> {
        if let Some(air) = self.image_air {
            air.validate(false)?;
        }
        for entry in &self.layers {
            entry.air.validate()?;
            for operation in &entry.more {
                operation.air.validate()?;
            }
        }
        Ok(())
    }
}
