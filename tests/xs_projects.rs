//! Opening xTool Studio `.xs` projects through the command layer.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job},
    material_context::VectorOperation,
    model::Document,
    run_order::RunOrder,
    score::PlanarTranslation,
    session::SessionOwner,
    text::FontRegistry,
    xs_import,
};
use serde_json::{Value, json};
use std::path::PathBuf;

fn sample_path(name: &str) -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/xs-projects");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(name);
    std::fs::write(&path, xs_import::sample_xs()).unwrap();
    path
}

#[test]
fn open_project_opens_a_studio_project_as_a_new_unsaved_project() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let path = sample_path("open-project.xs");
    let reply = handle.action("open_project", json!({"path": path}), false);
    assert!(reply.ok, "{reply:?}");
    let result = reply.result.unwrap();
    assert_eq!(
        result["warnings"],
        json!(["Studio QRCODE objects aren't supported and were skipped"])
    );
    assert_eq!(result["projects"].as_array().unwrap().len(), 2);
    let metadata = handle.metadata();
    assert!(metadata.dirty && metadata.path.is_none());
    assert_eq!(handle.document().name.as_deref(), Some("Coaster set"));
    // Studio's active canvas opens: Canvas2 holds a plate and an oval.
    assert_eq!(handle.document().shapes.len(), 2);
    let sheets = handle
        .action("list_sheets", json!({}), false)
        .result
        .unwrap();
    assert_eq!(sheets["sheets"][0]["name"], "Canvas1");
    assert_eq!(sheets["sheets"][0]["shape_count"], 8);
    // Saving makes it an ordinary Lasercraft project.
    let saved = path.with_extension("lcraft");
    assert!(handle.action("save_file", json!({"path": saved}), false).ok);
    assert!(!handle.metadata().dirty);
    let _ = std::fs::remove_file(saved);
}

