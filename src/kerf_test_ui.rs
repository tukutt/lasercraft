//! The measuring half of the Kerf test dialog: type the gap the cut strips
//! leave, read the kerf offset and put it on a layer or in an own material.
//! The arithmetic lives in `lasercraft::generators::kerf_from_gap`.
use super::*;
use lasercraft::generators::{KERF_TEST_CUTS, MeasuredKerf, kerf_from_gap};
use lasercraft::material_context::VectorOperation;
use serde_json::Value;

pub(super) struct KerfReading {
    gap: Entity<InputState>,
    /// The own materials that have a Cut.
    pub materials: Vec<Value>,
    /// Where the offset went, or why it did not.
    pub notice: Option<Result<String, String>>,
    pending: bool,
}

/// The Cut process of a saved material.
fn cut_of(material: &Value) -> Option<&Value> {
    recipe_ui::processes(material).find(|process| process["operation"] == "cut")
}

impl Studio {
    pub(super) fn new_kerf_reading(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (KerfReading, Subscription) {
        let gap = cx.new(|cx| InputState::new(window, cx));
        // Only typing: a blinking cursor must not clear the confirmation.
        let redraw = cx.subscribe(&gap, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(kerf) = this.kerf_reading() {
                    kerf.notice = None;
                }
                cx.notify();
            }
        });
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(cmd::Command::UserRecipes(cmd::UserRecipesArgs {
                        favourites_only: false,
                    }))
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let Some(kerf) = studio.kerf_reading() else {
                    return;
                };
                match reply.result.filter(|_| reply.ok) {
                    Some(result) => {
                        let all = result["recipes"].as_array().cloned().unwrap_or_default();
                        kerf.materials = all.into_iter().filter(|m| cut_of(m).is_some()).collect();
                    }
                    None => kerf.notice = reply.error.map(Err),
                }
                cx.notify();
            });
        })
        .detach();
        let reading = KerfReading {
            gap,
            materials: Vec::new(),
            notice: None,
            pending: false,
        };
        (reading, redraw)
    }

    fn kerf_reading(&mut self) -> Option<&mut KerfReading> {
        self.generator.as_mut()?.kerf.as_mut()
    }

    /// The kerf from the typed gap; `None` while nothing is typed.
    fn typed_kerf(&self, cx: &App) -> Option<Result<MeasuredKerf, String>> {
        let dialog = self.generator.as_ref()?;
        let text = dialog
            .kerf
            .as_ref()?
            .gap
            .read(cx)
            .value()
            .trim()
            .to_string();
        if text.is_empty() {
            return None;
        }
        Some(match dialog.units().parse_length(&text) {
            Some(gap) => kerf_from_gap(gap).map_err(|e| e.to_string()),
            None => Err("Enter a number for the gap".into()),
        })
    }

    /// Cut layers with artwork that takes their settings; a kerf test's own
    /// layer stays without an offset.
    fn cut_layers(&self) -> Vec<u8> {
        let test = |id: u64| {
            let target = lasercraft::model::GroupMember::Shape { id };
            self.document
                .object_names
                .iter()
                .any(|n| n.target == target && n.name.starts_with("Kerf test "))
        };
        self.document
            .cut_list()
            .into_iter()
            .filter(|row| row.settings.active_operation == VectorOperation::Cut)
            .map(|row| row.layer)
            .filter(|&layer| {
                self.document
                    .processing_settings
                    .iter()
                    .any(|a| a.layer == layer && a.follow_layer && !test(a.shape_id))
            })
            .collect()
    }
    /// "Layer 2" or its name, and how many of its objects the change does not reach.
    fn layer_reached(&self, layer: u8) -> String {
        let own = self
            .document
            .processing_settings
            .iter()
            .filter(|a| a.layer == layer && !a.follow_layer)
            .count();
        let title = self.document.layer_title(layer);
        match own {
            0 => title,
            1 => t!("{title}; 1 object keeps its own settings", title = title),
            own => t!(
                "{title}; {own} objects keep their own settings",
                title = title,
                own = own
            ),
        }
    }

    fn kerf_applied(&mut self, kerf: MeasuredKerf, place: String, reply: LiveReply) {
        if reply.ok {
            self.measured_kerf_mm = Some(kerf.kerf_mm);
        }
        let notice = if reply.ok {
            Ok(t!(
                "Kerf offset {a} mm set on {place}",
                a = kerf.kerf_offset_mm,
                place = place
            ))
        } else {
            Err(reply
                .error
                .unwrap_or_else(|| "Kerf offset not saved".into()))
        };
        if let Some(reading) = self.kerf_reading() {
            reading.pending = false;
            reading.notice = Some(notice);
        }
    }

    fn kerf_to_layer(&mut self, layer: u8, kerf: MeasuredKerf) {
        if self.editor_settings_pending() || self.queued_history.is_some() {
            if let Some(reading) = self.kerf_reading() {
                reading.notice = Some(Err("Apply or reset pending settings first".into()));
            }
            return;
        }
        let edit = json!({
            "layer": layer,
            "cut": {"kerf_enabled": true, "kerf_distance_mm": kerf.kerf_offset_mm},
        });
        let Ok(command) = cmd::Command::parse("set_layer", edit) else {
            return;
        };
        if let Some(reading) = self.kerf_reading() {
            reading.pending = true;
        }
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, move |studio, reply| {
            studio.refresh();
            let place = studio.layer_reached(layer);
            studio.kerf_applied(kerf, place, reply);
        });
    }

    /// Change only the kerf offset of a material's Cut.
    fn kerf_to_material(&mut self, id: u64, kerf: MeasuredKerf, cx: &mut Context<Self>) {
        let Some(reading) = self.kerf_reading() else {
            return;
        };
        let Some(material) = reading.materials.iter_mut().find(|m| m["id"] == id) else {
            return;
        };
        let name = material["details"]["name"].as_str().unwrap_or_default();
        let name = name.to_owned();
        let Some(mut process) = cut_of(material).cloned() else {
            return;
        };
        let options = &mut process["settings"]["cut_options"];
        if !options.is_object() {
            *options = json!(lasercraft::model::CutOptions::OFF);
        }
        options["kerf_enabled"] = json!(true);
        options["kerf_distance_mm"] = json!(kerf.kerf_offset_mm);
        let command =
            match cmd::Command::parse("add_to_user_recipe", json!({"id": id, "settings": process}))
            {
                Ok(command) => command,
                Err(error) => {
                    reading.notice = Some(Err(error.message));
                    return;
                }
            };
        reading.pending = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(CommandRequest::from(command)) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.kerf_applied(kerf, name, reply);
                cx.notify();
            });
        })
        .detach();
    }

    /// "Type the gap" under the strips' preview.
    pub(super) fn kerf_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let dialog = self.generator.as_ref()?;
        let reading = dialog.kerf.as_ref()?;
        let muted = |text: String| {
            div()
                .whitespace_normal()
                .text_color(rgb(palette().text_muted))
                .child(tr(text))
        };
        let section = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(muted(
                "1. Create the strips. While the whole test is selected, give it the Cut settings \
                 and focus you will use, then cut it. Its kerf offset is off."
                    .into(),
            ))
            .child(muted(t!(
                "2. Leave the frame in place, push all the strips to one side and measure the gap \
                 that is left. It is {kerf_test_cuts} times the kerf.",
                kerf_test_cuts = KERF_TEST_CUTS
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(t!("Measured gap ({a})", a = dialog.units().label()))
                    .child(
                        div()
                            .debug_selector(|| "kerf-gap".into())
                            .w(px(90.))
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(Input::new(&reading.gap)),
                    ),
            );
        let kerf = match self.typed_kerf(cx) {
            None => return Some(section),
            Some(Err(error)) => {
                return Some(
                    section.child(div().text_color(rgb(palette().danger)).child(tr(error))),
                );
            }
            Some(Ok(kerf)) => kerf,
        };
        let choice = |id: String, label: String| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .px(px(10.))
                .py(px(3.))
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(palette().border))
                .when(reading.pending, |d| d.opacity(0.5))
                .when(!reading.pending, |d| d.cursor_pointer())
                .child(tr(label))
        };
        let pending = reading.pending;
        let mut places = div()
            .id("kerf-places")
            .max_h(px(90.))
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .gap(px(6.));
        let layers = self.cut_layers();
        for &layer in &layers {
            places = places.child(
                choice(
                    format!("kerf-layer-{layer}"),
                    self.document.layer_title(layer),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !pending {
                        this.kerf_to_layer(layer, kerf);
                    }
                    cx.notify();
                })),
            );
        }
        for material in &reading.materials {
            let Some(id) = material["id"].as_u64() else {
                continue;
            };
            let name = material["details"]["name"].as_str().unwrap_or_default();
            places = places.child(
                choice(format!("kerf-material-{id}"), name.to_owned()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if !pending {
                            this.kerf_to_material(id, kerf, cx);
                        }
                        cx.notify();
                    },
                )),
            );
        }
        let none = layers.is_empty() && reading.materials.is_empty();
        Some(
            section
                .child(
                    div()
                        .debug_selector(|| "kerf-result".into())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!(
                            "Kerf {a} mm · Kerf offset {b} mm on each side",
                            a = kerf.kerf_mm,
                            b = kerf.kerf_offset_mm
                        )),
                )
                .child(muted(if none {
                    "No artwork is on a Cut layer and none of your materials has a Cut yet.".into()
                } else {
                    "Set the kerf offset on a Cut layer or one of your materials:".into()
                }))
                .child(places)
                .children(reading.notice.as_ref().map(|notice| {
                    let (text, colour) = match notice {
                        Ok(text) => (text, palette().text),
                        Err(text) => (text, palette().danger),
                    };
                    div()
                        .debug_selector(|| "kerf-notice".into())
                        .text_color(rgb(colour))
                        .child(tr_text(text))
                })),
        )
    }
}
