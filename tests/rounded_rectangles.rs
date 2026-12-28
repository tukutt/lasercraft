use lasercraft::{
    Controller,
    automation::run_action,
    corners::{CornerStyle, RectangleCorners},
    model::{Document, Point, Shape},
    processing::compile_processing_document,
    score::PlanarTranslation,
};
use serde_json::{Value, json};

use crate::support::adapters::invoke;

fn corners(c: &Controller, id: u64) -> RectangleCorners {
    match c.document().shapes.iter().find(|s| s.id() == id) {
        Some(Shape::Rectangle { corners, .. }) => *corners,
        other => panic!("{other:?}"),
    }
}

fn area(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|p| p[0].x * p[1].y - p[1].x * p[0].y)
        .sum::<f64>()
        .abs()
        / 2.0
}

fn create(c: &mut Controller, corners: Value) -> u64 {
    let epoch = c.vector_state().selection_epoch;
    run_action(
        c,
        "create_rectangle",
        json!({"x":10,"y":20,"width":40,"height":30,"corners":corners,"expected_selection_epoch":epoch}),
    )
    .unwrap()["id"]
        .as_u64()
        .unwrap()
}

#[test]
fn set_corner_radius_clamps_keeps_style_and_undoes() {
    let mut c = Controller::new();
    let id = create(&mut c, json!({"radius":4,"style":"chamfer"}));
    assert_eq!(
        corners(&c, id),
        RectangleCorners {
            radius: 4.,
            style: CornerStyle::Chamfer,
            ..Default::default()
        }
    );
    let target = json!([{"kind":"shape","id":id}]);
    // Clamped to half the shorter side; an omitted style keeps the rectangle's.
    let r = run_action(
        &mut c,
        "set_corner_radius",
        json!({"targets":target,"radius":50}),
    )
    .unwrap();
    assert_eq!(r["changed"], true);
    assert_eq!(r["limited_to_mm"], 15.);
    assert_eq!(
        corners(&c, id),
        RectangleCorners {
            radius: 15.,
            style: CornerStyle::Chamfer,
            ..Default::default()
        }
    );
    let r = run_action(
        &mut c,
        "set_corner_radius",
        json!({"targets":target,"radius":5,"style":"inverted_round"}),
    )
    .unwrap();
    assert_eq!(r["limited_to_mm"], Value::Null);
    assert_eq!(corners(&c, id).style, CornerStyle::InvertedRound);
    assert!(c.undo());
    assert_eq!(corners(&c, id).radius, 15.);
    // Negative radii and targets without a rectangle are refused unchanged.
    let before = c.document().clone();
    assert!(
        run_action(
            &mut c,
            "set_corner_radius",
            json!({"targets":target,"radius":-1})
        )
        .is_err()
    );
    run_action(
        &mut c,
        "add_ellipse",
        json!({"x":100,"y":100,"width":10,"height":10}),
    )
    .unwrap();
    let ellipse = c.document().shapes.last().unwrap().id();
    let before_ellipse = c.document().clone();
    assert!(
        run_action(
            &mut c,
            "set_corner_radius",
            json!({"targets":[{"kind":"shape","id":ellipse}],"radius":2})
        )
        .is_err()
    );
    assert_eq!(c.document(), &before_ellipse);
    assert_ne!(c.document(), &before);
}

#[test]
fn corners_are_rounded_one_by_one_and_saved() {
    let mut c = Controller::new();
    let id = create(&mut c, json!({"radius":5}));
    let target = json!([{"kind":"shape","id":id}]);
    let set = |c: &mut Controller, chosen: Value| {
        run_action(
            c,
            "set_corner_radius",
            json!({"targets":target,"radius":5,"corners":chosen}),
        )
    };
    set(&mut c, json!(["top_left", "bottom_right"])).unwrap();
    assert_eq!(corners(&c, id).keep_sharp, [false, true, false, true]);
    let preview =
        compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
            .unwrap();
    let points = &preview.items[0].emitted_points;
    let cut = (4.0 - std::f64::consts::PI) * 12.5;
    assert!((area(points) - (1200.0 - cut)).abs() < 0.1);
    // The sharp corners are burnt, the rounded ones not.
    for (x, y, sharp) in [
        (10., 20., false),
        (50., 20., true),
        (50., 50., false),
        (10., 50., true),
    ] {
        assert_eq!(points.contains(&Point { x, y }), sharp, "{x} {y}");
    }
    let reopened = Document::from_json(&c.document().to_json().unwrap()).unwrap();
    assert_eq!(&reopened, c.document());
    let before = c.document().clone();
    assert!(set(&mut c, json!([])).is_err());
    assert_eq!(c.document(), &before);
    set(
        &mut c,
        json!(["top_left", "top_right", "bottom_left", "bottom_right"]),
    )
    .unwrap();
    assert_eq!(corners(&c, id).keep_sharp, [false; 4]);
}

