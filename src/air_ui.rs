//! Air assist for each laser operation: its row in the Layer tab, and what the
//! run order says of it. Each pump model keeps the unit it counts in.
use super::*;
use lasercraft::{
    accessory_settings::{AirAssistState, Observed},
    air::{AirAssist, MAX_LEVEL},
    device::ConnectionState,
    material_context::VectorOperation,
    run_order::WorkLine,
};

/// What the connected machine told of its air.
struct Pump {
    second_model: bool,
    /// The levels for cuts and for the rest; `None` when the air is off.
    job: Option<(u8, u8)>,
}

/// Whose air a row sets.
#[derive(Clone, Copy)]
enum Place {
    Operation(u8, usize),
    Images,
}

fn air_text(air: AirAssist) -> String {
    match air {
        AirAssist::Level(0) => tr("off").to_string(),
        AirAssist::Level(level) => t!("level {n}", n = level),
        AirAssist::FlowPercent(percent) => format!("{percent} %"),
    }
}

impl Studio {
    fn pump(&self) -> Option<Pump> {
        let device = self.handle.device();
        if device.connection.state != ConnectionState::Connected {
            return None;
        }
        let read = device.settings.last_success.as_ref()?;
        let accessories = read.accessories.as_ref()?;
        let level = |observed: &Observed<u8>| match observed {
            Observed::Value(level) => Some(*level),
            _ => None,
        };
        Some(Pump {
            second_model: accessories.v2_source_predicate?,
            job: match accessories.state {
                Observed::Value(AirAssistState::Off) => None,
                _ => Some((
                    level(&read.settings.airassist_cut)?,
                    level(&read.settings.airassist_grave)?,
                )),
            },
        })
    }

    fn set_air(&mut self, place: Place, air: serde_json::Value) {
        match place {
            Place::Operation(layer, number) => {
                self.edit_layer(json!({"layer":layer,"number":number,"air":air}));
            }
            Place::Images => {
                self.layer_command_with("set_image_air", json!({"air":air}), "Air assist changed");
            }
        }
    }

