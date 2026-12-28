//! `create_arc`: both ways to draw one, its undo step and guards, refusals
//! that leave the document alone, and the arc in the job.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job},
    model::{Document, Shape},
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn create(c: &mut Controller, arc: Value) -> Result<u64, lasercraft::automation::ActionError> {
    let epoch = c.vector_state().selection_epoch;
    run_action(
        c,
        "create_arc",
        json!({"arc": arc, "expected_selection_epoch": epoch}),
    )
    .map(|result| result["id"].as_u64().unwrap())
}

#[test]
fn arcs_are_created_selected_undone_and_saved() {
    let mut c = Controller::new();
    // The same half circle over the top, drawn both ways.
    let through = json!({"kind": "through", "start": {"x": 50, "y": 80},
        "through": {"x": 80, "y": 50}, "end": {"x": 110, "y": 80}});
    let around = json!({"kind": "center", "center": {"x": 80, "y": 80}, "radius_mm": 30,
        "start_degrees": 180, "sweep_degrees": 180});
    for arc in [through, around] {
        let id = create(&mut c, arc).unwrap();
        assert_eq!(c.vector_state().selected_id, Some(id));
        let (x, y, w, h) = c.document().shapes.last().unwrap().bounds();
        for (got, want) in [(x, 50.), (y, 50.), (w, 60.), (h, 30.)] {
            assert!((got - want).abs() < 1e-6, "{got} {want}");
        }
    }
    let loaded = Document::from_json(&c.json().unwrap()).unwrap();
    assert_eq!(loaded.shapes, c.document().shapes);
    assert!(c.undo());
    assert_eq!(c.document().shapes.len(), 1);
}

#[test]
fn refused_arcs_change_nothing() {
    let mut c = Controller::new();
    let before = c.json().unwrap();
    for (arc, reason) in [
        (
            json!({"kind": "through", "start": {"x": 10, "y": 10},
                "through": {"x": 20, "y": 20}, "end": {"x": 30, "y": 30}}),
            "straight line",
        ),
        (
            json!({"kind": "center", "center": {"x": 80, "y": 80}, "radius_mm": 0,
                "start_degrees": 0, "sweep_degrees": 90}),
            "The radius must be",
        ),
        (
            json!({"kind": "center", "center": {"x": 80, "y": 80}, "radius_mm": 10,
                "start_degrees": 0, "sweep_degrees": 360}),
            "draw a circle",
        ),
    ] {
        let error = create(&mut c, arc).unwrap_err();
        assert!(error.message.contains(reason), "{}", error.message);
    }
    // Off the bed, an unknown field, and a selection that changed.
    let away = json!({"kind": "center", "center": {"x": 900, "y": 80}, "radius_mm": 10,
        "start_degrees": 0, "sweep_degrees": 90});
    assert!(create(&mut c, away).is_err());
    let arc = json!({"kind": "center", "center": {"x": 80, "y": 80}, "radius_mm": 10,
        "start_degrees": 0, "sweep_degrees": 90});
    let mut typo = arc.clone();
    typo["sweep"] = json!(3);
    assert!(create(&mut c, typo).is_err());
    let stale = json!({"arc": arc, "expected_selection_epoch": 99});
    assert!(run_action(&mut c, "create_arc", stale).is_err());
    assert_eq!(c.json().unwrap(), before);
}

/// The job follows the circle: every point it burns is on it, end to end.
#[test]
fn the_job_burns_the_arc_and_not_its_chord() {
    let mut c = Controller::new();
    create(
        &mut c,
        json!({"kind": "center", "center": {"x": 80, "y": 80}, "radius_mm": 30,
            "start_degrees": 0, "sweep_degrees": -270}),
    )
    .unwrap();
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    let job = prepare_ordinary_planar_job(c.document(), context).unwrap();
    let plan = job.processing.vector_execution_plan.unwrap();
    let [run] = plan.runs.as_slice() else {
        panic!("one line");
    };
    let at = |p: &lasercraft::model::Point| (p.x - 80., p.y - 80.);
    assert!(run.emitted_points.len() > 20);
    for p in &run.emitted_points {
        let (x, y) = at(p);
        assert!((x.hypot(y) - 30.).abs() < 0.01, "{p:?}");
    }
    // From the right, over the top and the left, to the bottom.
    let mut ends = [&run.emitted_points[0], run.emitted_points.last().unwrap()].map(at);
    ends.sort_by(|a, b| b.0.total_cmp(&a.0));
    assert!((ends[0].0 - 30.).abs() < 0.01 && (ends[1].1 - 30.).abs() < 0.01);
    assert!((run.outline_length_mm - 1.5 * std::f64::consts::PI * 30.).abs() < 0.1);
    assert!(matches!(c.document().shapes[0], Shape::CurvePath { .. }));
}
