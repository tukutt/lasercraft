//! The order of the objects inside a line of the run order: what is listed is
//! what the job does, planned or by hand, and it stays with the design.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, check_lines,
        prepare_ordinary_planar_job,
    },
    layer_operations::source_id,
    model::Document,
    run_order::RunOrderMode,
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn act(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments).unwrap()
}
fn refused(c: &mut Controller, action: &str, arguments: Value) -> String {
    run_action(c, action, arguments).unwrap_err().message
}
/// The objects as the whole job does them, repeats left out.
fn done(d: &Document) -> Vec<u64> {
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    let job = prepare_ordinary_planar_job(d, context).unwrap();
    let mut ids: Vec<u64> = (job.motion_line_metadata.iter())
        .map(|line| source_id(line.object_id))
        .collect();
    ids.dedup();
    ids
}
fn listed(d: &Document) -> Vec<Vec<u64>> {
    check_lines(d)
        .into_iter()
        .map(|check| {
            assert_eq!(check.problem, None);
            check.objects
        })
        .collect()
}
/// The lists are the job, in every line.
fn agree(d: &Document) -> Vec<Vec<u64>> {
    let lists = listed(d);
    let mut all = lists.concat();
    all.dedup();
    assert_eq!(all, done(d));
    lists
}
fn targets(id: u64) -> Value {
    json!([{"kind":"shape","id":id}])
}
/// Squares 1 to `count`, spread over the bed.
fn squares(count: usize) -> Controller {
    let mut c = Controller::new();
    for index in 0..count {
        let (x, y) = ((index * 5) % 7, (index * 3) % 5);
        c.add_rectangle(10. + 40. * x as f64, 10. + 40. * y as f64, 10., 10.)
            .unwrap();
    }
    c
}

#[test]
fn what_is_listed_is_what_the_job_does() {
    let mut seed = 5u32;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    for _ in 0..5 {
        let mut c = squares(9);
        for id in 1..=9 {
            let layer = 1 + pick(3);
            act(
                &mut c,
                "set_targets_layer",
                json!({"targets":targets(id),"layer":layer}),
            );
        }
        let used: Vec<u8> = c
            .document()
            .layers
            .iter()
            .map(|entry| entry.layer)
            .collect();
        for layer in used {
            let operation = ["score", "fill", "cut"][pick(3)];
            act(
                &mut c,
                "set_layer",
                json!({"layer":layer,"operation":operation,"fill":{"density_lines_per_cm":10}}),
            );
            if pick(2) == 0 {
                act(
                    &mut c,
                    "add_layer_operation",
                    json!({"layer":layer,"operation":"cut"}),
                );
            }
        }
        agree(c.document());
        for _ in 0..4 {
            let lists = listed(c.document());
            let line = pick(lists.len());
            let list = &lists[line];
            let (from, to) = (pick(list.len()), pick(list.len()));
            let mut wanted = list.clone();
            let object = wanted.remove(from);
            wanted.insert(to, object);
            act(
                &mut c,
                "move_run_order_line",
                json!({"line":line + 1,"object":object,"to":to + 1}),
            );
            let now = agree(c.document());
            assert_eq!(now[line], wanted);
            // Only that line is by hand; the lines stay automatic.
            for (index, list) in lists.iter().enumerate() {
                assert!(index == line || now[index] == *list);
            }
            assert_eq!(c.document().run_order_mode(), RunOrderMode::Automatic);
        }
        // Back to automatic, line by line.
        for line in 1..=listed(c.document()).len() {
            act(
                &mut c,
                "set_run_order",
                json!({"mode":"automatic","line":line}),
            );
        }
        assert!(c.document().object_orders.is_empty());
        agree(c.document());
    }
}