#[test]
fn path_corners_are_cut_through_edit_path_in_one_undo_step() {
    let mut c = Controller::new();
    let id = create(&mut c, json!({"radius":0}));
    let before = c.document().clone();
    let cut = |c: &mut Controller, size: f64| {
        run_action(
            c,
            "edit_path",
            json!({"id":id,"edit":{"edit":"cut_corners","style":"bevel","size_mm":size,
                "nodes":[{"contour":0,"node":0},{"contour":0,"node":2}]}}),
        )
    };
    let error = cut(&mut c, 31.).unwrap_err();
    assert!(error.message.contains("doesn't fit"), "{}", error.message);
    assert_eq!(c.document(), &before);
    cut(&mut c, 6.).unwrap();
    let preview =
        compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
            .unwrap();
    let contours = preview.items[0].contours.as_ref().unwrap();
    let burnt: f64 = contours.iter().map(|c| area(&c.emitted_points)).sum();
    assert!((burnt - (1200. - 36.)).abs() < 0.1, "{burnt}");
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}

#[test]
fn processing_traces_the_shaped_outline() {
    let quarter = (4.0 - std::f64::consts::PI) * 25.0;
    for (style, cut) in [
        ("round", quarter),
        ("chamfer", 50.0),
        ("inverted_round", std::f64::consts::PI * 25.0),
    ] {
        let mut c = Controller::new();
        create(&mut c, json!({"radius":5,"style":style}));
        let preview =
            compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
                .unwrap();
        let points = &preview.items[0].emitted_points;
        assert_eq!(points.first(), points.last());
        assert!(points.len() > 8, "{style}");
        assert!((area(points) - (1200.0 - cut)).abs() < 0.1, "{style}");
        assert!(!points.contains(&Point { x: 10., y: 20. }), "{style}");
        assert!(
            points
                .iter()
                .all(|p| (10.0..=50.0).contains(&p.x) && (20.0..=50.0).contains(&p.y))
        );
    }
}

#[test]
fn shaped_corners_save_reload_bound_and_export() {
    let mut c = Controller::new();
    let id = create(&mut c, json!({"radius":5,"style":"inverted_round"}));
    let bytes = c.document().to_json().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(
        text.contains(r#""corners":{"radius":5.0,"style":"inverted_round"}"#),
        "{text}"
    );
    assert_eq!(&Document::from_json(&bytes).unwrap(), c.document());
    // Sharp rectangles keep the old shape: no corners key.
    let mut sharp = c.document().clone();
    if let Shape::Rectangle { corners, .. } = &mut sharp.shapes[0] {
        *corners = RectangleCorners::default();
    }
    assert!(
        !String::from_utf8(sharp.to_json().unwrap())
            .unwrap()
            .contains("corners")
    );
    let svg = c.document().svg().unwrap();
    assert!(svg.contains(" A5 5"), "{svg}");
    // Rotated, a rounded rectangle's bounds are tighter than its sharp box.
    run_action(
        &mut c,
        "set_corner_radius",
        json!({"targets":[{"kind":"shape","id":id}],"radius":15,"style":"round"}),
    )
    .unwrap();
    let mut rotated = c.document().clone();
    rotated.shapes[0]
        .retransform(kurbo::Affine::rotate_about(
            std::f64::consts::FRAC_PI_4,
            (30., 35.),
        ))
        .unwrap();
    let round = rotated.shapes[0].bounds();
    rotated.shapes[0] = sharp.shapes[0].clone();
    rotated.shapes[0]
        .retransform(kurbo::Affine::rotate_about(
            std::f64::consts::FRAC_PI_4,
            (30., 35.),
        ))
        .unwrap();
    let box_bounds = rotated.shapes[0].bounds();
    assert!(round.2 < box_bounds.2 - 1.0, "{round:?} {box_bounds:?}");
}

#[test]
fn cli_and_mcp_create_and_shape_corners() {
    let rect = json!([{"kind":"shape","id":1}]);
    let r = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"create_rectangle","arguments":{"x":10,"y":10,"width":20,"height":10,"corners":{"radius":2},"expected_selection_epoch":0}}),
            json!({"action":"set_corner_radius","arguments":{"targets":rect,"radius":3,"style":"chamfer"}}),
        ],
    );
    assert!(r.iter().all(|r| r["ok"] == true), "{r:?}");
    assert_eq!(
        r[1]["result"]["document"]["shapes"][0]["corners"],
        json!({"radius":3.0,"style":"chamfer"})
    );
    let r = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"corners-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":10,"y":10,"width":20,"height":10}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_corner_radius","arguments":{"targets":rect,"radius":20,"style":"inverted_round"}}}),
        ],
    );
    let tools = r[1]["result"]["tools"].as_array().unwrap();
    let schema = tools
        .iter()
        .find(|t| t["name"] == "set_corner_radius")
        .unwrap()["inputSchema"]
        .to_string();
    assert!(schema.contains("inverted_round"), "{schema}");
    let result = &r[3]["result"];
    assert_eq!(result["isError"], false, "{result:?}");
    assert_eq!(
        result["structuredContent"]["document"]["shapes"][0]["corners"],
        json!({"radius":5.0,"style":"inverted_round"})
    );
}
