//! Warping shapes and images through the shared commands, into the job.
use lasercraft::{
    Controller,
    automation::run_action,
    clipboard::PastePlacement,
    composition::SelectionTarget,
    model::Shape,
    prepared_processing::{PreparedItem, compile_prepared_document},
    score::PlanarTranslation,
    shape_warp::ShapeWarp,
};
use serde_json::{Value, json};

fn run(c: &mut Controller, action: &str, arguments: Value) -> Result<Value, String> {
    run_action(c, action, arguments).map_err(|error| error.message)
}

/// Squares 1 and 2, 20 mm wide and grouped, and a 3 mm deep warp of both.
fn warped_group() -> (Controller, Value) {
    let mut c = Controller::new();
    for x in [20, 60] {
        let square = json!({"x":x,"y":40,"width":20,"height":20});
        run(&mut c, "add_rectangle", square).unwrap();
    }
    let both = json!([{"kind":"shape","id":1},{"kind":"shape","id":2}]);
    run(&mut c, "group_targets", json!({"targets":both})).unwrap();
    let group = json!([{"kind":"group","id":1}]);
    let result = run(
        &mut c,
        "warp_targets",
        json!({"targets":group,"warp":{"kind":"bend","style":"arch","value":30}}),
    )
    .unwrap();
    assert_eq!(result["ids"], json!([1, 2]));
    (c, group)
}

fn near(a: (f64, f64, f64, f64), b: [f64; 4]) -> bool {
    [a.0 - b[0], a.1 - b[1], a.2 - b[2], a.3 - b[3]]
        .iter()
        .all(|d| d.abs() < 1e-3)
}

#[test]
fn the_job_follows_a_warped_group_and_release_and_undo_bring_it_back() {
    let (mut c, group) = warped_group();
    let warped = c.document().clone();
    let prepared =
        compile_prepared_document(c.document(), PlanarTranslation::document_coordinates()).unwrap();
    let tops: Vec<f64> = (prepared.items.iter())
        .map(|item| match item {
            PreparedItem::Vector(item) => (item.contours.iter().flatten())
                .flat_map(|contour| &contour.emitted_points)
                .map(|p| p.y)
                .fold(f64::INFINITY, f64::min),
            _ => panic!("a vector"),
        })
        .collect();
    // The arch lifts the two squares alike, by their inner corners.
    assert!(
        (tops[0] - tops[1]).abs() < 1e-2 && (tops[0] - 40.).abs() > 1.,
        "{tops:?}"
    );
    // Move and scale, then release: the squares come back moved and scaled.
    run(
        &mut c,
        "translate_targets",
        json!({"targets":group,"delta_x":5,"delta_y":10}),
    )
    .unwrap();
    let released = run(&mut c, "release_warp", json!({"targets":group})).unwrap();
    assert_eq!(released["ids"], json!([1, 2]));
    assert!(matches!(c.document().shapes[0], Shape::Rectangle { .. }));
    assert!(near(c.document().shapes[0].bounds(), [25., 50., 20., 20.]));
    assert!(near(c.document().shapes[1].bounds(), [65., 50., 20., 20.]));
    assert!(c.undo() && c.undo());
    assert_eq!(c.document(), &warped);
    assert!(c.undo());
    assert!(c.document().warped_shapes.is_empty());
    let error = run(&mut c, "release_warp", json!({"targets":group})).unwrap_err();
    assert!(error.contains("warped object"), "{error}");
}

#[test]
fn copies_of_a_warped_object_can_be_released_and_edits_end_the_warp() {
    let (mut c, group) = warped_group();
    run(&mut c, "duplicate_targets", json!({"targets":group})).unwrap();
    assert_eq!(c.document().warped_shapes.len(), 4);
    let fragment = c
        .copy_fragment(&[SelectionTarget::Group { id: 1 }])
        .unwrap();
    let guard = c.clipboard_guard().unwrap();
    c.paste_fragment(&fragment, PastePlacement::Ordinary, &guard)
        .unwrap();
    assert_eq!(c.document().warped_shapes.len(), 6);
    let last = json!([{"kind":"group","id":3}]);
    run(&mut c, "release_warp", json!({"targets":last})).unwrap();
    assert_eq!(c.document().warped_shapes.len(), 4);
    assert!(matches!(c.document().shapes[4], Shape::Rectangle { .. }));
    // A bolder outline is a new outline: there is nothing to go back to.
    let one = json!([{"kind":"shape","id":1}]);
    run(&mut c, "ungroup_targets", json!({"targets":group})).unwrap();
    run(
        &mut c,
        "bolden_targets",
        json!({"targets":one,"distance_mm":1}),
    )
    .unwrap();
    assert!(c.document().warped_shape(1).is_none());
    run(
        &mut c,
        "delete_targets",
        json!({"targets":[{"kind":"shape","id":2}]}),
    )
    .unwrap();
    assert_eq!(c.document().warped_shapes.len(), 2);
    c.document().validate().unwrap();
}

#[test]
fn a_warp_of_the_wrong_kind_is_refused_and_changes_nothing() {
    let mut c = Controller::new();
    run(
        &mut c,
        "add_text",
        json!({"spec":{"text":"A","font":{"family":"Lato"},"font_size_pt":60},
            "placement":{"center_x_mm":100,"baseline_y_mm":100}}),
    )
    .unwrap();
    run(
        &mut c,
        "add_rectangle",
        json!({"x":20,"y":40,"width":20,"height":20}),
    )
    .unwrap();
    let before = c.document().clone();
    let corners = |x: f64| json!({"kind":"perspective","corners":[[x,0],[0,0],[0,0],[0,0]]});
    for (id, warp, reason) in [
        (1, corners(0.2), "Warp of its own"),
        (2, corners(9.), "two box sizes"),
        (2, corners(2.), "keep their order"),
        (2, json!({"kind":"bend","style":"arc","value":500}), "100%"),
    ] {
        let targets = json!([{"kind":"shape","id":id}]);
        let error = run(
            &mut c,
            "warp_targets",
            json!({"targets":targets,"warp":warp}),
        )
        .unwrap_err();
        assert!(error.contains(reason), "{error}");
        assert_eq!(c.document(), &before);
    }
    let _: ShapeWarp = serde_json::from_value(corners(0.2)).unwrap();
}