#[test]
fn the_order_follows_edits_and_is_saved_and_undone() {
    let mut c = squares(4);
    act(&mut c, "set_layer", json!({"layer":1,"operation":"cut"}));
    let plain = c.json().unwrap();
    assert!(!String::from_utf8_lossy(&plain).contains("object_orders"));
    let start = agree(c.document())[0].clone();
    let last = start[3];
    act(
        &mut c,
        "move_run_order_line",
        json!({"line":1,"object":last,"to":1}),
    );
    let order = [last, start[0], start[1], start[2]];
    assert_eq!(agree(c.document())[0], order);
    act(&mut c, "undo", json!({}));
    assert_eq!(c.json().unwrap(), plain);
    act(&mut c, "redo", json!({}));
    let saved = c.json().unwrap();
    c.load_json(&saved).unwrap();
    assert_eq!(agree(c.document())[0], order);

    // A new object goes to the end, a deleted one leaves.
    let new = c.add_rectangle(200., 200., 10., 10.).unwrap();
    act(
        &mut c,
        "set_targets_layer",
        json!({"targets":targets(new),"layer":1}),
    );
    act(
        &mut c,
        "delete_targets",
        json!({"targets":targets(order[1])}),
    );
    assert_eq!(agree(c.document())[0], [order[0], order[2], order[3], new]);
    // Switched off it keeps its place, grouped they all do.
    act(
        &mut c,
        "set_targets_output",
        json!({"targets":targets(order[2]),"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":false}),
    );
    assert_eq!(agree(c.document())[0], [order[0], order[3], new]);
    act(
        &mut c,
        "set_targets_output",
        json!({"targets":targets(order[2]),"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":true}),
    );
    let pair = json!([{"kind":"shape","id":order[0]},{"kind":"shape","id":new}]);
    act(&mut c, "group_targets", json!({"targets":pair}));
    let kept = [order[0], order[2], order[3], new];
    assert_eq!(agree(c.document())[0], kept);
    // Its own operation takes an object out of the line, and no other.
    act(
        &mut c,
        "select_targets",
        json!({"targets":targets(order[3]),"change":"replace"}),
    );
    let epoch = c.vector_state().selection_epoch;
    act(
        &mut c,
        "set_targets_vector_operation",
        json!({"targets":targets(order[3]),"operation":"score","expected_selection_epoch":epoch}),
    );
    let lists = agree(c.document());
    assert_eq!(lists.len(), 2);
    assert!(lists.contains(&vec![order[0], order[2], new]));
    act(&mut c, "undo", json!({}));
    // The whole line turned into another operation keeps its order.
    act(&mut c, "set_layer", json!({"layer":1,"operation":"score"}));
    assert_eq!(agree(c.document())[0], kept);
}

/// A project that keeps the order of an older version has the same job until a
/// person moves something; then its lines stay as they were.
#[test]
fn an_older_project_changes_only_when_something_is_moved() {
    let mut c = squares(4);
    for id in [3, 4] {
        act(
            &mut c,
            "set_targets_layer",
            json!({"targets":targets(id),"layer":2}),
        );
    }
    act(&mut c, "set_layer", json!({"layer":1,"operation":"cut"}));
    act(&mut c, "set_layer", json!({"layer":2,"operation":"score"}));
    let mut older = c.document().clone();
    older.run_order = None;
    c.load_json(&serde_json::to_vec(&older).unwrap()).unwrap();
    assert_eq!(c.document().run_order_mode(), RunOrderMode::Earlier);
    let lists = agree(c.document());
    act(
        &mut c,
        "move_run_order_line",
        json!({"line":1,"object":lists[0][1],"to":1}),
    );
    assert_eq!(c.document().run_order_mode(), RunOrderMode::Manual);
    assert_eq!(
        agree(c.document()),
        [vec![lists[0][1], lists[0][0]], lists[1].clone()]
    );
}

