//! One design whose layers use different tools: each program holds its own
//! layers and nothing else, whichever way the job is made.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarJobError, PlanarSetupProfile},
    material_context::VectorOperation,
    score::PlanarTranslation,
    tool::Tool,
};
use serde_json::{Value, json};

fn run(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments).unwrap_or_else(|e| panic!("{action}: {}", e.message))
}

/// A 10 mm square at x = 50 × n on layer n for each of `tools`, worked in that
/// order.
fn design(tools: &[&str]) -> Controller {
    let mut c = Controller::new();
    run(&mut c, "set_run_order", json!({"mode":"manual"}));
    for (index, tool) in tools.iter().enumerate() {
        let layer = index + 1;
        let x = 50. * layer as f64;
        let id = c.add_rectangle(x, 100., 10., 10.).unwrap();
        let target = json!([{"kind":"shape","id":id}]);
        run(
            &mut c,
            "set_targets_layer",
            json!({"targets":target,"layer":layer}),
        );
        run(&mut c, "set_tool", json!({"tool":tool,"layer":layer}));
    }
    c
}

fn program(c: &Controller) -> Result<String, PlanarJobError> {
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    lasercraft::job::prepare_ordinary_planar_job(c.document(), context).map(|job| job.gcode)
}

#[test]
fn each_program_holds_only_the_layers_of_its_tool() {
    for (tool, select) in [
        ("fine_blade", "M4010 S4"),
        ("pen", "M4010 S7"),
        ("hot_foil_pen", "M4010 S7"),
    ] {
        for laser_first in [true, false] {
            let tools = if laser_first {
                ["laser", tool]
            } else {
                [tool, "laser"]
            };
            let gcode = program(&design(&tools)).unwrap();
            let parts: Vec<&str> = gcode.split("# M1 LITE HEAD\n").skip(1).collect();
            assert_eq!(parts.len(), 2, "{tools:?}");
            let (laser, other) = if laser_first {
                (parts[0], parts[1])
            } else {
                (parts[1], parts[0])
            };
            assert!(laser.contains("M4010 S1") && !laser.contains(select));
            assert!(other.contains(select) && !other.contains("M4010 S1"));
            // Nothing but the laser's own program gives power.
            let powered = |text: &str| {
                text.lines().any(|line| {
                    line.split('S').nth(1).is_some_and(|s| {
                        !line.starts_with('M')
                            && s.chars().take_while(char::is_ascii_digit).any(|c| c != '0')
                    })
                })
            };
            assert!(powered(laser) && !powered(other), "{tools:?}");
            // The same programs as each layer alone.
            for (layer, part) in parts.iter().enumerate() {
                let mut alone = design(&tools);
                let off = 2 - layer;
                run(&mut alone, "set_layer", json!({"layer":off,"output":false}));
                assert_eq!(program(&alone).unwrap(), format!("# M1 LITE HEAD\n{part}"));
            }
        }
    }
}

#[test]
fn a_change_of_tool_is_never_hidden_inside_one_job() {
    for tools in [
        &["laser", "cutting_blade"][..],
        &["fine_blade", "pen"],
        &["laser", "fine_blade", "laser"],
    ] {
        assert!(
            matches!(
                program(&design(tools)),
                Err(PlanarJobError::ToolChange { .. })
            ),
            "{tools:?}"
        );
    }
}

#[test]
fn the_laser_never_shares_a_job_with_the_electrostatic_mat() {
    let mut c = design(&["laser", "fine_blade"]);
    let one_job = program(&c).unwrap();
    run(
        &mut c,
        "set_tool",
        json!({"layer":2,"electrostatic_mat":true}),
    );
    assert_eq!(program(&c), Err(PlanarJobError::ToolChange { steps: 2 }));
    // Each alone: the laser as it was, the blade with the mat's heights.
    run(&mut c, "set_layer", json!({"layer":2,"output":false}));
    let laser = program(&c).unwrap();
    assert!(one_job.starts_with(&laser) && laser.contains("M4010 S1"));
    run(&mut c, "set_layer", json!({"layer":2,"output":true}));
    run(&mut c, "set_layer", json!({"layer":1,"output":false}));
    let blade = program(&c).unwrap();
    assert!(blade.contains("G0 V4.000") && !blade.contains("G0 V20.000"));
    assert!(!blade.contains("M4010 S1"));
    // The laser's layer can't be put on the mat, nor can the pen's.
    for (layer, tool) in [(1, "laser"), (1, "pen"), (1, "rotary_blade")] {
        run(&mut c, "set_tool", json!({"layer":layer,"tool":tool}));
        let on = json!({"layer":layer,"electrostatic_mat":true});
        assert!(run_action(&mut c, "set_tool", on).is_err(), "{tool}");
        assert!(!c.document().layer_on_mat(layer), "{tool}");
    }
}

