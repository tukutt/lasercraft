//! Mirroring across a drawn line through the shared `mirror_targets` command.
use lasercraft::{
    Controller,
    automation::run_action,
    composition::SelectionTarget as T,
    model::{Point, Shape},
    path_ops::world_curves,
};
use serde_json::{Value, json};

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn shape(c: &Controller, id: u64) -> &Shape {
    c.document().shapes.iter().find(|s| s.id() == id).unwrap()
}

/// The corners and control points of a shape on the bed, sorted.
fn points(shape: &Shape) -> Vec<(f64, f64)> {
    let mut points: Vec<_> = world_curves(shape)
        .unwrap()
        .segments()
        .flat_map(|s| {
            let c = s.to_cubic();
            [c.p0, c.p1, c.p2, c.p3]
        })
        .map(|p| ((p.x * 1e4).round() / 1e4, (p.y * 1e4).round() / 1e4))
        .collect();
    points.sort_by(|a, b| a.partial_cmp(b).unwrap());
    points
}

/// `points` reflected across the line through (150, 150) at `degrees`.
fn reflected(points: &[(f64, f64)], degrees: f64) -> Vec<(f64, f64)> {
    let (sin, cos) = (2. * f64::to_radians(degrees)).sin_cos();
    let mut out: Vec<_> = points
        .iter()
        .map(|(x, y)| {
            let (dx, dy) = (x - 150., y - 150.);
            (150. + dx * cos + dy * sin, 150. + dx * sin - dy * cos)
        })
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

fn line(c: &mut Controller, degrees: f64) -> u64 {
    let (sin, cos) = f64::to_radians(degrees).sin_cos();
    let end = point(60. * cos, 60. * sin);
    c.create_line(point(150., 150.), end, c.vector_state().selection_epoch)
        .unwrap()
}

fn mirror(c: &mut Controller, targets: Value, line: u64, copy: bool) -> Result<Value, String> {
    run_action(
        c,
        "mirror_targets",
        json!({"targets": targets, "line": line, "copy": copy}),
    )
    .map_err(|error| error.message)
}

#[test]
fn objects_mirror_across_a_line_at_any_angle_as_copies_or_in_place() {
    for degrees in [0., 30., 45., 90., 137.] {
        for copy in [true, false] {
            let mut c = Controller::new();
            run_action(
                &mut c,
                "create_rectangle",
                json!({"x":160,"y":110,"width":30,"height":12,"expected_selection_epoch":0,
                    "corners":{"radius":4,"keep_sharp":[false,true,true,true]}}),
            )
            .unwrap();
            let line = line(&mut c, degrees);
            let before = c.document().clone();
            let original = points(shape(&c, 1));
            let targets = json!([{"kind":"shape","id":1},{"kind":"shape","id":line}]);
            let result = mirror(&mut c, targets, line, copy).unwrap();
            let id = if copy {
                assert_eq!(points(shape(&c, 1)), original, "the original stays");
                result["shape_ids"][0].as_u64().unwrap()
            } else {
                assert_eq!(c.document().shapes.len(), 2);
                1
            };
            // A rectangle stays a rectangle, its rounded corner mirrored too.
            assert!(matches!(shape(&c, id), Shape::Rectangle { .. }));
            for (a, b) in points(shape(&c, id))
                .iter()
                .zip(reflected(&original, degrees))
            {
                assert!(
                    (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3,
                    "{degrees} {copy}: {a:?} {b:?}"
                );
            }
            let selected = c.selection_targets().to_vec();
            assert_eq!(selected.len(), if copy { 2 } else { 1 });
            assert!(!selected.contains(&T::Shape { id: line }));
            assert!(c.undo());
            assert_eq!(c.document(), &before);
        }
    }
}

#[test]
fn mirrored_text_images_and_groups_stay_what_they_are() {
    let mut c = Controller::new();
    for (action, arguments) in [
        (
            "add_text",
            json!({"spec":{"text":"AB","font":{"family":"Lato"},"font_size_pt":36},
                "placement":{"center_x_mm":100,"baseline_y_mm":100}}),
        ),
        (
            "add_ellipse",
            json!({"x":60,"y":120,"width":30,"height":20}),
        ),
        (
            "group_targets",
            json!({"targets":[{"kind":"shape","id":1},{"kind":"shape","id":2}]}),
        ),
    ] {
        run_action(&mut c, action, arguments).unwrap();
    }
    let line = line(&mut c, 60.);
    let result = mirror(&mut c, json!([{"kind":"group","id":1}]), line, true).unwrap();
    assert_eq!(result["group_ids"].as_array().unwrap().len(), 1);
    let copy = result["shape_ids"][0].as_u64().unwrap();
    let Shape::Text { spec, .. } = shape(&c, copy) else {
        panic!("still text")
    };
    assert_eq!(spec.text, "AB");
    let ellipse = result["shape_ids"][1].as_u64().unwrap();
    assert!(matches!(shape(&c, ellipse), Shape::Ellipse { .. }));
}

#[test]
fn a_mirror_needs_a_straight_line_and_something_else() {
    let mut c = Controller::new();
    c.add_rectangle(20., 20., 30., 10.).unwrap();
    let line = line(&mut c, 20.);
    run_action(
        &mut c,
        "group_targets",
        json!({"targets":[{"kind":"shape","id":1},{"kind":"shape","id":line}]}),
    )
    .unwrap();
    let before = c.document().clone();
    for (targets, across, reason) in [
        (json!([{"kind":"shape","id":line}]), 1, "one straight line"),
        (json!([{"kind":"shape","id":1}]), 99, "one straight line"),
        (
            json!([{"kind":"shape","id":line}]),
            line,
            "besides the line",
        ),
        (json!([{"kind":"group","id":1}]), line, "mirrored group"),
    ] {
        for copy in [true, false] {
            let error = mirror(&mut c, targets.clone(), across, copy).unwrap_err();
            assert!(error.contains(reason), "{error}");
            assert_eq!(c.document(), &before);
        }
    }
}
