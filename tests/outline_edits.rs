//! Stencil bridges, and bolder or thinner outlines, up to the prepared job.
use lasercraft::{
    Controller,
    automation::run_action,
    model::Shape,
    prepared_processing::{PreparedItem, compile_prepared_document},
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn run(c: &mut Controller, action: &str, arguments: Value) -> Result<Value, String> {
    run_action(c, action, arguments).map_err(|error| error.message)
}

/// "BOX" as text (1) and a square without holes (2).
fn fixture() -> Controller {
    let mut c = Controller::new();
    for (action, arguments) in [
        (
            "add_text",
            json!({"spec":{"text":"BOX","font":{"family":"Lato"},"font_size_pt":144},
                "placement":{"center_x_mm":150,"baseline_y_mm":150}}),
        ),
        (
            "add_rectangle",
            json!({"x":20,"y":20,"width":20,"height":20}),
        ),
    ] {
        run(&mut c, action, arguments).unwrap();
    }
    c
}

/// The closed contours the job runs for shape `id`.
fn burnt(c: &Controller, id: u64) -> Vec<kurbo::BezPath> {
    compile_prepared_document(c.document(), PlanarTranslation::document_coordinates())
        .unwrap()
        .items
        .iter()
        .find_map(|item| match item {
            PreparedItem::Vector(item) if item.source.id() == id => item.contours.as_ref(),
            _ => None,
        })
        .unwrap()
        .iter()
        .map(|contour| {
            let mut path = kurbo::BezPath::new();
            for (i, p) in contour.emitted_points.iter().enumerate() {
                match i {
                    0 => path.move_to((p.x, p.y)),
                    _ => path.line_to((p.x, p.y)),
                }
            }
            path.close_path();
            path
        })
        .collect()
}

/// How many contours lie inside another: the middles that would fall out.
fn loose(contours: &[kurbo::BezPath]) -> usize {
    use kurbo::Shape as _;
    contours
        .iter()
        .enumerate()
        .filter(|(i, inner)| {
            let kurbo::PathEl::MoveTo(p) = inner.elements()[0] else {
                unreachable!()
            };
            (contours.iter().enumerate()).any(|(j, c)| j != *i && c.winding(p) != 0)
        })
        .count()
}

#[test]
fn bridges_hold_every_middle_of_a_text_in_the_job() {
    for degrees in [0., 45., 90.] {
        let mut c = fixture();
        let before = c.document().clone();
        // B has two middles, O one.
        assert_eq!(loose(&burnt(&c, 1)), 3);
        let targets = json!([{"kind":"shape","id":1},{"kind":"shape","id":2}]);
        let result = run(
            &mut c,
            "bridge_targets",
            json!({"targets":targets,"width_mm":1.5,"angle_degrees":degrees}),
        )
        .unwrap();
        // The square has no holes, so it stays a rectangle.
        assert_eq!(result["ids"], json!([1]));
        assert_eq!(result["converted"], 1);
        assert!(matches!(c.document().shapes[0], Shape::Outline { .. }));
        assert_eq!(c.document().shapes[1], before.shapes[1]);
        assert_eq!(loose(&burnt(&c, 1)), 0, "{degrees}");
        assert!(c.undo());
        assert_eq!(c.document(), &before);
    }
}

#[test]
fn bolder_and_thinner_move_the_outline_in_place() {
    for distance in [0.5, -0.5] {
        let mut c = fixture();
        let before = c.document().clone();
        let text = c.document().shapes[0].bounds();
        let targets = json!([{"kind":"shape","id":1},{"kind":"shape","id":2}]);
        let result = run(
            &mut c,
            "bolden_targets",
            json!({"targets":targets,"distance_mm":distance,"corner":"miter"}),
        )
        .unwrap();
        assert_eq!(result["ids"], json!([1, 2]));
        assert_eq!(result["converted"], 1);
        let square = c.document().shapes[1].bounds();
        assert!((square.0 - (20. - distance)).abs() < 1e-3);
        assert!((square.2 - (20. + 2. * distance)).abs() < 1e-3);
        let bold = c.document().shapes[0].bounds();
        assert!((bold.3 - text.3 - 2. * distance).abs() < 0.05, "{bold:?}");
        assert!(c.undo());
        assert_eq!(c.document(), &before);
    }
}

#[test]
fn outline_edits_that_make_no_sense_are_refused_and_change_nothing() {
    let mut c = fixture();
    let epoch = c.vector_state().selection_epoch;
    run(
        &mut c,
        "create_line",
        json!({"start":{"x":10,"y":10},"end_point":{"x":20,"y":0},
            "expected_selection_epoch":epoch}),
    )
    .unwrap();
    let before = c.document().clone();
    let on = |id: u64| json!([{"kind":"shape","id":id}]);
    for (action, arguments, reason) in [
        (
            "bridge_targets",
            json!({"targets":on(2),"width_mm":1}),
            "no holes",
        ),
        (
            "bridge_targets",
            json!({"targets":on(1),"width_mm":0}),
            "more than 0",
        ),
        (
            "bridge_targets",
            json!({"targets":on(3),"width_mm":1}),
            "no inside",
        ),
        (
            "bolden_targets",
            json!({"targets":on(2),"distance_mm":0}),
            "more than 0",
        ),
        (
            "bolden_targets",
            json!({"targets":on(2),"distance_mm":-10.5}),
            "Nothing is left",
        ),
        (
            "bolden_targets",
            json!({"targets":on(3),"distance_mm":1}),
            "no inside",
        ),
    ] {
        let error = run(&mut c, action, arguments).unwrap_err();
        assert!(error.contains(reason), "{action}: {error}");
        assert_eq!(c.document(), &before);
    }
}
