//! Layers without objects: made, prepared, drawn on and removed, and no work
//! for the job.
use lasercraft::{
    Controller, automation::run_action, clipboard::PastePlacement, composition::SelectionTarget,
    tool::Tool,
};
use serde_json::{Value, json};

fn act(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments).unwrap()
}
fn refused(c: &mut Controller, action: &str, arguments: Value) -> String {
    run_action(c, action, arguments).unwrap_err().message
}
/// A rectangle drawn on a layer, and its id.
fn draw(c: &mut Controller, layer: u8) -> u64 {
    c.on_layer(Some(layer), |c| c.add_rectangle(20., 20., 10., 10.))
        .unwrap()
}
fn layers(c: &Controller) -> Vec<(u8, usize)> {
    (c.document().cut_list().iter())
        .map(|row| (row.layer, row.objects))
        .collect()
}

#[test]
fn an_empty_layer_is_prepared_drawn_on_and_kept_until_removed() {
    let mut c = Controller::new();
    let made = act(&mut c, "add_layer", json!({"name":"Outline"}));
    assert_eq!(made["layer"], 1);
    assert_eq!(act(&mut c, "add_layer", json!({}))["layer"], 2);
    act(&mut c, "add_layer", json!({"layer":7}));
    assert!(refused(&mut c, "add_layer", json!({"layer":7})).contains("in use"));
    assert_eq!(layers(&c), [(1, 0), (2, 0), (7, 0)]);
    assert_eq!(c.document().layer_title(1), "Outline");

    act(
        &mut c,
        "set_layer",
        json!({"layer":2,"operation":"cut","cut":{"power_percent":60}}),
    );
    act(
        &mut c,
        "add_layer_operation",
        json!({"layer":7,"operation":"cut"}),
    );
    act(&mut c, "set_tool", json!({"layer":1,"tool":"fine_blade"}));
    let saved = c.json().unwrap();
    c.load_json(&saved).unwrap();
    assert_eq!(c.json().unwrap(), saved);

    let id = draw(&mut c, 2);
    let drawn = &c.document().processing_settings[0];
    assert_eq!((drawn.layer, drawn.follow_layer), (2, true));
    assert_eq!(drawn.cut.settings.power_percent, 60.);
    // The others are no work, no stop and no question about the blade's mat.
    let plan = c.document().work_plan();
    assert_eq!((plan.lines.len(), plan.steps.len()), (1, 1));
    assert_eq!(c.document().sole_tool(), Some(Tool::Laser));
    assert!(!c.document().laser_over_mat());

    // It stays when its object moves away or goes, and then can be removed.
    let targets = json!([{"kind":"shape","id":id}]);
    act(
        &mut c,
        "set_targets_layer",
        json!({"targets":targets,"layer":7}),
    );
    assert_eq!(layers(&c), [(1, 0), (2, 0), (7, 1)]);
    let text = refused(&mut c, "remove_layer", json!({"layer":7}));
    assert!(text.contains("Only an empty layer"), "{text}");
    act(&mut c, "delete_targets", json!({"targets":targets}));
    assert_eq!(layers(&c), [(1, 0), (2, 0), (7, 0)]);
    act(&mut c, "remove_layer", json!({"layer":2}));
    assert_eq!(layers(&c), [(1, 0), (7, 0)]);
    act(&mut c, "undo", json!({}));
    assert_eq!(layers(&c), [(1, 0), (2, 0), (7, 0)]);
    refused(&mut c, "remove_layer", json!({"layer":3}));
}

/// An older project opens as it was: no layer comes or goes.
#[test]
fn an_older_project_opens_unchanged() {
    let mut c = Controller::new();
    c.add_rectangle(20., 20., 10., 10.).unwrap();
    let plain = c.json().unwrap();
    assert!(c.document().layers.is_empty());
    c.load_json(&plain).unwrap();
    assert_eq!(c.json().unwrap(), plain);
}

/// Copying objects to another project does not bring the empty layers along.
#[test]
fn a_copy_leaves_empty_layers_behind() {
    let mut c = Controller::new();
    act(&mut c, "add_layer", json!({"layer":4}));
    act(&mut c, "add_layer", json!({"layer":5}));
    let id = draw(&mut c, 5);
    let copy = c.copy_fragment(&[SelectionTarget::Shape { id }]).unwrap();
    act(&mut c, "remove_layer", json!({"layer":4}));
    let guard = c.clipboard_guard().unwrap();
    c.paste_fragment(&copy, PastePlacement::Ordinary, &guard)
        .unwrap();
    assert_eq!(layers(&c), [(5, 2)]);
}
