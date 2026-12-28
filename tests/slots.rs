//! Resizing slots to the material through the shared commands and into the job.
use lasercraft::{
    Controller,
    automation::run_action,
    generators::BoxParams,
    prepared_processing::{PreparedItem, compile_prepared_document},
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn run(c: &mut Controller, action: &str, arguments: Value) -> Result<Value, String> {
    run_action(c, action, arguments).map_err(|error| error.message)
}

/// The smallest box round what the job runs for each shape.
fn burnt(c: &Controller) -> Vec<(f64, f64)> {
    compile_prepared_document(c.document(), PlanarTranslation::document_coordinates())
        .unwrap()
        .items
        .iter()
        .map(|item| {
            let PreparedItem::Vector(item) = item else {
                panic!("a vector")
            };
            let points: Vec<_> = match &item.contours {
                Some(contours) => contours
                    .iter()
                    .flat_map(|c| c.emitted_points.clone())
                    .collect(),
                None => item.emitted_points.clone(),
            };
            let span = |f: fn(&lasercraft::model::Point) -> f64| {
                let values = points.iter().map(f);
                values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
            };
            (span(|p| p.x), span(|p| p.y))
        })
        .collect()
}

/// Our own box generator draws real finger joints: every part made for 3 mm
/// ends up with the joints of 3.2 mm, and no part changes size.
#[test]
fn a_generated_box_is_resized_to_a_thicker_sheet() {
    let mut c = Controller::new();
    let thickness = |mm: f64| BoxParams {
        width_mm: 60.,
        depth_mm: 40.,
        height_mm: 30.,
        thickness_mm: mm,
        kerf_mm: 0.,
        ..Default::default()
    };
    let mut parameters = serde_json::to_value(thickness(3.)).unwrap();
    parameters["kind"] = json!("box");
    run(&mut c, "generate", parameters).unwrap();
    let before = c.document().clone();
    let sizes = burnt(&c);
    let targets: Vec<_> = (c.document().shapes.iter())
        .map(|s| json!({"kind":"shape","id":s.id()}))
        .collect();
    let find = |c: &mut Controller, width: f64| {
        let search = json!({"width_mm":width,"tolerance_mm":0.05,"kinds":["depth"]});
        run(c, "find_slots", json!({"targets":targets,"search":search})).unwrap()["matches"]
            .as_array()
            .unwrap()
            .len()
    };
    let found = find(&mut c, 3.);
    assert!(found > 20, "{found}");
    assert_eq!(c.document(), &before, "finding changes nothing");
    let result = run(
        &mut c,
        "resize_slots",
        json!({"targets":targets,"new_width_mm":3.2,
            "search":{"width_mm":3,"tolerance_mm":0.05,"kinds":["depth"]}}),
    )
    .unwrap();
    assert!(!result["ids"].as_array().unwrap().is_empty());
    assert_eq!((find(&mut c, 3.), find(&mut c, 3.2)), (0, found));
    for (a, b) in burnt(&c).iter().zip(&sizes) {
        assert!(
            (a.0 - b.0).abs() < 2e-3 && (a.1 - b.1).abs() < 2e-3,
            "{a:?} {b:?}"
        );
    }
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}

#[test]
fn a_width_nothing_has_is_refused_and_changes_nothing() {
    let mut c = Controller::new();
    c.add_rectangle(20., 20., 60., 40.).unwrap();
    let before = c.document().clone();
    let targets = json!([{"kind":"shape","id":1}]);
    let search = json!({"width_mm":3});
    let found = run(
        &mut c,
        "find_slots",
        json!({"targets":targets,"search":search}),
    )
    .unwrap();
    assert_eq!(found["matches"], json!([]));
    let error = run(
        &mut c,
        "resize_slots",
        json!({"targets":targets,"search":search,"new_width_mm":4}),
    )
    .unwrap_err();
    assert!(error.contains("No slot"), "{error}");
    assert_eq!(c.document(), &before);
}
