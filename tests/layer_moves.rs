//! Moving objects to a colour that is not in use yet, and updating a layer
//! with several operations from its material.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job},
    material_context::VectorOperation::{self, Cut, Fill, Score},
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn run(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments.clone())
        .unwrap_or_else(|e| panic!("{action} {arguments}: {}", e.message))
}
fn shapes(ids: &[u64]) -> Value {
    (ids.iter())
        .map(|id| json!({"kind":"shape","id":id}))
        .collect()
}
fn square(c: &mut Controller, x: f64) -> u64 {
    let square = json!({"x":x,"y":20,"width":10,"height":10});
    run(c, "add_rectangle", square)["id"].as_u64().unwrap()
}
fn recolour(c: &mut Controller, ids: &[u64], layer: u8) -> Result<(), String> {
    run(
        c,
        "select_targets",
        json!({"targets":shapes(ids),"change":"replace"}),
    );
    let before = c.document().clone();
    let epoch = c.vector_state().selection_epoch;
    let result = run_action(
        c,
        "set_targets_layer",
        json!({"targets":shapes(ids),"layer":layer,"expected_selection_epoch":epoch}),
    );
    if result.is_err() {
        assert_eq!(c.document(), &before, "a refusal changes nothing");
    }
    result.map(|_| ()).map_err(|e| e.message)
}
/// Each operation of a layer: what it does, its power and whether it runs.
fn list(c: &Controller, layer: u8) -> Vec<(VectorOperation, f64, bool)> {
    let entry = c.document().layer(layer).expect("the layer is in use");
    std::iter::once((&entry.settings, entry.first_output))
        .chain(entry.more.iter().map(|o| (&o.settings, o.output)))
        .map(|(settings, output)| {
            let power = match settings.active_operation {
                Fill => settings.fill.settings.power_percent,
                Cut => settings.cut.settings.power_percent,
                _ => settings.score.settings.power_percent,
            };
            (settings.active_operation, power, output)
        })
        .collect()
}
fn gcode(c: &Controller) -> String {
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    prepare_ordinary_planar_job(c.document(), context)
        .unwrap()
        .gcode
}
/// Engrave at 20 % then Cut at 90 % on `layer`.
fn engrave_and_cut(c: &mut Controller, layer: u8) {
    run(
        c,
        "set_layer",
        json!({"layer":layer,"operation":"fill","fill":{"power_percent":20}}),
    );
    run(
        c,
        "add_layer_operation",
        json!({"layer":layer,"operation":"cut"}),
    );
    run(
        c,
        "set_layer",
        json!({"layer":layer,"number":2,"cut":{"power_percent":90}}),
    );
}

#[test]
fn a_new_colour_takes_the_whole_list_and_the_output_switch() {
    let mut c = Controller::new();
    let ids = [square(&mut c, 20.), square(&mut c, 40.)];
    engrave_and_cut(&mut c, 1);
    let before = (list(&c, 1), gcode(&c));
    assert_eq!(before.0, [(Fill, 20., true), (Cut, 90., true)]);

    // The whole layer, then one object of it.
    recolour(&mut c, &ids, 3).unwrap();
    assert_eq!((list(&c, 3), gcode(&c)), before);
    // The layer they leave stays as it was, and is no work.
    assert_eq!(list(&c, 1), before.0);
    recolour(&mut c, &ids[1..], 5).unwrap();
    assert_eq!((list(&c, 5), list(&c, 3)), (before.0.clone(), before.0));
    assert!(c.undo());
    assert!(c.document().layer(5).is_none());

    // Operation 1 off, then the whole layer off.
    run(
        &mut c,
        "set_layer",
        json!({"layer":3,"number":1,"output":false}),
    );
    recolour(&mut c, &ids, 6).unwrap();
    assert_eq!(list(&c, 6), [(Fill, 20., false), (Cut, 90., true)]);
    run(&mut c, "set_layer", json!({"layer":6,"output":false}));
    recolour(&mut c, &ids[..1], 7).unwrap();
    assert!(!c.document().layer_output(7));
    assert!(!c.document().layer_output(6));
}

