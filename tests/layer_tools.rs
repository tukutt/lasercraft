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

/// A 10 mm square at x = 50 × n on layer n for each of `tools`.
fn design(tools: &[&str]) -> Controller {
    let mut c = Controller::new();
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
fn the_laser_never_works_on_the_electrostatic_mat() {
    let mut c = design(&["laser", "fine_blade"]);
    run(&mut c, "set_tool", json!({"electrostatic_mat":true}));
    assert_eq!(program(&c), Err(PlanarJobError::LaserOnElectrostaticMat));
    // Taking the blade out of the job leaves the material on its mat.
    run(&mut c, "set_layer", json!({"layer":2,"output":false}));
    assert_eq!(program(&c), Err(PlanarJobError::LaserOnElectrostaticMat));
    run(&mut c, "set_layer", json!({"layer":2,"output":true}));
    run(&mut c, "set_layer", json!({"layer":1,"output":false}));
    assert!(program(&c).is_ok());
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
