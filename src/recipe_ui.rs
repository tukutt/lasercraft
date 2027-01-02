//! The owner's recipes: "Save as material" from the processing panel, and the
//! "My materials" and "Favourites" lists of the Material library. The library
//! itself, its checks and applying a recipe live in the engine.
use super::*;
use crate::tool_scope_ui::ToolScope;
use lasercraft::app_preferences::decimal;
use serde_json::Value;

const FIELDS: [&str; 4] = ["Name", "Material", "Thickness (mm, optional)", "Notes"];
/// The processes one material can have settings for.
const PROCESSES: [(&str, &str); 4] = [
    ("score", "Score"),
    ("fill", "Engrave"),
    ("cut", "Cut"),
    ("bitmap", "Image"),
];
const SETTINGS: [&str; 4] = ["Power (%)", "Speed (mm/s)", "Passes", "Lines per cm"];

/// One process of the form. All its numbers empty means the material has none.
struct ProcessRow {
    label: &'static str,
    /// The process as saved, or defaults that the typed numbers complete.
    process: Value,
    inputs: Vec<Entity<InputState>>,
}

/// Every process of a recipe, the first one included.
pub(super) fn processes(recipe: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(&recipe["process"])
        .chain(recipe["other_processes"].as_array().into_iter().flatten())
        .filter(|process| process.is_object())
}

/// The settings the form edits, in the order of `FIELDS` after the details.
fn setting_keys(settings: &Value) -> Vec<&'static str> {
    let mut keys = vec!["power_percent", "speed_mm_s", "passes"];
    keys.extend(
        ["density_lines_per_cm", "density_lines_cm"]
            .into_iter()
            .find(|key| settings.get(key).is_some()),
    );
    keys
}

/// A process with default settings, completed by the typed numbers.
fn new_process(operation: &str) -> Value {
    let settings = match operation {
        "fill" => json!(lasercraft::material_context::FillSettings::default()),
        "bitmap" => json!(lasercraft::raster::EngraveSettings::default()),
        _ => json!({"power_percent":1.,"speed_mm_s":1.,"passes":1}),
    };
    json!({"operation":operation,"settings":settings})
}

/// The save or edit form. It belongs to the project it was opened in.
pub(super) struct RecipeForm {
    /// The recipe being edited; `None` saves the selection's settings as a new one.
    editing: Option<u64>,
    /// The settings the form edits; empty when it saves the selection's.
    rows: Vec<ProcessRow>,
    /// The selection's settings, when the form saves those.
    saving: Value,
    /// The saved materials the selection's settings can join, and the one
    /// chosen; `None` makes a new material.
    pub materials: Vec<Value>,
    pub into: Option<u64>,
    /// The settings are the layer's, which the targets may not have.
    of_layer: bool,
    targets: Vec<SelectionTarget>,
    /// The document, revision and selection the targets were read from; a save
    /// is refused once any of them has changed.
    document_id: String,
    revision: u64,
    selection_epoch: u64,
    inputs: Vec<Entity<InputState>>,
    focus: FocusHandle,
    pub error: Option<String>,
    /// Save was sent and its reply hasn't arrived yet.
    pub pending: bool,
}

const ARTWORK_CHANGED: &str =
    "The artwork changed after this form opened. Cancel, then save the recipe again.";

impl RecipeForm {
    /// Where a save takes its settings: the layer's as read, or the targets.
    fn source(&self) -> Value {
        if self.of_layer {
            json!({"settings": self.saving})
        } else {
            json!({
                "targets": self.targets,
                "expected_selection_epoch": self.selection_epoch,
            })
        }
    }
    /// The saved material the selection's settings go in.
    fn chosen(&self) -> Option<&Value> {
        self.materials
            .iter()
            .find(|material| self.into.is_some() && material["id"].as_u64() == self.into)
    }
    /// What saving does to the chosen material.
    pub fn effect(&self) -> Option<String> {
        let old = processes(self.chosen()?)
            .find(|process| process["operation"] == self.saving["operation"]);
        Some(match old {
            Some(old) => t!(
                "Replaces {a}. Its other processes stay.",
                a = process_label(old)
            ),
            None => "Adds this process; the material's other processes stay.".into(),
        })
    }
}