#[test]
fn an_object_with_its_own_settings_gains_no_operation() {
    let mut c = Controller::new();
    let ids = [square(&mut c, 20.), square(&mut c, 40.)];
    engrave_and_cut(&mut c, 1);
    run(
        &mut c,
        "select_targets",
        json!({"targets":shapes(&ids[1..]),"change":"replace"}),
    );
    let epoch = c.vector_state().selection_epoch;
    run(
        &mut c,
        "patch_targets_fill_settings",
        json!({"targets":shapes(&ids[1..]),"patch":{"power_percent":35},
            "expected_selection_epoch":epoch}),
    );
    assert!(!c.document().vector_assignment(ids[1]).unwrap().follow_layer);
    let before = gcode(&c);
    // With the others it keeps its settings; alone it is a layer of its own.
    recolour(&mut c, &ids, 3).unwrap();
    assert_eq!(gcode(&c), before);
    assert!(!c.document().vector_assignment(ids[1]).unwrap().follow_layer);
    recolour(&mut c, &ids[1..], 4).unwrap();
    assert_eq!(list(&c, 4), [(Fill, 35., true)]);
}

#[test]
fn objects_of_several_layers_are_refused_only_where_something_would_be_lost() {
    let mut c = Controller::new();
    let ids = [20., 40., 60.].map(|x| square(&mut c, x));
    recolour(&mut c, &ids[1..2], 2).unwrap();
    recolour(&mut c, &ids[2..], 3).unwrap();
    run(
        &mut c,
        "set_layer",
        json!({"layer":2,"operation":"cut","cut":{"power_percent":70}}),
    );
    // One operation each: they take the first one's settings, as ever.
    recolour(&mut c, &ids[..2], 8).unwrap();
    assert_eq!(list(&c, 8).len(), 1);
    assert!(c.undo());

    let refusal = "These objects come from layers with different tools, mat settings, operations or Output. \
                   Move them to the new colour one layer at a time.";
    engrave_and_cut(&mut c, 1);
    assert_eq!(recolour(&mut c, &ids[..2], 8).unwrap_err(), refusal);
    assert_eq!(recolour(&mut c, &ids, 8).unwrap_err(), refusal);
    // A colour in use stays as it was: they take its settings.
    recolour(&mut c, &ids[..2], 3).unwrap();
    assert_eq!(list(&c, 3).len(), 1);
    assert!(c.undo());

    // The same list on both is no loss.
    recolour(&mut c, &ids[..1], 9).unwrap();
    let again = square(&mut c, 80.);
    recolour(&mut c, &[again], 9).unwrap();
    recolour(&mut c, &[again], 10).unwrap();
    recolour(&mut c, &[ids[0], again], 11).unwrap();
    assert_eq!(list(&c, 11), [(Fill, 20., true), (Cut, 90., true)]);

    // Output on one of them only.
    run(&mut c, "set_layer", json!({"layer":2,"output":false}));
    assert_eq!(recolour(&mut c, &ids[1..], 12).unwrap_err(), refusal);
    run(&mut c, "set_layer", json!({"layer":3,"output":false}));
    recolour(&mut c, &ids[1..], 12).unwrap();
    assert!(!c.document().layer_output(12));
}

/// A saved default is what the owner wants on that colour, list included, but
/// it never puts artwork that was switched off in the job.
#[test]
fn a_saved_colour_default_still_applies_and_keeps_output_off() {
    let mut c = Controller::new();
    square(&mut c, 20.);
    engrave_and_cut(&mut c, 1);
    run(&mut c, "save_layer_default", json!({"layer":1}));
    let mut other = c.application_peer();
    let ids = [square(&mut other, 20.), square(&mut other, 40.)];
    recolour(&mut other, &ids[..1], 2).unwrap();
    recolour(&mut other, &ids[1..], 3).unwrap();
    run(&mut other, "set_layer", json!({"layer":2,"output":false}));
    // The default is for a colour that is not listed.
    other.remove_layer(1).unwrap();
    assert!(recolour(&mut other, &ids, 1).is_err(), "Output differs");
    recolour(&mut other, &ids[..1], 1).unwrap();
    assert_eq!(list(&other, 1), [(Fill, 20., true), (Cut, 90., true)]);
    assert!(!other.document().layer_output(1));
}