/// Inner cuts first, across layers and for blades: the job does what is listed.
/// A project in an order of its own keeps its job, and the button puts it right.
#[test]
fn inner_cuts_go_first_across_layers_and_for_blades() {
    for tool in ["laser", "fine_blade", "cutting_blade"] {
        let mut c = Controller::new();
        let outline = c.add_rectangle(20., 20., 60., 60.).unwrap();
        let apart = c.add_rectangle(120., 20., 20., 20.).unwrap();
        let hole = c.add_rectangle(40., 40., 10., 10.).unwrap();
        act(&mut c, "set_layer", json!({"layer":1,"operation":"cut"}));
        if tool != "laser" {
            act(&mut c, "set_tool", json!({"layer":1,"tool":tool}));
            assert_eq!(agree(c.document()), [[hole, outline, apart]]);
        }
        act(
            &mut c,
            "set_targets_layer",
            json!({"targets":targets(hole),"layer":2}),
        );
        assert_eq!(done(c.document())[0], hole, "{tool}");
        let order = act(&mut c, "run_order", json!({}));
        let first = &order["lines"][0];
        assert_eq!(
            (&first["reason"], &first["inside"]),
            (&json!("inner_cut"), &json!(1))
        );

        // By hand, the outline first: said, and not changed.
        act(
            &mut c,
            "move_run_order_line",
            json!({"line":2,"object":null,"to":1}),
        );
        let by_hand = agree(c.document());
        assert_eq!(by_hand[1], [hole]);
        let order = act(&mut c, "run_order", json!({}));
        let late = json!([{"object":hole,"around":outline,"line":1,"both":false}]);
        assert_eq!(order["lines"][1]["late"], late);
        act(&mut c, "set_run_order", json!({"mode":"inner_cuts_first"}));
        assert_eq!(done(c.document())[0], hole);
        assert_eq!(c.document().run_order_mode(), RunOrderMode::Manual);
        act(&mut c, "undo", json!({}));
        assert_eq!(agree(c.document()), by_hand);
    }
    // A blade's project ordered before blades looked at what is inside.
    let mut c = Controller::new();
    let outline = c.add_rectangle(20., 20., 60., 60.).unwrap();
    let hole = c.add_rectangle(40., 40., 10., 10.).unwrap();
    act(&mut c, "set_tool", json!({"layer":1,"tool":"fine_blade"}));
    let mut older = c.document().clone();
    older.run_order = None;
    c.load_json(&serde_json::to_vec(&older).unwrap()).unwrap();
    assert_eq!(agree(c.document()), [[outline, hole]]);
    let order = act(&mut c, "run_order", json!({"line":1}));
    assert_eq!(order["objects"]["cut_loose"], hole);
    act(&mut c, "set_run_order", json!({"mode":"inner_cuts_first"}));
    assert_eq!(agree(c.document()), [[hole, outline]]);
    refused(
        &mut c,
        "set_run_order",
        json!({"mode":"inner_cuts_first","line":1}),
    );
}

#[test]
fn what_an_order_cannot_do_is_said() {
    let mut c = Controller::new();
    let outer = c.add_rectangle(20., 20., 60., 60.).unwrap();
    let inner = c.add_rectangle(40., 40., 10., 10.).unwrap();
    act(&mut c, "set_layer", json!({"layer":1,"operation":"cut"}));
    // The planner cuts the inner one first; by hand it may come loose.
    let order = act(&mut c, "run_order", json!({"line":1}))["objects"].clone();
    assert_eq!(order["order"][0]["id"], inner);
    assert_eq!(order["cut_loose"], Value::Null);
    act(
        &mut c,
        "move_run_order_line",
        json!({"line":1,"object":outer,"to":1}),
    );
    assert_eq!(agree(c.document())[0], [outer, inner]);
    let order = act(&mut c, "run_order", json!({"line":1}));
    assert_eq!(order["objects"]["cut_loose"], inner);
    assert_eq!(order["lines"][0]["objects_by_hand"], true);

    for arguments in [
        json!({"line":1,"object":99,"to":1}),
        json!({"line":1,"object":outer,"to":3}),
        json!({"line":2,"object":outer,"to":1}),
    ] {
        refused(&mut c, "move_run_order_line", arguments);
    }
    // The pen and the blades take the order too; a print is one picture.
    for tool in ["pen", "fine_blade", "cutting_blade"] {
        act(&mut c, "set_tool", json!({"layer":1,"tool":tool}));
        let lists = listed(c.document());
        assert_eq!(lists[0].len(), 2, "{tool}");
        act(
            &mut c,
            "move_run_order_line",
            json!({"line":1,"object":lists[0][1],"to":1}),
        );
        assert_eq!(
            listed(c.document())[0],
            [lists[0][1], lists[0][0]],
            "{tool}"
        );
    }
    act(&mut c, "set_tool", json!({"layer":1,"tool":"inkjet"}));
    let text = refused(
        &mut c,
        "move_run_order_line",
        json!({"line":1,"object":outer,"to":1}),
    );
    assert!(text.contains("one picture"), "{text}");
}