/// "Cut · 90 % · 6 mm/s · 2 passes" for a recipe's `process`, with its lines
/// per cm and kerf offset when it has them.
pub(super) fn process_label(process: &Value) -> String {
    let settings = &process["settings"];
    let operation = match process["operation"].as_str() {
        Some("score") => "Score",
        Some("fill") => "Engrave",
        Some("cut") => "Cut",
        _ => "Image engrave",
    };
    let passes = settings["passes"].as_u64().unwrap_or(1);
    let mut label = format!(
        "{operation} · {a} % · {b} mm/s · {passes} {c}",
        a = settings["power_percent"].as_f64().unwrap_or_default(),
        b = settings["speed_mm_s"].as_f64().unwrap_or_default(),
        c = if passes == 1 { "pass" } else { "passes" }
    );
    if let Some(lines) = ["density_lines_per_cm", "density_lines_cm"]
        .into_iter()
        .find_map(|key| settings[key].as_u64())
        && settings["mode"] != "pass_through"
    {
        label += &format!(" · {lines} lines per cm");
    }
    let options = &settings["cut_options"];
    if options["kerf_enabled"] == true {
        let kerf = options["kerf_distance_mm"].as_f64().unwrap_or_default();
        label += &format!(" · kerf offset {kerf} mm");
    }
    label
}

pub(super) fn recipe_subtitle(recipe: &Value) -> String {
    let details = &recipe["details"];
    let mut parts = vec![details["material"].as_str().unwrap_or_default().to_owned()];
    if let Some(thickness) = details["thickness_mm"].as_f64() {
        parts.push(format!("{thickness} mm"));
    }
    parts.push(process_label(&recipe["process"]));
    parts.join(" · ")
}