fn material(powers: [f64; 3]) -> Value {
    let line = |operation: &str, power: f64| json!({"operation":operation,"settings":{"power_percent":power,"speed_mm_s":10,"passes":1}});
    let mut fill = json!(lasercraft::material_context::FillSettings::default());
    fill["power_percent"] = json!(powers[1]);
    json!({"details":{"name":"Clean","material":"Birch"},
        "settings":line("score", powers[0]),
        "other_settings":[{"operation":"fill","settings":fill}, line("cut", powers[2])]})
}
fn save(c: &mut Controller, id: Option<u64>, powers: [f64; 3]) {
    let mut arguments = material(powers);
    match id {
        Some(id) => {
            arguments["id"] = json!(id);
            run(c, "update_user_recipe", arguments);
        }
        None => {
            run(c, "save_user_recipe", arguments);
        }
    }
}
/// Engrave, Cut and Score, all as the material gives them.
fn linked() -> Controller {
    let mut c = Controller::new();
    square(&mut c, 20.);
    save(&mut c, None, [10., 20., 90.]);
    run(&mut c, "set_layer", json!({"layer":1,"operation":"fill"}));
    run(&mut c, "apply_user_recipe", json!({"id":1}));
    for operation in ["cut", "score"] {
        run(
            &mut c,
            "add_layer_operation",
            json!({"layer":1,"operation":operation}),
        );
    }
    assert_eq!(
        list(&c, 1),
        [(Fill, 20., true), (Cut, 90., true), (Score, 10., true)]
    );
    c
}

#[test]
fn updating_from_the_material_reaches_every_operation() {
    let mut c = linked();
    // Tabs belong to the design, so they don't count as a change.
    run(
        &mut c,
        "set_layer",
        json!({"layer":1,"number":2,"cut":{"tabs_enabled":true}}),
    );
    save(&mut c, Some(1), [11., 22., 99.]);
    let reply = run(&mut c, "update_layer_material", json!({"layer":1}));
    assert_eq!(reply["kept_operations"], json!([]));
    assert_eq!(
        list(&c, 1),
        [(Fill, 22., true), (Cut, 99., true), (Score, 11., true)]
    );
    let tabs = c.document().layers[0].more[0].settings.cut.settings;
    assert!(tabs.cut_options.tabs_enabled);
    let row = &run(&mut c, "list_layers", json!({}))["layers"][0]["material"];
    assert_eq!(row["changed"], json!([]));
    assert!(row.get("changed_operations").is_none());
    assert_eq!(row["state"], "same");
    assert!(c.undo());
    assert_eq!(list(&c, 1)[1], (Cut, 90., true));
}

#[test]
fn operations_changed_by_hand_are_left_and_named() {
    let mut c = linked();
    run(
        &mut c,
        "set_layer",
        json!({"layer":1,"number":2,"cut":{"power_percent":55}}),
    );
    save(&mut c, Some(1), [11., 22., 99.]);
    let reply = run(&mut c, "update_layer_material", json!({"layer":1}));
    assert_eq!(reply["kept_operations"], json!([2]));
    assert_eq!(
        list(&c, 1),
        [(Fill, 22., true), (Cut, 55., true), (Score, 11., true)]
    );
    let row = &run(&mut c, "list_layers", json!({}))["layers"][0]["material"];
    assert_eq!(row["changed_operations"][0]["number"], 2);
    assert_eq!(
        row["changed_operations"][0]["changed"][0]["setting"],
        "power_percent"
    );

    // The first operation follows the same rule, and it is kept when it was
    // changed although the others are updated.
    let mut c = linked();
    run(
        &mut c,
        "set_layer",
        json!({"layer":1,"fill":{"power_percent":33}}),
    );
    save(&mut c, Some(1), [11., 22., 99.]);
    let reply = run(&mut c, "update_layer_material", json!({"layer":1}));
    assert_eq!(reply["kept_operations"], json!([1]));
    assert_eq!(
        list(&c, 1),
        [(Fill, 33., true), (Cut, 99., true), (Score, 11., true)]
    );

    // With nothing left to update it says so.
    for (number, operation) in [(2, "cut"), (3, "score")] {
        run(
            &mut c,
            "set_layer",
            json!({"layer":1,"number":number,operation:{"power_percent":44}}),
        );
    }
    save(&mut c, Some(1), [12., 24., 96.]);
    let before = c.document().clone();
    let refused = run_action(&mut c, "update_layer_material", json!({"layer":1})).unwrap_err();
    assert!(
        refused.message.contains("changed by hand"),
        "{}",
        refused.message
    );
    assert_eq!(c.document(), &before);

    // A layer with one operation takes the material's settings again.
    for number in [3, 2] {
        run(
            &mut c,
            "remove_layer_operation",
            json!({"layer":1,"number":number}),
        );
    }
    run(&mut c, "update_layer_material", json!({"layer":1}));
    assert_eq!(list(&c, 1), [(Fill, 24., true)]);
}