    /// The Layer tab's air assist, for the operations of a laser layer or for
    /// the images.
    pub(super) fn air_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let layer = (self.selection_layer()).filter(|l| self.document.layer_tool(*l).is_laser());
        let rows: Vec<_> = if self.active_bitmap().is_some() && self.active_ink().is_none() {
            vec![(
                Place::Images,
                tr("Images").to_string(),
                self.document.image_air,
                false,
            )]
        } else {
            let entry = self.document.layer(layer?)?;
            let first = (entry.settings.active_operation, entry.air);
            let more = entry
                .more
                .iter()
                .map(|o| (o.settings.active_operation, o.air));
            (std::iter::once(first).chain(more).enumerate())
                .filter(|(_, (operation, _))| operation.is_output())
                .map(|(index, (operation, air))| {
                    let name = tr(operation.label()).to_string();
                    let name = if entry.more.is_empty() {
                        name
                    } else {
                        format!("{} {name}", index + 1)
                    };
                    let cut = operation == VectorOperation::Cut;
                    (
                        Place::Operation(entry.layer, index + 1),
                        name,
                        air.of(operation),
                        cut,
                    )
                })
                .collect()
        };
        if rows.is_empty() {
            return None;
        }
        let pump = self.pump();
        let second = pump.as_ref().is_some_and(|pump| pump.second_model);
        let muted = |text: String| {
            div()
                .whitespace_normal()
                .text_size(px(10.))
                .text_color(rgb(palette().text_muted))
                .child(text)
        };
        let warning = |text: String| {
            div()
                .p(px(5.))
                .rounded(px(4.))
                .whitespace_normal()
                .bg(rgb(palette().warning_soft))
                .text_color(rgb(palette().warning_text))
                .child(text)
        };
        let mut section = div()
            .debug_selector(|| "layer-air".into())
            .px(px(16.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(11.))
            .child(tr("Air assist"));
        for (row, (place, name, air, cut)) in rows.into_iter().enumerate() {
            let fixed = second && !cut;
            let other = match air {
                Some(AirAssist::Level(_)) => second && cut,
                Some(AirAssist::FlowPercent(_)) => pump.is_some() && !second,
                None => false,
            };
            let mut line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(3.))
                .child(div().w_full().truncate().child(name));
            if fixed {
                line = line.child(muted(tr("Fixed on this pump").to_string()).flex_1());
            } else {
                line = line.child(self.air_button(
                    format!("layer-air-{row}-job"),
                    tr("As in the job").to_string(),
                    air.is_none(),
                    place,
                    json!("as_in_job"),
                    cx,
                ));
                if second {
                    let now = match air {
                        Some(AirAssist::FlowPercent(percent)) => percent,
                        _ => 100,
                    };
                    let tens = now / 10 * 10;
                    let less = if tens < now {
                        tens
                    } else {
                        now.saturating_sub(10)
                    }
                    .max(1);
                    let more = (tens + 10).min(100);
                    for (id, text, to) in [("less", "−", less), ("more", "+", more)] {
                        if id == "more" {
                            line = line.child(
                                div()
                                    .debug_selector(move || format!("layer-air-{row}-flow"))
                                    .w(px(38.))
                                    .text_center()
                                    .child(format!("{now} %")),
                            );
                        }
                        line = line.child(self.air_button(
                            format!("layer-air-{row}-{id}"),
                            text.into(),
                            false,
                            place,
                            json!({"flow_percent":to}),
                            cx,
                        ));
                    }
                } else {
                    for level in 0..=MAX_LEVEL {
                        line = line.child(self.air_button(
                            format!("layer-air-{row}-{level}"),
                            level.to_string(),
                            air == Some(AirAssist::Level(level)),
                            place,
                            json!({"level":level}),
                            cx,
                        ));
                    }
                }
            }
            section = section.child(line);
            if other || pump.is_none() && matches!(air, Some(AirAssist::FlowPercent(_))) {
                let value = air.map(air_text).unwrap_or_default();
                let text = if other {
                    t!(
                        "Set to {value} for the other pump model. Choose a value for this one, or As in the job.",
                        value = value
                    )
                } else {
                    t!("Set to {value}, for the second pump model.", value = value)
                };
                section = section
                    .child(warning(text).debug_selector(move || format!("layer-air-other-{row}")));
            }
            let off = match (air, &pump) {
                (Some(air), _) => air == AirAssist::Level(0) && !second,
                (None, Some(pump)) => !second && pump.job.is_none_or(|(cut, _)| cut == 0),
                (None, None) => false,
            };
            if cut && off {
                section = section.child(
                    warning(
                        tr("Cutting with the air off: flames are more likely. Stay beside the machine.")
                            .to_string(),
                    )
                    .debug_selector(move || format!("layer-air-off-{row}")),
                );
            }
        }
        let note = match &pump {
            None => "The pump was not detected. Levels 0 to 4 are for the first model, 0 is off.",
            Some(_) if second => {
                "Second pump model: the flow can be set for cuts only. Other work keeps the fixed flow of this pump."
            }
            Some(_) => "First pump model: levels 0 to 4, 0 is off.",
        };
        Some(section.child(muted(tr(note).to_string()).debug_selector(|| "layer-air-pump".into())))
    }

    fn air_button(
        &self,
        id: String,
        text: String,
        chosen: bool,
        place: Place,
        air: serde_json::Value,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .h(px(22.))
            .min_w(px(20.))
            .px(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if chosen {
                palette().accent
            } else {
                palette().divider
            }))
            .when(chosen, |button| button.bg(rgb(palette().accent_soft)))
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible(|s| s.border_color(rgb(palette().accent)))
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .child(text)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_air(place, air.clone());
                cx.notify();
            }))
    }

    /// Beside the air of the job, before it is sent.
    pub(super) fn own_air_note(&self) -> Option<&'static str> {
        let own = (self.document.work_plan().lines.iter()).any(|line| line.air.is_some());
        own.then(|| tr("Some operations have their own air: see Run order."))
    }

    /// The air of a line of the run order, and whether it cuts without any.
    pub(super) fn line_air_text(&self, line: &WorkLine) -> Option<(String, bool)> {
        if !line.tool.is_laser() {
            return None;
        }
        let pump = self.pump();
        let second = pump.as_ref().is_some_and(|pump| pump.second_model);
        if second && !line.cuts() {
            return Some((tr("Air assist: fixed on this pump").to_string(), false));
        }
        let (text, off) = match (line.air, &pump) {
            (Some(air), _) => (air_text(air), line.air_off && !second),
            (None, Some(pump)) if !second => {
                let level = pump
                    .job
                    .map_or(0, |(cut, other)| if line.cuts() { cut } else { other });
                let text = t!(
                    "as in the job ({level})",
                    level = air_text(AirAssist::Level(level))
                );
                (text, line.cuts() && level == 0)
            }
            (None, _) => (tr("as in the job").to_string(), false),
        };
        Some((t!("Air assist: {air}", air = text), off))
    }
}