impl Studio {
    /// Open the form to save the selection's settings, to edit a saved recipe,
    /// or, for a `recipe` without an ID, to save it as a new one.
    pub(super) fn open_recipe_form(
        &mut self,
        recipe: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut saving = Value::Null;
        let mut of_layer = false;
        if recipe.is_none() {
            if let Some(reason) = self.composition_blocker() {
                self.message = Notice::info(reason);
                return;
            }
            if self.selection.observed.targets.is_empty() {
                self.message = Notice::info("Select artwork to save its settings");
                return;
            }
            let layer = match self.tool_scope {
                ToolScope::Layer(layer) => self.document.layer_settings(layer),
                ToolScope::Objects => None,
            };
            let settings = match layer {
                Some(settings) => lasercraft::controller::assignment_recipe_settings(settings),
                None => lasercraft::controller::shared_recipe_settings(
                    &self.document,
                    &self.selection.observed.targets,
                ),
            };
            of_layer = layer.is_some();
            match settings {
                Ok(settings) => saving = json!(settings),
                Err(error) => {
                    self.message = Notice::info(error.to_string());
                    return;
                }
            }
        }
        let canvas_material = self
            .document
            .material_contexts
            .iter()
            .find(|c| c.scope == lasercraft::output::OutputScope::PRIMARY)
            .and_then(|c| c.material.as_ref())
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let values = match recipe {
            Some(recipe) => {
                let details = &recipe["details"];
                vec![
                    details["name"].as_str().unwrap_or_default().to_owned(),
                    details["material"].as_str().unwrap_or_default().to_owned(),
                    details["thickness_mm"]
                        .as_f64()
                        .map(|t| t.to_string())
                        .unwrap_or_default(),
                    details["notes"].as_str().unwrap_or_default().to_owned(),
                ]
            }
            None => vec![String::new(), canvas_material, String::new(), String::new()],
        };
        let mut input = |value: String| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(value, window, cx);
                state
            })
        };
        let inputs = values.into_iter().map(&mut input).collect();
        let rows = recipe.map_or_else(Vec::new, |recipe| {
            PROCESSES
                .into_iter()
                .map(|(key, label)| {
                    let saved = processes(recipe).find(|process| process["operation"] == key);
                    let process = saved.cloned().unwrap_or_else(|| new_process(key));
                    let settings = &process["settings"];
                    let inputs = setting_keys(settings)
                        .into_iter()
                        .map(|name| {
                            let value = saved.and_then(|_| settings[name].as_f64());
                            input(value.map(|v| v.to_string()).unwrap_or_default())
                        })
                        .collect();
                    ProcessRow {
                        label,
                        process,
                        inputs,
                    }
                })
                .collect()
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.recipe_form = Some(RecipeForm {
            editing: recipe.and_then(|r| r["id"].as_u64()),
            rows,
            saving,
            materials: Vec::new(),
            into: None,
            of_layer,
            targets: self.selection.observed.targets.clone(),
            document_id: self.metadata.document_id.clone(),
            revision: self.metadata.revision,
            selection_epoch: self.selection.observed.epoch,
            inputs,
            focus,
            error: None,
            pending: false,
        });
        if recipe.is_none() {
            self.load_form_materials(cx);
        }
    }

    /// List the saved materials in the open form.
    fn load_form_materials(&mut self, cx: &mut Context<Self>) {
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
                let Some(form) = studio.recipe_form.as_mut() else {
                    return;
                };
                match reply.result.filter(|_| reply.ok) {
                    Some(result) => {
                        form.materials = result["recipes"].as_array().cloned().unwrap_or_default();
                    }
                    None => form.error = reply.error,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where the selection's settings go: a new material or a saved one, and
    /// what that does to the saved one.
    fn recipe_destination(&self, form: &RecipeForm, cx: &mut Context<Self>) -> Div {
        let choice = |id: String, label: String, into: Option<u64>| {
            let chosen = form.into == into;
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .flex_shrink_0()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(if chosen {
                    palette().success
                } else {
                    palette().border
                }))
                .cursor_pointer()
                .truncate()
                .child(tr(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.recipe_form.as_mut().filter(|f| !f.pending) {
                        form.into = into;
                        form.error = None;
                    }
                    cx.notify();
                }))
        };
        let mut list = div()
            .id("recipe-into-list")
            .max_h(px(170.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(choice(
                "recipe-into-new".into(),
                "New material".into(),
                None,
            ));
        for material in &form.materials {
            let Some(id) = material["id"].as_u64() else {
                continue;
            };
            let details = &material["details"];
            let mut label = details["name"].as_str().unwrap_or_default().to_owned();
            if let Some(thickness) = details["thickness_mm"].as_f64() {
                label += &format!(" · {thickness} mm");
            }
            list = list.child(choice(format!("recipe-into-{id}"), label, Some(id)));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(tr(process_label(&form.saving)))
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Save in")),
            )
            .child(list)
            .when_some(form.effect(), |d, effect| {
                d.child(
                    div()
                        .debug_selector(|| "recipe-into-effect".into())
                        .whitespace_normal()
                        .text_color(rgb(palette().text_muted))
                        .child(effect),
                )
            })
    }

    /// Open an empty form for a material that xTool's library doesn't have.
    /// No number is suggested, because none suits every material.
    pub(super) fn add_material(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_recipe_form(Some(&json!({})), window, cx);
    }

    /// Open the form with the selected catalogue material's settings, to save
    /// as the owner's own material. xTool updates never change that copy.
    pub(super) fn derive_material(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let material = &self.material;
        let row = material
            .materials
            .iter()
            .find(|row| row["id"].as_i64() == material.material_id);
        // The current material may be on another page of the list.
        let name = row.and_then(material_ui::material_name).or_else(|| {
            let current = material.selected_identity.as_ref()?;
            (Some(current.id) == material.material_id).then(|| current.name.clone())
        });
        let name = name.unwrap_or_default();
        let name: String = name.chars().take(80).collect();
        let defaults = material
            .preview
            .as_ref()
            .map_or(&Value::Null, |preview| &preview["context"]["defaults"]);
        let copied: Vec<Value> = material
            .default_variants()
            .into_iter()
            .map(|(key, _, _)| json!({"operation":key,"settings":defaults[key]["settings"]}))
            .collect();
        let mut details = json!({"name":name,"material":name});
        if !copied.is_empty() {
            details["notes"] = json!(format!(
                "From the xTool settings for the {a} W laser",
                a = material.module.code()
            ));
        }
        if let Some(thickness) = row
            .map(|row| &row["thickness"])
            .or_else(|| {
                material
                    .recipes
                    .first()
                    .map(|recipe| &recipe["key"]["thickness"])
            })
            .and_then(|thickness| thickness["source_decimal"].as_str())
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|t| *t > 0.)
        {
            details["thickness_mm"] = json!(thickness);
        }
        let recipe = json!({"details":details,"other_processes":copied});
        self.open_recipe_form(Some(&recipe), window, cx);
    }

    fn submit_recipe_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.recipe_form.as_mut().filter(|f| !f.pending) else {
            return;
        };
        // The engine checks targets; a layer's settings are checked here.
        if form.of_layer
            && (&form.document_id, form.revision)
                != (&self.metadata.document_id, self.metadata.revision)
        {
            form.error = Some(ARTWORK_CHANGED.into());
            return;
        }
        if let Some(id) = form.into {
            let mut arguments = form.source();
            arguments["id"] = json!(id);
            self.send_recipe_form("add_to_user_recipe", arguments, cx);
            return;
        }
        let text = |index: usize| form.inputs[index].read(cx).value().trim().to_string();
        let thickness = text(2);
        let thickness = if thickness.is_empty() {
            None
        } else if let Ok(value) = decimal(&thickness).parse::<f64>() {
            Some(value)
        } else {
            form.error = Some("Enter the thickness in mm, or leave it empty".into());
            return;
        };
        let mut material = text(1);
        if material.is_empty() && !form.rows.is_empty() {
            material = text(0);
        }
        let mut details = json!({"name":text(0),"material":material,"notes":text(3)});
        if let Some(thickness) = thickness {
            details["thickness_mm"] = json!(thickness);
        }
        let mut typed = Vec::new();
        for row in &form.rows {
            let values: Vec<_> = row
                .inputs
                .iter()
                .map(|input| input.read(cx).value().trim().to_string())
                .collect();
            if values.iter().all(String::is_empty) {
                continue;
            }
            let mut process = row.process.clone();
            let settings = &mut process["settings"];
            for (index, key) in setting_keys(settings).into_iter().enumerate() {
                let number = if settings[key].is_u64() {
                    values[index].parse::<u64>().ok().map(|n| json!(n))
                } else {
                    decimal(&values[index])
                        .parse::<f64>()
                        .ok()
                        .map(|n| json!(n))
                };
                let Some(number) = number else {
                    form.error = Some(format!(
                        "{a}: enter a number for {b}",
                        a = row.label,
                        b = SETTINGS[index]
                    ));
                    return;
                };
                settings[key] = number;
            }
            typed.push(process);
        }
        if typed.is_empty() && !form.rows.is_empty() {
            form.error = Some("Enter the settings of at least one process".into());
            return;
        }
        let mut typed = typed.into_iter();
        let (process, other) = (typed.next(), typed.collect::<Vec<_>>());
        let (action, arguments) = match (form.editing, process) {
            (Some(id), process) => (
                "update_user_recipe",
                json!({"id":id,"details":details,"settings":process,"other_settings":other}),
            ),
            (None, Some(process)) => (
                "save_user_recipe",
                json!({"details":details,"settings":process,"other_settings":other}),
            ),
            (None, None) => {
                let mut arguments = form.source();
                arguments["details"] = details;
                ("save_user_recipe", arguments)
            }
        };
        self.send_recipe_form(action, arguments, cx);
    }

    /// Send the form's command; its reply closes the form or shows why not.
    fn send_recipe_form(&mut self, action: &str, arguments: Value, cx: &mut Context<Self>) {
        let Some(form) = self.recipe_form.as_mut() else {
            return;
        };
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                form.error = Some(error.message);
                return;
            }
        };
        let done = match form.chosen() {
            Some(material) => t!(
                "Saved in {a}",
                a = material["details"]["name"].as_str().unwrap_or_default()
            ),
            None if form.editing.is_none() => "Recipe saved in My materials".into(),
            None => "Recipe updated".into(),
        };
        let saved = form.editing.is_none();
        // Saving the artwork's settings reads them, so it is guarded like an edit.
        let guarded = form.rows.is_empty();
        let request = CommandRequest {
            command,
            expected_document_id: guarded.then(|| form.document_id.clone()),
            expected_revision: guarded.then_some(form.revision),
            discard_document_id: None,
        };
        form.error = None;
        form.pending = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(request) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let Some(form) = studio.recipe_form.as_mut().filter(|f| f.pending) else {
                    return;
                };
                form.pending = false;
                if reply.ok {
                    studio.recipe_form = None;
                    studio.message = Notice::done(done);
                    if saved && studio.material.open {
                        studio.material.user_recipe_id = reply
                            .result
                            .as_ref()
                            .and_then(|result| result["recipe"]["id"].as_u64());
                        studio.show_user_recipes(false, cx);
                    } else {
                        studio.load_user_recipes(cx);
                    }
                } else if matches!(
                    reply.code.as_deref(),
                    Some("stale_revision" | "selection_changed")
                ) {
                    form.error = Some(ARTWORK_CHANGED.into());
                } else {
                    form.error = reply.error.or_else(|| Some("Recipe not saved".into()));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Close the form when its project is no longer the open one.
    pub(super) fn retire_recipe_form(&mut self, document_id: &str) {
        if self
            .recipe_form
            .as_ref()
            .is_some_and(|form| form.document_id != document_id)
        {
            self.recipe_form = None;
            self.message = Notice::warning("Project changed; recipe not saved");
        }
    }

    /// Show the owner's recipes in the Material library list.
    pub(super) fn show_user_recipes(&mut self, favourites_only: bool, cx: &mut Context<Self>) {
        self.material.user_view = Some(favourites_only);
        self.load_user_recipes(cx);
        cx.notify();
    }

    pub(super) fn load_user_recipes(&mut self, cx: &mut Context<Self>) {
        let Some(favourites_only) = self.material.user_view.filter(|_| self.material.open) else {
            return;
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(cmd::Command::UserRecipes(cmd::UserRecipesArgs {
                        favourites_only,
                    }))
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.material.user_view != Some(favourites_only) {
                    return;
                }
                match reply.result.filter(|_| reply.ok) {
                    Some(result) => {
                        let list = |key: &str| result[key].as_array().cloned().unwrap_or_default();
                        studio.material.user_recipes = list("recipes");
                        studio.material.catalogue_favourites = list("catalogue_favourites");
                    }
                    None => {
                        studio.material.message =
                            reply.error.unwrap_or_else(|| "Recipes unavailable".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Change the library, then run `done` with the reply's result.
    fn change_recipes(
        &mut self,
        action: &str,
        arguments: Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Studio, &Value) + 'static,
    ) {
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.material.message = error.message;
                return;
            }
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(CommandRequest::from(command)) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                match reply.result.filter(|_| reply.ok) {
                    Some(result) => {
                        studio.material.message.clear();
                        done(studio, &result);
                        studio.load_user_recipes(cx);
                    }
                    None => {
                        studio.material.message =
                            reply.error.unwrap_or_else(|| "Recipes not changed".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_favourite(&mut self, recipe: Value, favourite: bool, cx: &mut Context<Self>) {
        self.change_recipes(
            "set_recipe_favourite",
            json!({"recipe":recipe,"favourite":favourite}),
            cx,
            |_, _| {},
        );
    }

    /// Star or unstar row `index` of the shown catalogue recipes.
    fn star_catalogue_recipe(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(material_id), Some(row)) =
            (self.material.material_id, self.material.recipes.get(index))
        else {
            return;
        };
        let favourite = row["favourite"] != true;
        let variant_id = row["id"].clone();
        self.change_recipes(
            "set_recipe_favourite",
            json!({"recipe":{"kind":"catalogue","material_id":material_id,"variant_id":variant_id},"favourite":favourite}),
            cx,
            move |studio, _| {
                if let Some(row) = studio
                    .material
                    .recipes
                    .iter_mut()
                    .find(|row| row["id"] == variant_id)
                {
                    row["favourite"] = json!(favourite);
                }
            },
        );
    }

    /// Apply to every object already using the recipe's process type, as a
    /// catalogue material does, then close the library.
    fn apply_saved_recipe(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.material.applying || self.material.busy {
            return;
        }
        // Like a catalogue material, only apply to the document and artwork
        // the browser was opened for.
        let Some(origin) = self
            .material
            .origin
            .clone()
            .filter(|_| self.material_origin_current())
        else {
            self.material.message =
                "Document or selection changed; close and reopen Material".into();
            return;
        };
        let request = CommandRequest {
            command: cmd::Command::ApplyUserRecipe(cmd::ApplyUserRecipeArgs {
                id,
                targets: None,
                expected_selection_epoch: None,
            }),
            expected_document_id: Some(origin.document_id),
            expected_revision: Some(origin.revision),
            discard_document_id: None,
        };
        self.material.applying = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(request) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.material.applying = false;
                studio.refresh();
                if reply.ok {
                    studio.material.close();
                    studio.message = Notice::done("Recipe applied");
                } else {
                    studio.material.message =
                        reply.error.unwrap_or_else(|| "Recipe not applied".into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn recipe_star(
        &self,
        id: String,
        starred: bool,
        cx: &mut Context<Self>,
        toggle: impl Fn(&mut Studio, &mut Context<Studio>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .px(px(4.))
            .text_size(px(15.))
            .cursor_pointer()
            .text_color(rgb(if starred {
                0xe0a100
            } else {
                palette().text_faint
            }))
            .child(if starred { "★" } else { "☆" })
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this, cx);
                cx.stop_propagation();
            }))
    }

    /// The catalogue recipe row `index` with its star.
    pub(super) fn starred_variant(
        &self,
        index: usize,
        row: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let starred = self.material.recipes[index]["favourite"] == true;
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().child(row))
            .child(self.recipe_star(
                format!("material-variant-star-{index}"),
                starred,
                cx,
                move |this, cx| this.star_catalogue_recipe(index, cx),
            ))
    }

    fn recipe_action(
        &self,
        id: String,
        label: &'static str,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Studio, &mut Window, &mut Context<Studio>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .px(px(6.))
            .py(px(2.))
            .rounded(px(4.))
            .text_size(px(11.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .child(tr_in("button", label))
            .on_click(cx.listener(move |this, _, window, cx| {
                run(this, window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// The selected recipe's settings, with Apply and Edit, in place of the
    /// catalogue material's details.
    pub(super) fn user_recipe_panel(
        &self,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let recipe = self.material.selected_user_recipe()?;
        let id = recipe["id"].as_u64()?;
        let details = &recipe["details"];
        let text = |key: &str| details[key].as_str().unwrap_or_default().to_owned();
        let mut about = vec![text("material")];
        if let Some(thickness) = details["thickness_mm"].as_f64() {
            about.push(format!("{thickness} mm"));
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text("name")),
            )
            .child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(about.join(" · ")),
            );
        for process in processes(recipe) {
            panel = panel.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .border_1()
                    .border_color(rgb(palette().divider))
                    .rounded(px(5.))
                    .child(tr(process_label(process))),
            );
        }
        let editable = recipe.clone();
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .focusable()
                .tab_stop(true)
                .focus_visible(|s| s.border_color(rgb(palette().accent)))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(7.))
                .px(px(24.))
                .py(px(10.))
                .child(tr_in("button", label))
        };
        Some(
            panel
                .when(!text("notes").is_empty(), |d| {
                    d.child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .whitespace_normal()
                            .child(text("notes")),
                    )
                })
                .when(!self.material.message.is_empty(), |d| {
                    d.child(
                        div()
                            .text_color(rgb(palette().danger))
                            .whitespace_normal()
                            .child(tr(self.material.message.clone())),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(
                            button("user-recipe-panel-apply", "Apply")
                                .bg(rgb(palette().primary))
                                .text_color(rgb(palette().on_accent))
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(!interactive, |d| d.opacity(0.5))
                                .when(interactive, |d| {
                                    d.cursor_pointer().on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.apply_saved_recipe(id, cx);
                                            cx.notify();
                                        },
                                    ))
                                }),
                        )
                        .child(
                            button("user-recipe-panel-edit", "Edit").when(interactive, |d| {
                                d.cursor_pointer().on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.open_recipe_form(Some(&editable), window, cx);
                                        cx.notify();
                                    },
                                ))
                            }),
                        ),
                ),
        )
    }

    /// The list column of "My materials" or "Favourites".
    pub(super) fn user_recipe_list(&self, interactive: bool, cx: &mut Context<Self>) -> Div {
        let favourites_only = self.material.user_view == Some(true);
        let mut list = div().flex().flex_col().gap(px(6.));
        for recipe in &self.material.user_recipes {
            let Some(id) = recipe["id"].as_u64() else {
                continue;
            };
            let starred = recipe["favourite"] == true;
            let editable = recipe.clone();
            let selected = self.material.user_recipe_id == Some(id);
            let mut row = div()
                .id(SharedString::from(format!("user-recipe-{id}")))
                .debug_selector(move || format!("user-recipe-{id}"))
                .focusable()
                .tab_stop(true)
                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                .when(interactive, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(rgb(palette().window)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.material.user_recipe_id = Some(id);
                            this.material.message.clear();
                            cx.notify();
                        }))
                })
                .px(px(10.))
                .py(px(6.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(if selected {
                    palette().success
                } else {
                    palette().divider
                }))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(
                                    recipe["details"]["name"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                ),
                        )
                        .child(self.recipe_star(
                            format!("user-recipe-star-{id}"),
                            starred,
                            cx,
                            move |this, cx| {
                                this.set_favourite(json!({"kind":"user","id":id}), !starred, cx)
                            },
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .truncate()
                        .child(recipe_subtitle(recipe)),
                );
            for process in processes(recipe).skip(1) {
                row = row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .truncate()
                        .child(tr(process_label(process))),
                );
            }
            if let Some(notes) = recipe["details"]["notes"].as_str() {
                row = row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .truncate()
                        .child(notes.to_owned()),
                );
            }
            if interactive {
                row = row.child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(self.recipe_action(
                            format!("user-recipe-apply-{id}"),
                            "Apply",
                            cx,
                            move |this, _, cx| this.apply_saved_recipe(id, cx),
                        ))
                        .child(self.recipe_action(
                            format!("user-recipe-edit-{id}"),
                            "Edit",
                            cx,
                            move |this, window, cx| {
                                this.open_recipe_form(Some(&editable), window, cx)
                            },
                        ))
                        .child(self.recipe_action(
                            format!("user-recipe-duplicate-{id}"),
                            "Duplicate",
                            cx,
                            move |this, _, cx| {
                                this.change_recipes(
                                    "duplicate_user_recipe",
                                    json!({"id":id}),
                                    cx,
                                    |_, _| {},
                                )
                            },
                        ))
                        .child(self.recipe_action(
                            format!("user-recipe-delete-{id}"),
                            "Delete",
                            cx,
                            move |this, _, cx| {
                                this.change_recipes(
                                    "delete_user_recipe",
                                    json!({"id":id}),
                                    cx,
                                    |studio, _| studio.message = Notice::done("Recipe deleted"),
                                )
                            },
                        )),
                );
            }
            list = list.child(row);
        }
        if favourites_only {
            for (index, favourite) in self.material.catalogue_favourites.iter().enumerate() {
                let (Some(material_id), variant_id) = (
                    favourite["material_id"].as_i64(),
                    favourite["variant_id"].clone(),
                ) else {
                    continue;
                };
                let starred = variant_id.as_i64();
                let name = if favourite["material"].is_null() {
                    t!("xTool material {material_id}", material_id = material_id)
                } else {
                    material_label(&favourite["material"])
                };
                list = list.child(
                    div()
                        .id(SharedString::from(format!("catalogue-favourite-{index}")))
                        .debug_selector(move || format!("catalogue-favourite-{index}"))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(rgb(palette().divider))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(name))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette().text_muted))
                                        .child(t!("xTool setting {variant_id}", variant_id = variant_id)),
                                ),
                        )
                        .child(self.recipe_star(
                            format!("catalogue-favourite-star-{index}"),
                            true,
                            cx,
                            move |this, cx| {
                                this.set_favourite(
                                    json!({"kind":"catalogue","material_id":material_id,"variant_id":variant_id}),
                                    false,
                                    cx,
                                )
                            },
                        ))
                        .when(interactive, |d| {
                            d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                this.material.user_view = None;
                                this.material_recipes(material_id, starred, cx);
                                cx.notify();
                            }))
                        }),
                );
            }
        }
        if list_is_empty(&self.material, favourites_only) {
            list = list.child(
                div()
                    .id("user-recipes-empty")
                    .debug_selector(|| "user-recipes-empty".into())
                    .p(px(16.))
                    .text_color(rgb(palette().text_muted))
                    .whitespace_normal()
                    .child(tr(if favourites_only {
                        "No favourites yet. Star a recipe to list it here."
                    } else {
                        "No saved recipes yet. Choose Add Material, or select artwork and choose Save as material in the settings panel."
                    })),
            );
        }
        list
    }

    pub(super) fn recipe_form_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let form = self.recipe_form.as_ref().unwrap();
        let mut fields = div().flex().flex_col().gap(px(8.));
        // A saved material keeps its own name, thickness and notes.
        let shown = if form.into.is_some() { 0 } else { FIELDS.len() };
        for (index, label) in FIELDS.into_iter().enumerate().take(shown) {
            let label = if index == 1 && !form.rows.is_empty() {
                "Material (optional)"
            } else {
                label
            };
            fields = fields.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_color(rgb(palette().text_muted)).child(tr(label)))
                    .child(
                        div()
                            .debug_selector(move || format!("recipe-field-{index}"))
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(Input::new(&form.inputs[index])),
                    ),
            );
        }
        if !form.rows.is_empty() {
            let cell = || div().w(px(82.));
            let mut header = div()
                .flex()
                .gap(px(8.))
                .text_color(rgb(palette().text_muted))
                .child(div().w(px(56.)));
            for label in SETTINGS {
                header = header.child(cell().child(tr(label)));
            }
            fields = fields.child(header);
            for row in &form.rows {
                let mut line = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(56.)).child(tr(row.label)));
                let key = row.process["operation"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                for (index, input) in row.inputs.iter().enumerate() {
                    let id = format!("recipe-{key}-{index}");
                    line = line.child(
                        cell()
                            .debug_selector(move || id)
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(Input::new(input)),
                    );
                }
                fields = fields.child(line);
            }
            fields = fields.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette().text_muted))
                    .child(tr(
                        "Leave a line empty when the material isn't used that way.",
                    )),
            );
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(14.))
                .py(px(5.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .child(tr(label))
        };
        let moving = MovingWindow::new("recipe-form");
        let panel = div()
            .w(px(470.))
            .p(px(18.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(12.))
            .id("recipe-form")
            .track_focus(&form.focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(14.))
                    .child(tr(if form.editing.is_some() {
                        "Edit recipe"
                    } else if !form.rows.is_empty() {
                        "Add material"
                    } else {
                        "Save as material"
                    }))
                    .map(|title| moving.title(18., title)),
            )
            .when(form.rows.is_empty(), |panel| {
                panel.child(self.recipe_destination(form, cx))
            })
            .child(fields)
            .when_some(form.error.clone(), |panel, error| {
                panel.child(div().text_color(rgb(palette().danger)).child(tr(error)))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("recipe-form-cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.recipe_form = None;
                            cx.notify();
                        },
                    )))
                    .child(if form.pending {
                        button("recipe-form-save", "Saving…").opacity(0.5)
                    } else {
                        button("recipe-form-save", "Save").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.submit_recipe_form(cx);
                                cx.notify();
                            },
                        ))
                    }),
            );
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .id("recipe-form-backdrop")
            .capture_action::<InputEscape>(cx.listener(|this, _, _, cx| {
                this.recipe_form = None;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.recipe_form = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(moving.window(panel))
    }
}

fn list_is_empty(material: &MaterialUi, favourites_only: bool) -> bool {
    material.user_recipes.is_empty()
        && (!favourites_only || material.catalogue_favourites.is_empty())
}