#[test]
fn open_file_reads_a_studio_project_standalone() {
    let path = sample_path("open-file.xs");
    let mut controller = Controller::new();
    let result = run_action(&mut controller, "open_file", json!({"path": path})).unwrap();
    assert_eq!(result["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(controller.document().name.as_deref(), Some("Coaster set"));
}

#[test]
fn open_file_through_a_session_leaves_a_studio_project_unsaved() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let path = sample_path("session-open-file.xs");
    let reply = handle.action("open_file", json!({"path": path}), false);
    assert!(reply.ok, "{reply:?}");
    let metadata = handle.metadata();
    assert!(metadata.dirty && metadata.path.is_none());
}

#[test]
fn the_reply_names_the_other_machine_a_project_was_made_for() {
    let path = sample_path("other-machine.xs");
    std::fs::write(&path, xs_import::sample_xs_for_m2()).unwrap();
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let result = (handle
        .action("open_project", json!({"path": path}), false)
        .result)
        .unwrap();
    let machine = &result["other_machine"];
    assert_eq!(
        (&machine["name"], &machine["known"]),
        (&json!("M2"), &json!(true))
    );
    assert_eq!(machine["sheets"][1]["over_edge"], 1);
    // A project made for this machine says nothing about it.
    let path = sample_path("this-machine.xs");
    let mut controller = Controller::new();
    let result = run_action(&mut controller, "open_file", json!({"path": path})).unwrap();
    assert!(result.get("other_machine").is_none());
}

/// The sample's first canvas with only rectangles, each on a layer, scored or
/// cut: `(layer colour, cut)`, in document order. The first colour is at the
/// top of the layer list.
fn rectangles(objects: &[(&str, bool)], planning: Value) -> Document {
    let mut order: Vec<&str> = Vec::new();
    for (colour, _) in objects {
        if !order.contains(colour) {
            order.push(colour);
        }
    }
    let ids = |cut: bool| -> Vec<String> {
        (objects.iter().enumerate())
            .filter(|(_, object)| object.1 == cut)
            .map(|(index, _)| format!("r{index}"))
            .collect()
    };
    let bytes = xs_import::edited_sample(|name, bytes| {
        let mut file: Value = match name {
            "devices/device-ZH009-1.json" | "canvases/c1.json" | "canvases/c1/displays-0.json" => {
                serde_json::from_slice(&bytes).unwrap()
            }
            _ => return Some(bytes),
        };
        if name.starts_with("devices/") {
            let mode = &mut file["processing"]["c1"]["modes"]["LASER_PLANE"];
            mode["data"] = planning.clone();
            mode["bindings"] = json!([
                {"baseProfileId": "profile:VECTOR_CUTTING", "displayIds": ids(true), "patchIds": []},
                {"baseProfileId": "profile:VECTOR_ENGRAVING", "displayIds": ids(false), "patchIds": []},
            ]);
        } else if name == "canvases/c1.json" {
            for (index, colour) in order.iter().enumerate() {
                file["layerData"][*colour] = json!({"order": order.len() - index});
            }
        } else {
            let rectangle = |(index, (colour, _)): (usize, &(&str, bool))| {
                json!({"id": format!("r{index}"), "type": "RECT", "zOrder": index,
                    "visible": true, "groupTags": [], "layerTag": colour,
                    "transform": [1, 0, 0, 1, 10 + 30 * index, 10], "width": 20, "height": 20})
            };
            file["displays"] = objects.iter().enumerate().map(rectangle).collect();
        }
        Some(serde_json::to_vec(&file).unwrap())
    });
    let import = xs_import::import_xs(&bytes, &FontRegistry::bundled()).unwrap();
    import.design.sheets[0].document.clone()
}

/// The object and operation of each planned run, in the job's order.
fn planned_runs(document: &Document) -> Vec<(u64, VectorOperation)> {
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    let job = prepare_ordinary_planar_job(document, context).unwrap();
    let plan = job.processing.vector_execution_plan.unwrap();
    (plan.runs.iter())
        .map(|run| {
            let id =
                lasercraft::layer_operations::source_id(plan.records[run.record_index].source_id);
            (id, document.vector_assignment(id).unwrap().active_operation)
        })
        .collect()
}

const RED: &str = "#fe0002";
const GREEN: &str = "#00c715";

#[test]
fn a_score_beside_cuts_runs_before_every_cut() {
    use VectorOperation::{Cut, Score};
    let objects = [(RED, true), (GREEN, false), (GREEN, true)];
    let auto = json!({"pathPlanning": "auto"});
    assert_eq!(
        planned_runs(&rectangles(&objects, auto)),
        [(2, Score), (3, Cut), (1, Cut)]
    );
    // Asked to go layer by layer, the project's own list is kept.
    for by_layer in [
        json!({"pathPlanning": "custom", "isProcessByLayer": true}),
        json!({"processPath": "layer"}),
    ] {
        assert_eq!(
            planned_runs(&rectangles(&objects, by_layer)),
            [(1, Cut), (2, Score), (3, Cut)]
        );
    }
}

/// Two layers that both score and cut: no order of whole layers can do it.
#[test]
fn two_layers_that_score_and_cut_are_scored_first_and_then_cut() {
    use VectorOperation::{Cut, Score};
    let objects = [(RED, true), (RED, false), (GREEN, false), (GREEN, true)];
    let document = rectangles(&objects, json!({"pathPlanning": "auto"}));
    assert_eq!(document.run_order, Some(RunOrder::Automatic));
    let runs = planned_runs(&document);
    assert_eq!(
        runs.iter().map(|run| run.1).collect::<Vec<_>>(),
        [Score, Score, Cut, Cut]
    );
    let by_layer = json!({"pathPlanning": "custom", "isProcessByLayer": true});
    let document = rectangles(&objects, by_layer);
    assert!(matches!(document.run_order, Some(RunOrder::Manual(_))));
    let runs = planned_runs(&document);
    assert_eq!(
        runs.iter().map(|run| run.1).collect::<Vec<_>>(),
        [Score, Cut, Score, Cut]
    );
}

/// Objects or letters that share one path of 30 000 lines: each use counts.
#[test]
fn a_shared_path_used_too_often_is_refused_before_it_is_copied() {
    let line = format!("M10 10{}", "h1h-1".repeat(15_000));
    let hash = lasercraft::raster::sha256(line.as_bytes());
    let open = |count: usize, letters: bool| {
        let bytes = xs_import::edited_sample(|name, bytes| {
            let mut file: Value = match name {
                "vectors/svg/data-0.json" | "canvases/c1/displays-0.json" => {
                    serde_json::from_slice(&bytes).unwrap()
                }
                _ => return Some(bytes),
            };
            if name.starts_with("vectors/") {
                file["entries"][&hash] = json!(line);
            } else {
                let shared = json!({"type": "PATH", "transform": [1, 0, 0, 1, 0, 0],
                    "vectorRef": {"vectorHash": hash, "originalField": "dPath"}});
                let displays = file["displays"].as_array_mut().unwrap();
                if letters {
                    let text = displays.iter_mut().find(|d| d["type"] == "TEXT").unwrap();
                    text["charJSONs"] = vec![shared; count].into();
                } else {
                    displays.extend(vec![shared; count]);
                }
            }
            Some(serde_json::to_vec(&file).unwrap())
        });
        let path = sample_path(&format!("shared-{count}-{letters}.xs"));
        std::fs::write(&path, bytes).unwrap();
        let mut controller = Controller::new();
        run_action(&mut controller, "open_file", json!({"path": path}))
    };
    open(3, false).unwrap();
    for letters in [false, true] {
        let error = open(50_000, letters).unwrap_err();
        assert!(error.message.contains("too detailed to open"), "{error:?}");
    }
}