#[test]
fn a_layer_keeps_its_mat_when_it_is_undone_copied_or_moved() {
    let mut c = design(&["fine_blade", "fine_blade"]);
    let mat = |c: &Controller| -> Vec<(u8, bool)> {
        (c.cut_list().iter())
            .map(|row| (row.layer, row.electrostatic_mat))
            .collect()
    };
    run(
        &mut c,
        "set_tool",
        json!({"layer":2,"electrostatic_mat":true}),
    );
    assert_eq!(mat(&c), [(1, false), (2, true)]);
    assert!(c.undo());
    assert_eq!(mat(&c), [(1, false), (2, false)]);
    assert!(c.redo());
    assert_eq!(mat(&c), [(1, false), (2, true)]);

    // To a colour not in use yet; two layers that differ can't share one.
    let on = |id: u64| json!({"kind":"shape","id":id});
    let refused = json!({"targets":[on(1), on(2)],"layer":5});
    assert!(run_action(&mut c, "set_targets_layer", refused).is_err());
    run(
        &mut c,
        "set_targets_layer",
        json!({"targets":[on(2)],"layer":5}),
    );
    assert_eq!(mat(&c), [(1, false), (2, true), (5, true)]);
    run(&mut c, "remove_layer", json!({"layer":2}));

    // Its own default brings the mat along, and so does a reset.
    run(&mut c, "save_layer_default", json!({"layer":5}));
    run(
        &mut c,
        "set_tool",
        json!({"layer":5,"electrostatic_mat":false}),
    );
    run(&mut c, "reset_layer", json!({"layer":5}));
    assert_eq!(mat(&c), [(1, false), (5, true)]);
    run(
        &mut c,
        "set_targets_layer",
        json!({"targets":[on(2)],"layer":1}),
    );
    run(
        &mut c,
        "set_targets_layer",
        json!({"targets":[on(2)],"layer":5}),
    );
    assert_eq!(mat(&c), [(1, false), (5, true)]);
    // One without a default leaves the mat as it is.
    run(&mut c, "reset_layer", json!({"layer":1}));
    assert_eq!(mat(&c), [(1, false), (5, true)]);
}

#[test]
fn a_project_saved_with_one_mat_for_the_sheet_makes_the_same_job() {
    for (tools, layers_on) in [
        (&["fine_blade", "fine_blade"][..], &[true, true][..]),
        (&["cutting_blade", "fine_blade"], &[true, true]),
        (&["cutting_blade", "rotary_blade"], &[true, false]),
    ] {
        let mut now = design(tools);
        let mut old = serde_json::to_value(now.document()).unwrap();
        old["electrostatic_mat"] = json!(true);
        let mut opened = Controller::new();
        opened.load_json(old.to_string().as_bytes()).unwrap();
        let on: Vec<bool> = (opened.document().layers.iter())
            .map(|entry| entry.electrostatic_mat)
            .collect();
        assert_eq!(on, layers_on, "{tools:?}");
        run(&mut now, "set_tool", json!({"electrostatic_mat":true}));
        assert_eq!(program(&opened), program(&now), "{tools:?}");
        if let Ok(job) = program(&opened) {
            assert!(job.contains("G0 V4.000") && !job.contains("G0 V20.000"));
        }
    }
}

#[test]
fn laser_settings_are_refused_only_on_another_tools_layer() {
    let mut c = design(&["laser", "pen"]);
    let error = c.add_layer_operation(2, VectorOperation::Cut);
    assert!(error.unwrap_err().to_string().contains("drawing pen"));
    c.add_layer_operation(1, VectorOperation::Cut).unwrap();
    assert_eq!(c.document().layer_tool(1), Tool::Laser);
}

#[test]
fn laser_operations_waiting_under_another_tool_leave_the_job_alone() {
    let mut c = design(&["laser", "fine_blade"]);
    run(&mut c, "set_tool", json!({"tool":"laser","layer":2}));
    for layer in [1, 2] {
        c.add_layer_operation(layer, VectorOperation::Cut).unwrap();
    }
    run(&mut c, "set_tool", json!({"tool":"fine_blade","layer":2}));
    let gcode = program(&c).unwrap();
    assert_eq!(gcode.matches("# M1 LITE HEAD").count(), 2);
    assert_eq!(c.document().layers[1].more.len(), 1);
}

/// The laser operations a pen layer keeps have their own switches. They must
/// not turn the layer back on in the job once it is off in the list.
#[test]
fn a_layer_of_another_tool_has_one_switch_for_the_list_and_the_job() {
    let mut c = design(&["laser", "laser"]);
    run(
        &mut c,
        "add_layer_operation",
        json!({"layer":2,"operation":"cut"}),
    );
    run(&mut c, "set_tool", json!({"tool":"pen","layer":2}));
    let agree = |c: &Controller, on: bool| {
        let document = c.document();
        assert_eq!(document.layer_output(2), on);
        assert_eq!(document.layer(2).unwrap().output, on);
        let output = document.for_output().unwrap();
        assert_eq!(output.layer_output(2), on);
        assert_eq!(output.tool_runs(), document.tool_runs());
        assert_eq!(program(c).unwrap().contains("M4010 S7"), on);
    };
    agree(&c, true);
    for number in [json!(1), Value::Null] {
        for on in [false, true] {
            run(
                &mut c,
                "set_layer",
                json!({"layer":2,"number":number,"output":on}),
            );
            agree(&c, on);
        }
    }
    // Every laser operation off: the pen starts off, and can be turned on.
    run(&mut c, "set_tool", json!({"tool":"laser","layer":2}));
    for number in [1, 2] {
        run(
            &mut c,
            "set_layer",
            json!({"layer":2,"number":number,"output":false}),
        );
    }
    run(&mut c, "set_tool", json!({"tool":"pen","layer":2}));
    agree(&c, false);
    run(&mut c, "set_layer", json!({"layer":2,"output":true}));
    agree(&c, true);
}

#[test]
fn an_older_project_opens_with_its_tool_on_every_layer_and_the_same_job() {
    for tool in [
        "laser",
        "pen",
        "hot_foil_pen",
        "fine_blade",
        "cutting_blade",
    ] {
        let now = design(&[tool, tool]);
        let mut old = serde_json::to_value(now.document()).unwrap();
        old["tool"] = json!(tool);
        for entry in old["layers"].as_array_mut().unwrap() {
            entry.as_object_mut().unwrap().remove("tool");
        }
        let mut opened = Controller::new();
        opened.load_json(old.to_string().as_bytes()).unwrap();
        assert_eq!(opened.document().layers, now.document().layers, "{tool}");
        assert_eq!(program(&opened), program(&now), "{tool}");
    }
}
