//! The panel registry: every panel the editor can show, with its title,
//! icon, the docks it may sit in, its sizes and whether it opens by default.
//! The activity bar, the View menu, the layout presets and the CLI all read
//! this table, so a new panel is one row here plus its render function.
use serde::{Deserialize, Serialize};

/// A dockable panel. The serialized name is stable: saved layouts and the
/// CLI use it.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    /// Layers, the cut list and the object tree.
    Objects,
    /// Undo history: the named steps, newest first.
    History,
    /// The selected objects: their place, size and own options.
    Object,
    /// The selected layer: its tool, action and settings.
    Layer,
    /// The device, its tool, the material and the distance.
    Machine,
    /// Every line of the work in the order the job does it, with the stops.
    RunOrder,
    /// Running a job: the machine, distance, framing, preview and progress.
    Run,
}

/// A region a panel can be docked in. The canvas always keeps the centre.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Left,
    Right,
    Bottom,
}

impl Dock {
    pub const ALL: [Dock; 3] = [Dock::Left, Dock::Right, Dock::Bottom];
    /// Side docks stack their groups top to bottom; the bottom dock lays
    /// them out left to right.
    pub fn is_side(self) -> bool {
        !matches!(self, Dock::Bottom)
    }
    pub fn title(self) -> &'static str {
        match self {
            Dock::Left => "Left",
            Dock::Right => "Right",
            Dock::Bottom => "Bottom",
        }
    }
}

/// The picture on a panel's activity bar button. The GUI maps each to one of
/// its own icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelIcon {
    Layers,
    History,
    Object,
    Settings,
    Machine,
    Order,
    Run,
}

/// One row of the registry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelSpec {
    pub panel: Panel,
    pub title: &'static str,
    /// Its name on a tab, short enough for four of them in a narrow dock.
    pub tab: &'static str,
    pub icon: PanelIcon,
    /// Docks the panel may sit in. Every panel may also float.
    pub docks: &'static [Dock],
    /// Where the default layout puts it.
    pub default_dock: Dock,
    /// Smallest width (side docks) or height (bottom dock) it stays usable at.
    pub min_size: f32,
    /// Width (side docks) or height (bottom dock) of a fresh dock holding it.
    pub default_size: f32,
    /// Shown in a fresh layout.
    pub open_by_default: bool,
}

/// The panels that share one row of tabs on the right, in order.
pub const RIGHT_ROW: [Panel; 4] = [Panel::Object, Panel::Layer, Panel::Machine, Panel::RunOrder];

const ANY_DOCK: &[Dock] = &[Dock::Left, Dock::Right, Dock::Bottom];
const SIDE_DOCKS: &[Dock] = &[Dock::Left, Dock::Right];

/// Every panel, in activity bar order.
pub const REGISTRY: &[PanelSpec] = &[
    PanelSpec {
        panel: Panel::Objects,
        title: "Objects",
        tab: "Objects",
        icon: PanelIcon::Layers,
        docks: ANY_DOCK,
        default_dock: Dock::Left,
        min_size: 180.,
        default_size: 220.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::History,
        title: "History",
        tab: "History",
        icon: PanelIcon::History,
        docks: ANY_DOCK,
        default_dock: Dock::Left,
        min_size: 120.,
        default_size: 220.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::Object,
        title: "Object",
        tab: "Object",
        icon: PanelIcon::Object,
        // Its rows are laid out for a tall, narrow column, as are those of
        // the panels below.
        docks: SIDE_DOCKS,
        default_dock: Dock::Right,
        min_size: 260.,
        default_size: 283.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::Layer,
        title: "Layer",
        tab: "Layer",
        icon: PanelIcon::Settings,
        docks: SIDE_DOCKS,
        default_dock: Dock::Right,
        min_size: 260.,
        default_size: 283.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::Machine,
        title: "Machine",
        tab: "Machine",
        icon: PanelIcon::Machine,
        docks: SIDE_DOCKS,
        default_dock: Dock::Right,
        min_size: 260.,
        default_size: 283.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::RunOrder,
        title: "Run order",
        tab: "Order",
        icon: PanelIcon::Order,
        docks: SIDE_DOCKS,
        default_dock: Dock::Right,
        min_size: 260.,
        default_size: 283.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::Run,
        title: "Run",
        tab: "Run",
        icon: PanelIcon::Run,
        docks: SIDE_DOCKS,
        default_dock: Dock::Right,
        min_size: 260.,
        default_size: 300.,
        open_by_default: false,
    },
];

impl Panel {
    /// Every panel, in activity bar order.
    pub fn all() -> impl Iterator<Item = Panel> {
        REGISTRY.iter().map(|spec| spec.panel)
    }
    pub fn spec(self) -> &'static PanelSpec {
        REGISTRY
            .iter()
            .find(|spec| spec.panel == self)
            .expect("every panel has a registry row")
    }
    pub fn title(self) -> &'static str {
        self.spec().title
    }
    pub fn allows(self, dock: Dock) -> bool {
        self.spec().docks.contains(&dock)
    }
    /// The name saved layouts and the CLI use.
    pub fn id(self) -> &'static str {
        match self {
            Panel::Objects => "objects",
            Panel::History => "history",
            Panel::Object => "object",
            Panel::Layer => "layer",
            Panel::Machine => "machine",
            Panel::RunOrder => "run_order",
            Panel::Run => "run",
        }
    }
    pub fn from_id(id: &str) -> Option<Panel> {
        Panel::all().find(|panel| panel.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_panel_has_one_registry_row_that_allows_its_default_dock() {
        for spec in REGISTRY {
            assert_eq!(REGISTRY.iter().filter(|s| s.panel == spec.panel).count(), 1);
            assert!(spec.panel.allows(spec.default_dock), "{:?}", spec.panel);
            assert!(spec.min_size <= spec.default_size);
            assert_eq!(Panel::from_id(spec.panel.id()), Some(spec.panel));
            assert_eq!(
                serde_json::to_value(spec.panel).unwrap(),
                serde_json::json!(spec.panel.id())
            );
        }
    }
}
