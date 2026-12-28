//! Construction lines through the shared commands: saved with the project, one
//! undoable edit each, and never in a job, a frame or an export.
use lasercraft::{
    Controller,
    automation::run_action,
    frame_job::prepare_frame_job,
    framing::{WholeDesignFrameInput, prepare_whole_design_frame_plan},
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    score::PlanarTranslation,
};
use serde_json::{Value, json};

/// Everything the machine or another program would get.
fn outputs(c: &mut Controller) -> Vec<Vec<u8>> {
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    };
    let job = c.prepare_job(context).unwrap();
    let frame = prepare_whole_design_frame_plan(
        c.document(),
        WholeDesignFrameInput {
            document_id: "lines",
            revision: 1,
            speed_mm_s: 80,
            return_xy_mm: [0., 0.],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 1,
            connection_epoch: 1,
        },
    )
    .unwrap();
    let mut all = vec![
        job.gcode.clone().into(),
        prepare_frame_job(&frame).unwrap().gcode_bytes().to_vec(),
    ];
    for format in ["svg", "pdf", "dxf", "png"] {
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{}-construction.{format}", std::process::id()));
        run_action(c, "export_file", json!({"path": path})).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        if format == "dxf" {
            // Its header holds the time and a random identity.
            let entities = bytes.windows(8).position(|w| w == b"ENTITIES").unwrap();
            bytes.drain(..entities);
        }
        all.push(bytes);
        std::fs::remove_file(path).unwrap();
    }
    all
}

#[test]
fn construction_lines_are_saved_and_undone_but_never_output() {
    let mut c = Controller::new();
    c.add_rectangle(10., 10., 40., 30.).unwrap();
    let without = outputs(&mut c);
    let set = |c: &mut Controller, edit: Value| run_action(c, "set_construction_lines", edit);

    // One through the rectangle, one outside it, one past the edge of the bed.
    let lines = json!([
        {"x":0.0,"y":25.0,"angle_degrees":0.0},
        {"x":200.0,"y":0.0,"angle_degrees":90.0},
        {"x":-50.0,"y":10.0,"angle_degrees":-150.0},
    ]);
    let reply = set(&mut c, json!({"lines": lines})).unwrap();
    assert_eq!(reply["changed"], true);
    assert_eq!(reply["construction"]["lines"][2]["angle_degrees"], 30.0);
    assert_eq!(c.document().shapes.len(), 1);
    let with = outputs(&mut c);
    for (index, (a, b)) in with.iter().zip(&without).enumerate() {
        assert!(a == b, "output {index} changed");
    }

    let bytes = c.project_bytes().unwrap();
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&bytes).unwrap();
    assert_eq!(reopened.document().construction, c.document().construction);

    // Locked lines refuse a change; hiding them is still allowed.
    set(&mut c, json!({"locked": true})).unwrap();
    let error = set(&mut c, json!({"lines": []})).unwrap_err();
    assert!(error.message.contains("Unlock"), "{}", error.message);
    set(&mut c, json!({"hidden": true})).unwrap();
    assert_eq!(c.document().construction.lines.len(), 3);
    assert!(c.document().construction.visible().is_empty());
    assert_eq!(
        set(&mut c, json!({"hidden": true})).unwrap()["changed"],
        false
    );

    // Hide, lock and add are one step each.
    assert!(c.undo() && c.undo());
    assert_eq!(c.document().construction, reopened.document().construction);
    assert!(c.undo());
    assert!(c.document().construction.is_default());
}
