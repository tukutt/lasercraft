//! What a person needs to know about a project saved for another
//! machine: which one, what happened to artwork over the edge of this bed,
//! the settings left behind, and the powers and speeds to test again.
use crate::{
    material_context::{VectorAssignment, VectorOperation},
    model::{Document, Shape},
    raster::EngraveSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The code and name of the M1 Ultra in a project's device record.
const M1_ULTRA: (&str, &str) = ("ZH009", "M1 Ultra");

/// Codes known to be other machines. A code that is not here may be a new
/// name of this one, so it is only reported as unknown.
const OTHERS: [(&str, &str); 17] = [
    ("JS001", "X1"),
    ("JS002", "M2"),
    ("MD2", "S1"),
    ("MF1", "F1"),
    ("GS002", "F1 Ultra"),
    ("GS004-CLASS-4", "F2 Ultra"),
    ("GS006", "F2"),
    ("GS007-CLASS-4", "F2 Ultra (Single)"),
    ("GS009-CLASS-1", "F2 Ultra UV"),
    ("GS009-CLASS-4", "F2 Ultra UV"),
    ("ZY013", "P2S"),
    ("ZY015", "P3"),
    ("DQ003", "C1"),
    ("DT001", "Apparel Printer"),
    ("DT002", "O1 omni printer"),
    ("DT003", "Apparel Printer Plus"),
    ("HJ003", "MetalFab CNC Cutter"),
];

/// Settings that M1 Ultra projects and jobs do not have: the air follows the
/// accessories fitted when a job is prepared, and power has no lower limit.
const UNUSED: [&str; 5] = [
    "airPump",
    "air_assistant",
    "powerCutoff",
    "powerCutoffType",
    "powerCutoffValue",
];

/// Keys that describe the entry or repeat an imported setting.
const NOT_SETTINGS: [&str; 11] = [
    "id",
    "name",
    "isCreator",
    "isDefault",
    "channel",
    "planType",
    "notResize",
    "needGapNumDensity",
    "dpiX",
    "dpiY",
    "processingLightSource",
];

/// A project saved for a machine other than the M1 Ultra.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OtherMachine {
    pub name: String,
    /// False when the file names a machine Lasercraft does not know.
    pub known: bool,
    /// The laser the settings were chosen for, such as `10 W blue laser`.
    pub laser: Option<String>,
    /// The project's power and speed were not imported, because they were
    /// chosen for a laser of another power.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settings_left: bool,
    /// Sheets with artwork that was over the edge of the bed.
    pub sheets: Vec<SheetOverEdge>,
    /// Each power and speed in the project, to test again.
    pub to_test: Vec<ChosenSettings>,
    /// Settings the M1 Ultra does not use.
    pub unused: Vec<LeftSetting>,
    /// Settings Lasercraft does not import.
    pub not_imported: Vec<LeftSetting>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetOverEdge {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
    /// How far the artwork was moved right and down, as one block; `None`
    /// when it was left as it is.
    pub moved_mm: Option<(f64, f64)>,
    /// Objects still over the edge.
    pub over_edge: usize,
    /// Objects wholly off the bed, which a sheet cannot hold.
    pub left_out: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChosenSettings {
    pub operation: String,
    pub power_percent: f64,
    pub speed_mm_s: f64,
    pub passes: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LeftSetting {
    pub label: String,
    pub values: Vec<String>,
}

impl OtherMachine {
    /// The machine in a device record; `None` for the M1 Ultra and for a
    /// record that does not say.
    pub fn read(device: &Value) -> Option<Self> {
        let code = device["deviceCode"].as_str()?.trim();
        let named = device["extName"].as_str().unwrap_or("").trim();
        if code.is_empty() || code == M1_ULTRA.0 || named == M1_ULTRA.1 {
            return None;
        }
        let known = OTHERS.iter().find(|(known, _)| *known == code);
        let name = known.map_or(if named.is_empty() { code } else { named }, |(_, name)| {
            *name
        });
        let powers: Vec<f64> = (device["power"].as_array().into_iter().flatten())
            .filter_map(Value::as_f64)
            .filter(|power| *power > 0.)
            .collect();
        Some(Self {
            name: name.chars().filter(|c| !c.is_control()).take(40).collect(),
            known: known.is_some(),
            laser: match powers[..] {
                [power] => Some(format!("{power} W laser")),
                _ => None,
            },
            ..Default::default()
        })
    }

    /// Notes what one object's settings had that its import does not.
    pub fn left(&mut self, values: &Map<String, Value>, mapped: &[&str]) {
        if let Some(laser) = values.get("laser").and_then(Value::as_str).and_then(laser) {
            self.laser = Some(laser);
        }
        for (key, value) in values {
            if mapped.contains(&key.as_str()) || NOT_SETTINGS.contains(&key.as_str()) {
                continue;
            }
            let Some(value) = shown(key, value) else {
                continue;
            };
            let list = if self.known && UNUSED.contains(&key.as_str()) {
                &mut self.unused
            } else {
                &mut self.not_imported
            };
            let label = label(key);
            match list.iter_mut().find(|setting| setting.label == label) {
                Some(setting) if setting.values.contains(&value) => {}
                Some(setting) => setting.values.push(value),
                None => list.push(LeftSetting {
                    label,
                    values: vec![value],
                }),
            }
        }
    }

    /// Notes the power and speed an object was imported with.
    pub fn chosen(&mut self, shape: &Shape, binding: Option<&VectorAssignment>) {
        let chosen = match (shape, binding) {
            (Shape::Bitmap { engrave, .. }, _) => {
                let EngraveSettings {
                    power_percent,
                    speed_mm_s,
                    passes,
                    ..
                } = *engrave;
                ChosenSettings {
                    operation: "Image".to_owned(),
                    power_percent,
                    speed_mm_s,
                    passes,
                }
            }
            (_, Some(binding)) if binding.active_operation == VectorOperation::Fill => {
                let settings = &binding.fill.settings;
                ChosenSettings {
                    operation: "Engrave".to_owned(),
                    power_percent: settings.power_percent,
                    speed_mm_s: settings.speed_mm_s,
                    passes: settings.passes,
                }
            }
            (_, Some(binding)) => {
                let (operation, settings) = match binding.active_operation {
                    VectorOperation::Cut => ("Cut", &binding.cut.settings),
                    _ => ("Score", &binding.score.settings),
                };
                ChosenSettings {
                    operation: operation.to_owned(),
                    power_percent: settings.power_percent,
                    speed_mm_s: settings.speed_mm_s,
                    passes: settings.passes,
                }
            }
            (_, None) => return,
        };
        if !self.to_test.contains(&chosen) {
            self.to_test.push(chosen);
        }
    }

    /// Moves artwork over the edge of the bed onto it as one block when the
    /// block fits, and notes the sheet. Artwork that does not fit stays, as
    /// does that of a machine Lasercraft does not know.
    pub fn place(&mut self, sheet: &str, mut shapes: Vec<&mut Shape>) {
        const EDGE: f64 = 1e-6;
        let bed = Document::default();
        let mut area = kurbo::Rect::new(f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for shape in &shapes {
            let (x, y, width, height) = shape.bounds();
            area.x0 = area.x0.min(x);
            area.y0 = area.y0.min(y);
            area.x1 = area.x1.max(x + width);
            area.y1 = area.y1.max(y + height);
        }
        // Centred along an axis it was over the edge on; the other one stays.
        let shift = |start: f64, end: f64, size: f64| {
            if start >= -EDGE && end <= size + EDGE {
                0.
            } else {
                (size - (end - start)) / 2. - start
            }
        };
        let by = (
            shift(area.x0, area.x1, bed.width_mm),
            shift(area.y0, area.y1, bed.height_mm),
        );
        if shapes.is_empty() || by == (0., 0.) {
            return;
        }
        let fits = area.width() <= bed.width_mm + EDGE && area.height() <= bed.height_mm + EDGE;
        let affine = kurbo::Affine::translate(by);
        let moved = self.known
            && fits
            && shapes
                .iter()
                .all(|shape| (*shape).clone().retransform(affine).is_ok());
        if moved {
            for shape in &mut shapes {
                let _ = shape.retransform(affine);
            }
        }
        self.sheets.push(SheetOverEdge {
            name: sheet.to_owned(),
            width_mm: area.width(),
            height_mm: area.height(),
            moved_mm: moved.then_some(by),
            over_edge: 0,
            left_out: 0,
        });
    }
}

/// `laser_blue_10W` in words.
fn laser(value: &str) -> Option<String> {
    let mut parts = value.strip_prefix("laser_")?.split('_');
    let (colour, power) = (parts.next()?, parts.next()?);
    let power: f64 = power.strip_suffix('W')?.parse().ok()?;
    Some(match colour {
        "blue" => format!("{power} W blue laser"),
        _ => format!("{power} W laser"),
    })
}

/// A setting's value, or `None` when it is off or not a plain value.
fn shown(key: &str, value: &Value) -> Option<String> {
    let text = match value {
        Value::Bool(true) => "On".to_owned(),
        Value::Number(number) if number.as_f64() != Some(0.) => number.to_string(),
        Value::String(text) if !text.is_empty() => match text.as_str() {
            "FOLLOW_ACTUALLY_POWER" => "Dynamic".to_owned(),
            "FIX_VALUE" => "Fixed value".to_owned(),
            _ => text.chars().take(40).collect(),
        },
        _ => return None,
    };
    let unit = match key {
        "airPump" | "powerCutoffValue" | "min_power" => "%",
        _ => "",
    };
    Some(text + unit)
}

/// A setting's name in words; an unlisted key is split into its words.
fn label(key: &str) -> String {
    let known = match key {
        "airPump" => "Air pump strength",
        "powerCutoff" | "powerCutoffType" => "Power control",
        "powerCutoffValue" | "min_power" => "Lowest power",
        "air_assistant" => "Air assist",
        "clahe_enable" => "Local contrast",
        "is_cross_scanning" => "Crossed engraving lines",
        "cut_offset" => "Cut offset",
        "z_offset" | "focus_offset" => "Focus offset",
        "lower_focus_enable" => "Lower focus while cutting",
        "perforation_mode" => "Perforation",
        "start_pause_time" => "Pause at the start of a cut",
        "end_pause_time" => "Pause at the end of a cut",
        "frequency" => "Pulse frequency",
        "mopaFrequency" => "MOPA pulse frequency",
        "pulseWidth" => "Pulse width",
        "dotDuration" => "Time per dot",
        "dpi" => "Image resolution (dpi)",
        "bitmapEngraveMode" => "Image engraving mode",
        "outlineTrace" => "Outline after engraving",
        "powerMinMaxRange" => "Power range",
        _ => {
            let mut words = String::new();
            for c in key.chars().filter(|c| !c.is_control()).take(40) {
                if c.is_ascii_uppercase() || c == '_' {
                    words.push(' ');
                }
                if c != '_' {
                    words.push(c.to_ascii_lowercase());
                }
            }
            return words.trim().to_owned();
        }
    };
    known.to_owned()
}
