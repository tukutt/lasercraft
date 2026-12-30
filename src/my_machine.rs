//! What the owner has, ticked by hand in My machine. The list never changes by
//! itself and admits nothing: the machine is read before every job.
use crate::{identity::HeadModule, material_context::LaserModule, tool::Tool};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OwnedItem {
    #[serde(rename = "laser_10w")]
    Laser10W,
    #[serde(rename = "laser_20w")]
    Laser20W,
    InkjetModule,
    MultiFunctionModule,
    FineBlade,
    CuttingBlade,
    RotaryBlade,
    Pen,
    HotFoilPen,
    ElectrostaticMat,
    AirPump,
    RiserBase,
    Honeycomb,
    /// The RA2 for round objects; no job uses it yet.
    RotaryAttachment,
    AirPurifier,
    ExhaustFan,
    DuctFan,
    FireExtinguisherBox,
}

impl OwnedItem {
    pub const LASERS: &[Self] = &[Self::Laser10W, Self::Laser20W];
    pub const MODULES: &[Self] = &[Self::InkjetModule, Self::MultiFunctionModule];
    pub const TOOLS: &[Self] = &[
        Self::FineBlade,
        Self::CuttingBlade,
        Self::RotaryBlade,
        Self::Pen,
        Self::HotFoilPen,
    ];
    pub const ACCESSORIES: &[Self] = &[
        Self::ElectrostaticMat,
        Self::AirPump,
        Self::RiserBase,
        Self::Honeycomb,
        Self::RotaryAttachment,
        Self::AirPurifier,
        Self::ExhaustFan,
        Self::DuctFan,
        Self::FireExtinguisherBox,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Laser10W => "10 W laser",
            Self::Laser20W => "20 W laser",
            Self::InkjetModule => "Inkjet module",
            Self::MultiFunctionModule => "Multi-function module",
            Self::FineBlade => "Fine-point blade",
            Self::CuttingBlade => "Cutting blade",
            Self::RotaryBlade => "Rotary blade",
            Self::Pen => "Drawing pen",
            Self::HotFoilPen => "Hot foil pen",
            Self::ElectrostaticMat => "Electrostatic mat",
            Self::AirPump => "Air assist pump",
            Self::RiserBase => "Riser base",
            Self::Honeycomb => "Honeycomb panel",
            Self::RotaryAttachment => "RA2 rotary (not usable yet)",
            Self::AirPurifier => "Air purifier",
            Self::ExhaustFan => "Exhaust fan",
            Self::DuctFan => "Duct fan",
            Self::FireExtinguisherBox => "Fire extinguisher box",
        }
    }
    /// What to own to use `tool`; the laser is always offered.
    pub fn for_tool(tool: Tool) -> Option<Self> {
        Some(match tool {
            Tool::Laser => return None,
            Tool::HotFoilPen => Self::HotFoilPen,
            Tool::FineBlade => Self::FineBlade,
            Tool::Pen => Self::Pen,
            Tool::CuttingBlade => Self::CuttingBlade,
            Tool::RotaryBlade => Self::RotaryBlade,
            Tool::Inkjet => Self::InkjetModule,
        })
    }
    /// The item a module on the head stands for.
    pub fn for_module(module: HeadModule) -> Option<Self> {
        Some(match module {
            HeadModule::Laser10W => Self::Laser10W,
            HeadModule::Laser20W => Self::Laser20W,
            HeadModule::Inkjet => Self::InkjetModule,
            HeadModule::Carriage
            | HeadModule::CuttingBlade
            | HeadModule::RotaryBlade
            | HeadModule::FoilTransferTip => Self::MultiFunctionModule,
            HeadModule::NoModule | HeadModule::Unknown(_) => return None,
        })
    }
}

/// The laser a list decides for: the only one ticked.
pub fn ticked_laser(items: &BTreeSet<OwnedItem>) -> Option<LaserModule> {
    match (
        items.contains(&OwnedItem::Laser10W),
        items.contains(&OwnedItem::Laser20W),
    ) {
        (true, false) => Some(LaserModule::W10),
        (false, true) => Some(LaserModule::W20),
        _ => None,
    }
}
