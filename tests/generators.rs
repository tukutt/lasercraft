//! Generated boxes, fit tests, puzzles and tags: one grouped, selected undo
//! step through the CLI and MCP, each part set to Cut and each label to
//! Score, refused parameters leave the document alone, and the shapes plan.
use lasercraft::{
    composition::SelectionTarget,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    score::PlanarTranslation,
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

#[test]
fn generate_adds_one_grouped_undo_step_and_refuses_bad_parameters() {
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let call = |action: &str, arguments: serde_json::Value| {
        let (_, _, metadata) = handle.editor_snapshot();
        invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[json!({
                "action": action,
                "arguments": arguments,
                "expected_document_id": metadata.document_id,
                "expected_revision": metadata.revision,
            })],
        )
        .remove(0)
    };
    let refused = call(
        "generate",
        json!({"kind":"box","thickness_mm":3,"finger_mm":2}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused
            .to_string()
            .contains("at least the material thickness"),
        "{refused}"
    );
    let typo = call("generate", json!({"kind":"tag","widht_mm":30}));
    assert_eq!(typo["ok"], false, "{typo}");
    assert!(handle.document().shapes.is_empty());

    let reply = call(
        "generate",
        json!({"kind":"box","lid":"open","center":{"x":150,"y":150}}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let ids = reply["result"]["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 5, "an open box has five panels");
    let document = handle.document();
    assert_eq!(document.shapes.len(), 5);
    assert_eq!(document.groups.len(), 1);
    let (_, state, _) = handle.editor_snapshot();
    assert_eq!(
        state.selection_targets,
        vec![SelectionTarget::Group {
            id: document.groups[0].id
        }]
    );

    let undo = call("undo", json!({}));
    assert_eq!(undo["result"]["changed"], true, "{undo}");
    assert!(handle.document().shapes.is_empty());
    assert!(handle.document().groups.is_empty());

    // Dividers, through the CLI: named parts, every one set to Cut, and the
    // count of bedfuls the parts need.
    let reply = call(
        "generate",
        json!({"kind":"box","width_mm":120,"depth_mm":90,"height_mm":50,"lid":"open",
            "inner":true,"kerf_mm":0.1,"width_dividers":2,"depth_dividers":1}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["sheets"], 1, "{reply}");
    assert_eq!(reply["result"]["ids"].as_array().unwrap().len(), 8);
    let document = handle.document();
    assert!(document.processing_settings.iter().all(|binding| {
        binding.active_operation == lasercraft::material_context::VectorOperation::Cut
    }));
    let names: Vec<_> = document
        .object_names
        .iter()
        .map(|n| n.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Front",
            "Back",
            "Left side",
            "Right side",
            "Bottom",
            "Front-to-back divider",
            "Front-to-back divider",
            "Side-to-side divider",
            "Box"
        ]
    );
    let crowded = call("generate", json!({"kind":"box","depth_dividers":30}));
    assert_eq!(crowded["ok"], false, "{crowded}");
    assert!(
        crowded.to_string().contains("dividers leave compartments"),
        "{crowded}"
    );
    let big = call(
        "generate",
        json!({"kind":"box","width_mm":250,"depth_mm":150,"height_mm":100,"lid":"open","sheet":2}),
    );
    assert_eq!(big["ok"], true, "{big}");
    assert_eq!(
        big["result"]["sheets"], 2,
        "turned sides share a bed: {big}"
    );

    // Dividers stand in holes in the bottom as well as the walls.
    call("undo", json!({}));
    let reply = call(
        "generate",
        json!({"kind":"box","lid":"open","width_dividers":1}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let document = handle.document();
    let bottom = document
        .object_names
        .iter()
        .rev()
        .find(|n| n.name == "Bottom")
        .unwrap();
    let lasercraft::model::GroupMember::Shape { id } = bottom.target else {
        panic!("{bottom:?}")
    };
    let outline = document.shapes.iter().find_map(|shape| match shape {
        lasercraft::model::Shape::Outline { id: i, outline, .. } if *i == id => Some(outline),
        _ => None,
    });
    assert_eq!(
        outline.unwrap().contours.len(),
        2,
        "a foot hole and the outline"
    );
}

#[test]
fn joint_fit_test_through_mcp_scores_labels_and_cuts_pieces() {
    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fit-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"generate","arguments":
            {"kind":"fit_test","thickness_mm":4,"kerf_from_mm":0.1,"kerf_step_mm":0.02,"pairs":3}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"document","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"generate","arguments":
            {"kind":"fit_test","kerf_from_mm":0.9,"kerf_step_mm":0.1}}}),
    ];
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &messages);
    let created = &r[1]["result"];
    assert_eq!(created["isError"], false, "{created}");
    assert_eq!(
        created["structuredContent"]["ids"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    let document = &r[2]["result"]["structuredContent"]["document"];
    let names = document["object_names"].as_array().unwrap();
    let name = |id: &serde_json::Value| {
        names
            .iter()
            .find(|n| n["target"]["id"] == *id && n["target"]["kind"] == "shape")
            .map(|n| n["name"].as_str().unwrap().to_string())
            .unwrap_or_else(|| panic!("{id} in {names:?}"))
    };
    let mut operations: Vec<_> = document["processing_settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                name(&b["shape_id"]),
                b["active_operation"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    operations.sort();
    let expected: Vec<_> = [
        ("Kerf 0.10 slots", "cut"),
        ("Kerf 0.10 tabs", "cut"),
        ("Kerf 0.12 slots", "cut"),
        ("Kerf 0.12 tabs", "cut"),
        ("Kerf 0.14 slots", "cut"),
        ("Kerf 0.14 tabs", "cut"),
        ("Kerf labels", "score"),
    ]
    .map(|(n, o)| (n.to_string(), o.to_string()))
    .into();
    assert_eq!(operations, expected);
    let refused = &r[3]["result"];
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        refused.to_string().contains("outside 0 to 1 mm"),
        "{refused}"
    );
}

/// The kerf test burns ten plain cuts whatever the sheet's own Cut options,
/// and the offset it gives makes a square come out at its drawn size.
#[test]
fn a_measured_kerf_makes_parts_come_out_at_their_drawn_size() {
    let context = || PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(3.),
    };
    // Each burned line: from, to and power (S, in tenths of a percent).
    type Line = ((f64, f64), (f64, f64), f64);
    let burned = |c: &lasercraft::Controller| -> Vec<Line> {
        let job = lasercraft::job::prepare_ordinary_planar_job(c.document(), context()).unwrap();
        let (mut at, mut power, mut lines) = ((0., 0.), 0., Vec::new());
        for line in job.gcode.lines() {
            let word = |letter: char| -> Option<f64> {
                let rest = &line[line.find(letter)? + 1..];
                let end = rest.find(|c: char| c.is_ascii_uppercase());
                rest[..end.unwrap_or(rest.len())].trim().parse().ok()
            };
            if !(line.starts_with("G0") || line.starts_with("G1")) {
                continue;
            }
            power = word('S').unwrap_or(power);
            let to = (word('X').unwrap_or(at.0), word('Y').unwrap_or(at.1));
            if line.starts_with("G1") && to != at && power > 0. {
                lines.push((at, to, power));
            }
            at = to;
        }
        lines
    };
    let mut c = lasercraft::Controller::new();
    let square = c.add_rectangle(20., 20., 20., 20.).unwrap();
    let target = [SelectionTarget::Shape { id: square }];
    c.set_targets_processing_mode(&target, lasercraft::model::ProcessingMode::Cut)
        .unwrap();
    let patch = |value| serde_json::from_value(value).unwrap();
    let patch_settings = |value| serde_json::from_value(value).unwrap();
    // Remembered for new artwork, so the test would start with all of them.
    c.patch_targets_process_settings(
        &target,
        lasercraft::model::ProcessingMode::Cut,
        patch_settings(json!({
            "power_percent":70,"kerf_enabled":true,"kerf_distance_mm":0.4,"tabs_enabled":true,
            "overcut_enabled":true,"perforation_enabled":true,"shared_edges_enabled":true})),
    )
    .unwrap();
    let drawn = c.add_rectangle(60., 60., 5., 5.).unwrap();
    let drawn = c.document().vector_assignment(drawn).unwrap();
    assert!(drawn.cut.settings.cut_options.perforation_enabled);
    assert!(c.undo());
    let at = lasercraft::model::Point { x: 150., y: 150. };
    let test = serde_json::from_value(json!({"kind":"kerf_test"})).unwrap();
    let (ids, _) = c.generate(&test, Some(at), None).unwrap();
    let kept = c.document().vector_assignment(square).unwrap();
    assert!(kept.cut.settings.cut_options.kerf_enabled);

    // 54 × 30 mm around the middle: x from 123 to 177, y from 135 to 165.
    let lines: Vec<_> = burned(&c)
        .into_iter()
        .filter(|(from, ..)| from.0 > 100.)
        .collect();
    assert!(lines.iter().all(|l| l.2 == lines[0].2), "{lines:?}");
    let mut upright: Vec<_> = lines
        .iter()
        .filter(|(from, to, _)| from.0 == to.0)
        .map(|(from, to, _)| (from.0, from.1.min(to.1), from.1.max(to.1)))
        .collect();
    let order: Vec<f64> = upright.iter().map(|l| l.0).collect();
    assert!(
        order[8..].iter().all(|x| [123., 177.].contains(x)),
        "the frame is cut last: {order:?}"
    );
    upright.sort_by(|a, b| a.0.total_cmp(&b.0));
    let expected: Vec<_> = (0..10)
        .map(|i| (123. + 6. * f64::from(i), 135., 165.))
        .collect();
    assert_eq!(upright, expected);
    assert_eq!(lines.len(), 12, "the strips and both ends, nothing twice");

    // On its own layers, and artwork drawn later keeps following layer 1.
    let layers = |c: &lasercraft::Controller| {
        ids.iter()
            .map(|&id| {
                let a = c.document().vector_assignment(id).unwrap();
                (a.layer, a.follow_layer, a.cut.settings.power_percent)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(layers(&c), [(2, true, 70.), (3, true, 70.)]);
    let later = c.add_rectangle(60., 20., 5., 5.).unwrap();
    let later = c.document().vector_assignment(later).unwrap();
    assert!(later.follow_layer && later.layer == 1, "{later:?}");
    assert!(c.undo());
    // The whole test takes new settings together, still without an offset.
    c.patch_targets_process_settings(
        &ids.iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect::<Vec<_>>(),
        lasercraft::model::ProcessingMode::Cut,
        patch_settings(json!({"power_percent":55})),
    )
    .unwrap();
    assert_eq!(layers(&c), [(2, true, 55.), (3, true, 55.)]);

    // A 1.6 mm gap: 0.16 mm of kerf. The square is cut 0.08 mm outside.
    let kerf = lasercraft::generators::kerf_from_gap(1.6).unwrap();
    assert_eq!((kerf.kerf_mm, kerf.kerf_offset_mm), (0.16, 0.08));
    c.delete_targets(
        &ids.iter()
            .map(|&id| SelectionTarget::Shape { id })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    c.set_layer(&patch(json!({"layer":1,"cut":{
        "kerf_enabled":true,"kerf_distance_mm":kerf.kerf_offset_mm,"tabs_enabled":false,
        "overcut_enabled":false,"perforation_enabled":false}})))
        .unwrap();
    let lines = burned(&c);
    let xs = || lines.iter().flat_map(|(a, b, _)| [a.0, b.0]);
    let (left, right) = (xs().fold(f64::MAX, f64::min), xs().fold(f64::MIN, f64::max));
    assert_eq!((left, right), (19.92, 40.08));
    assert!((right - left - kerf.kerf_mm - 20.).abs() < 1e-9);
}

#[test]
fn generated_puzzles_and_tags_plan_as_cuts() {
    let mut c = lasercraft::Controller::new();
    let puzzle = serde_json::from_value(json!({"kind":"puzzle","rows":2,"columns":3})).unwrap();
    let (ids, sheets) = c.generate(&puzzle, None, None).unwrap();
    assert_eq!((ids.len(), sheets), (2, 1), "border and cut lines");
    let tag = serde_json::from_value(json!({"kind":"tag"})).unwrap();
    let tag = c.generate(
        &tag,
        Some(lasercraft::model::Point { x: 40., y: 40. }),
        None,
    );
    assert_eq!(tag.unwrap().0.len(), 1);
    let too_big = serde_json::from_value(json!({"kind":"tag","width_mm":400})).unwrap();
    let error = c.generate(&too_big, None, None).unwrap_err().to_string();
    assert!(
        error.contains("doesn't fit on the 300 × 300 mm canvas"),
        "{error}"
    );
    let job = c
        .prepare_job(PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Plastic,
            translation: PlanarTranslation::explicit_offline(29., 0.),
            manual_distance_mm: Some(10.),
        })
        .unwrap();
    assert!(
        job.gcode.contains("G1"),
        "the generated outlines are planned"
    );
}

/// Cutting a panel `x` mm from both sides of the canvas with a hinge 60 mm
/// wide in its middle: how many cuts the job Process sends makes before the
/// panel's outline, and how many in all.
fn cuts_before_outline(x: f64, hinge: serde_json::Value, own_layer: bool) -> (usize, usize) {
    use lasercraft::material_context::VectorOperation;
    let mut c = lasercraft::Controller::new();
    let epoch = c.vector_state().selection_epoch;
    let panel = c
        .create_rectangle(x, 100., 300. - 2. * x, 100., Default::default(), epoch)
        .unwrap();
    let epoch = c.vector_state().selection_epoch;
    c.set_vector_operation(panel, VectorOperation::Cut, epoch)
        .unwrap();
    let (ids, _) = c
        .generate(&serde_json::from_value(hinge).unwrap(), None, None)
        .unwrap();
    assert_eq!(
        c.document().vector_operation(ids[0]),
        Some(VectorOperation::Cut)
    );
    if own_layer {
        c.set_targets_layer(&[SelectionTarget::Shape { id: ids[0] }], 5)
            .unwrap();
        c.move_layer(5, 0).unwrap();
    }
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(29., 0.),
        manual_distance_mm: Some(10.),
    };
    let job = lasercraft::job::prepare_ordinary_planar_job(c.document(), context).unwrap();
    let plan = job.processing.vector_execution_plan.unwrap();
    let outline = plan
        .runs
        .iter()
        .position(|run| plan.records[run.record_index].source_id == panel);
    (outline.unwrap(), plan.runs.len())
}

#[test]
fn a_hinge_is_cut_before_the_panel_around_it() {
    let inside = json!({"kind":"hinge","width_mm":60,"height_mm":90,"slit_mm":15});
    assert_eq!(cuts_before_outline(50., inside, false), (165, 166));
    // Nearly as many slits as a hinge may have are still ordered.
    let most = json!({"kind":"hinge","width_mm":150,"height_mm":90,"slit_mm":15,"column_mm":0.95});
    let (before, all) = cuts_before_outline(50., most, false);
    assert!(before == all - 1 && all > 800, "{before} of {all}");
    // Slits that run out through the panel's edges touch its outline, so
    // inside first can't tell them apart and may cut the outline partway.
    // On its own layer, moved to the top, the hinge goes first.
    let across = json!({"kind":"hinge","width_mm":60,"height_mm":100,"slit_mm":15});
    assert_eq!(cuts_before_outline(120., across, true), (195, 196));
}
