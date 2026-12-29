//! The material a layer's settings came from, in the Layer tab: its name and
//! thickness, what was changed since, Update and Unlink.
use super::*;
use lasercraft::layer_material::{MaterialChange, MaterialState};
use serde_json::Value;

/// "Power: 60 → 80 %", from the material's value to the layer's.
fn change_text(change: &MaterialChange, units: DisplayUnits) -> String {
    let (name, unit) = match change.setting.as_str() {
        "power_percent" => ("Power", "%"),
        "speed_mm_s" => ("Speed", "mm/s"),
        "passes" => ("Passes", ""),
        "kerf_enabled" => ("Kerf offset", ""),
        "kerf_distance_mm" => ("Kerf offset", "mm"),
        "density_lines_per_cm" => ("Lines per cm", ""),
        "scan_mode" => ("Scan", ""),
        "scan_angle_degrees" => ("Scan angle", "°"),
        "angle_type" => ("Angle type", ""),
        "cross_angle" => ("Crosshatch", ""),
        "defocus_enabled" => ("Defocus", ""),
        "defocus_distance_mm" => ("Defocus distance", "mm"),
        "ramp_enabled" => ("Ramp", ""),
        "ramp_length_mm" => ("Ramp length", "mm"),
        "ramp_min_power_percent" => ("Ramp lowest power", "%"),
        "ramp_outer_edge" => ("Ramp on the outer edge", ""),
        "fill_type" => ("Fill type", ""),
        "offset_fill_direction" => ("Fill direction", ""),
        other => (other, ""),
    };
    let text = |value: &Value| match value {
        Value::Bool(on) => if *on { "on" } else { "off" }.to_owned(),
        Value::Number(number) => {
            let number = number.as_f64().unwrap_or_default();
            if unit == "mm" {
                units.format_length(number)
            } else {
                format!("{}", (number * 100.).round() / 100.)
            }
        }
        Value::String(text) => text.replace('_', " "),
        _ => "none".to_owned(),
    };
    let unit = if unit == "mm" { units.label() } else { unit };
    let space = if matches!(unit, "" | "°") { "" } else { " " };
    t!(
        "{name}: {a} → {b}{space}{unit}",
        name = name,
        a = text(&change.material),
        b = text(&change.now),
        space = space,
        unit = unit
    )
}

impl Studio {
    pub(super) fn layer_material_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let layer = self.selection_layer()?;
        if !self.document.layer_tool(layer).is_laser() {
            return None;
        }
        let entry = self.document.layer(layer)?;
        let link = entry.linked_material()?;
        let editor = self.handle.editor();
        let state = (editor.layer_materials.iter())
            .find(|(linked, _)| *linked == layer)
            .map(|(_, state)| *state);
        let title = match link.thickness_mm {
            Some(mm) => format!(
                "{} · {} {}",
                link.title,
                self.display_units.format_length(mm),
                self.display_units.label()
            ),
            None => link.title,
        };
        let note = match state {
            Some(MaterialState::Changed) => {
                Some("The material has other settings now, or for this laser module.")
            }
            Some(MaterialState::Unavailable) => {
                Some("This computer has no settings from this material for this operation.")
            }
            _ => None,
        };
        let several = entry.operation_count() > 1;
        let changed = !link.changed.is_empty() || !link.changed_operations.is_empty();
        let can_update = entry.takes_material_update(state);
        // Each operation with changes, numbered where there are several.
        let changes: Vec<_> = std::iter::once((1, link.changed))
            .chain((link.changed_operations.into_iter()).map(|o| (o.number, o.changed)))
            .filter(|(_, changes)| !changes.is_empty())
            .flat_map(|(number, changes)| {
                (several.then(|| t!("Operation {number}, changed by hand:", number = number)))
                    .into_iter()
                    .chain((changes.iter()).map(|c| change_text(c, self.display_units)))
                    .collect::<Vec<_>>()
            })
            .collect();
        let line = || div().whitespace_normal();
        let mut button = |id, label, hint, action: &'static str, done| {
            text_options_ui::text_button(id, label, false)
                .on_hover(Studio::hint(hint, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.layer_command_with(action, json!({ "layer": layer }), done);
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        Some(
            div()
                .debug_selector(|| "layer-material".into())
                .px(px(16.))
                .pb(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(px(11.))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(rgb(palette().text_muted))
                                .child(tr("Material")),
                        )
                        .child(line().min_w_0().child(tr(title))),
                )
                .when(changed, |row| {
                    row.child(
                        line()
                            .debug_selector(|| "layer-material-changed".into())
                            .text_color(rgb(palette().danger))
                            .when(!several, |row| row.child(tr("Changed since:")))
                            .children(changes.into_iter().map(|text| line().child(text)))
                            .when(several && can_update, |row| {
                                row.child(line().child(tr("Update leaves these as they are.")))
                            }),
                    )
                })
                .when(!changed && note.is_none(), |row| {
                    row.child(
                        line()
                            .debug_selector(|| "layer-material-same".into())
                            .text_color(rgb(palette().text_muted))
                            .child(tr("Settings as the material has them")),
                    )
                })
                .children(note.map(|note| {
                    line()
                        .debug_selector(|| "layer-material-note".into())
                        .child(tr(note))
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .when(can_update, |row| {
                            row.child(button(
                                "layer-material-update",
                                "Update from material",
                                "Take the material's settings again; tabs, leads and objects with their own settings stay",
                                "update_layer_material",
                                "Layer updated from its material",
                            ))
                        })
                        .child(button(
                            "layer-material-unlink",
                            "Unlink",
                            "Keep these settings and forget the material",
                            "unlink_layer_material",
                            "Layer no longer linked to a material",
                        )),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayUnits, MaterialChange, change_text};
    use serde_json::json;

    #[test]
    fn changes_read_from_the_material_to_the_layer() {
        let change = |setting: &str, material, now| MaterialChange {
            setting: setting.into(),
            material,
            now,
        };
        for (change, text) in [
            (
                change("power_percent", json!(60.0), json!(80.5)),
                "Power: 60 → 80.5 %",
            ),
            (change("passes", json!(1), json!(2)), "Passes: 1 → 2"),
            (
                change("cross_angle", json!(false), json!(true)),
                "Crosshatch: off → on",
            ),
            (
                change("scan_angle_degrees", json!(0.0), json!(45.0)),
                "Scan angle: 0 → 45°",
            ),
        ] {
            assert_eq!(change_text(&change, DisplayUnits::Mm), text);
        }
        assert_eq!(
            change_text(
                &change("ramp_length_mm", json!(25.4), json!(12.7)),
                DisplayUnits::In
            ),
            "Ramp length: 1 → 0.5 in"
        );
    }
}
