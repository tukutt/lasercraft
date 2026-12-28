//! The tool a sheet is made with. One sheet uses one tool: changing it needs
//! hands on the machine. Objects keep their laser operation and every tool's
//! settings, so choosing another tool loses nothing.
use crate::material_context::VectorOperation;
use crate::model::{Document, DocumentError};
use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    #[default]
    Laser,
    /// On the accessory side, like every tool below; no laser output.
    HotFoilPen,
    /// The fine-point drag blade.
    FineBlade,
    /// The drawing pen; its colour is whichever pen is fitted.
    Pen,
}

impl Tool {
    pub const ALL: [Self; 4] = [Self::Laser, Self::Pen, Self::HotFoilPen, Self::FineBlade];

    pub fn label(self) -> &'static str {
        match self {
            Self::Laser => "Laser",
            Self::HotFoilPen => "Hot foil pen",
            Self::FineBlade => "Fine-point blade",
            Self::Pen => "Drawing pen",
        }
    }
    /// For the Tool row, where all of them share one line.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Laser => "Laser",
            Self::Pen => "Pen",
            Self::HotFoilPen => "Foil pen",
            Self::FineBlade => "Blade",
        }
    }
    pub fn is_laser(&self) -> bool {
        *self == Self::Laser
    }
    /// What the tool does to an object with this operation. Score, Engrave and
    /// Cut are the laser's; another tool does one thing to every output object.
    pub fn operation_label(self, operation: VectorOperation) -> &'static str {
        match self {
            Self::HotFoilPen if operation.is_output() => "Foil",
            Self::FineBlade if operation.is_output() => "Cut",
            Self::Pen if operation.is_output() => "Draw",
            _ => operation.label(),
        }
    }
}

impl Document {
    /// The operation as this sheet's tool sees it: the laser's own, or one for
    /// every output object (Score stands for it).
    pub fn tool_operation(&self, operation: VectorOperation) -> VectorOperation {
        if self.tool.is_laser() || !operation.is_output() {
            operation
        } else {
            VectorOperation::Score
        }
    }
    /// Refuse laser work on a sheet made with another tool. Its objects still
    /// have laser settings, so every laser compiler asks this first.
    pub fn require_laser(&self) -> Result<(), DocumentError> {
        if self.tool.is_laser() {
            Ok(())
        } else {
            Err(format!(
                "This sheet uses the {}. Choose the Laser tool first.",
                self.tool.label().to_lowercase()
            )
            .into())
        }
    }
}