/// The first operation has nothing from the material, the second one does.
#[test]
fn a_material_without_the_first_operation_still_updates_the_others() {
    let mut c = linked();
    let mut only_cut = material([1., 1., 80.]);
    only_cut["settings"] = only_cut["other_settings"][1].clone();
    only_cut["other_settings"] = json!([]);
    only_cut["id"] = json!(1);
    run(&mut c, "update_user_recipe", only_cut);
    let row = &run(&mut c, "list_layers", json!({}))["layers"][0]["material"];
    assert_eq!(row["state"], "changed");
    run(&mut c, "update_layer_material", json!({"layer":1}));
    assert_eq!(
        list(&c, 1),
        [(Fill, 20., true), (Cut, 80., true), (Score, 10., true)]
    );
}

#[test]
fn a_new_colour_keeps_the_link_of_the_whole_list() {
    let mut c = linked();
    let id = c.document().shapes[0].id();
    recolour(&mut c, &[id], 4).unwrap();
    save(&mut c, Some(1), [11., 22., 99.]);
    run(&mut c, "update_layer_material", json!({"layer":4}));
    assert_eq!(
        list(&c, 4),
        [(Fill, 22., true), (Cut, 99., true), (Score, 11., true)]
    );
}

/// Nothing of an object with its own settings is lost beside the list of
/// another layer, so only the followers' layers have to agree.
#[test]
fn an_object_with_its_own_settings_joins_a_list_from_another_layer() {
    let mut c = Controller::new();
    let ids = [square(&mut c, 20.), square(&mut c, 40.)];
    recolour(&mut c, &ids[1..], 2).unwrap();
    engrave_and_cut(&mut c, 1);
    square(&mut c, 60.);
    recolour(&mut c, &[ids[1] + 1], 2).unwrap();
    run(
        &mut c,
        "patch_targets_process_settings",
        json!({"targets":shapes(&ids[1..]),"mode":"score","patch":{"power_percent":35}}),
    );
    assert!(!c.document().vector_assignment(ids[1]).unwrap().follow_layer);
    recolour(&mut c, &ids, 3).unwrap();
    assert_eq!(list(&c, 3), [(Fill, 20., true), (Cut, 90., true)]);
    let own = c.document().vector_assignment(ids[1]).unwrap();
    assert!(!own.follow_layer);
    assert_eq!(own.score.settings.power_percent, 35.);
}

/// Info never reaches the laser: mixed with a layer that does, either the
/// note would burn or the cut would be lost.
#[test]
fn notes_and_artwork_are_not_mixed_on_a_new_colour() {
    let mut c = Controller::new();
    let ids = [square(&mut c, 20.), square(&mut c, 40.)];
    recolour(&mut c, &ids[1..], 2).unwrap();
    run(&mut c, "set_layer", json!({"layer":2,"operation":"info"}));
    let refused = recolour(&mut c, &ids, 3).unwrap_err();
    assert!(refused.contains("one layer at a time"), "{refused}");
    recolour(&mut c, &ids[1..], 3).unwrap();
    assert_eq!(list(&c, 3)[0].0, VectorOperation::Info);
}
