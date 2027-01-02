//! Several operations on one layer: the emitted job, Preview's lines, the
//! colour's default and the command line all follow the same list.
use crate::raster_job::gcode_runs;
use crate::support::adapters::invoke;
use lasercraft::{
    Controller,
    automation::run_action,
    job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, PreparedPlanarJob,
        prepare_ordinary_planar_job, prepare_planar_job,
    },
    layer_operations::source_id,
    material_context::VectorOperation,
    model::Document,
    processing::compile_processing_document,
    score::PlanarTranslation,
    session::{SessionOwner, SessionServer},
    shared_edges::cut_preview,
};
use serde_json::{Value, json};

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    }
}
fn set(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments).unwrap()
}
/// The powers the job burns at, in order, repeats left out.
fn powers(gcode: &str) -> Vec<u32> {
    let mut found: Vec<u32> = Vec::new();
    for line in gcode.lines().filter(|line| line.starts_with("G1")) {
        if let Some((_, rest)) = line.split_once('S') {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let power = digits.parse().unwrap();
            if power != 0 && found.last() != Some(&power) {
                found.push(power);
            }
        }
    }
    found
}
/// The job as Process makes it, checked against the diagnostic one.
fn job(document: &Document) -> PreparedPlanarJob {
    let ordinary = prepare_ordinary_planar_job(document, context()).unwrap();
    assert!(ordinary.processing.vector_execution_plan.is_some());
    let diagnostic = prepare_planar_job(document, context()).unwrap();
    assert_eq!(powers(&ordinary.gcode), powers(&diagnostic.gcode));
    ordinary
}
fn power(operation: &str) -> u32 {
    match operation {
        "score" => 110,
        "fill" => 220,
        _ => 330,
    }
}
/// Gives layer 1 these operations: Score at 11 %, Engrave at 22 %, Cut at 33 %.
fn list(c: &mut Controller, order: &[&str]) {
    for (index, operation) in order.iter().enumerate() {
        if index > 0 {
            set(
                c,
                "add_layer_operation",
                json!({"layer":1,"operation":operation}),
            );
        }
        let percent = f64::from(power(operation)) / 10.;
        set(
            c,
            "set_layer",
            json!({"layer":1,"number":index + 1,"operation":operation,
                *operation:{"power_percent":percent,"speed_mm_s":100}}),
        );
    }
}
fn square() -> Controller {
    let mut c = Controller::new();
    c.add_rectangle(50., 50., 20., 20.).unwrap();
    c
}

#[test]
fn the_job_runs_the_list_in_order_whatever_it_is() {
    for order in [
        ["fill", "score", "cut"],
        ["cut", "fill", "score"],
        ["score", "cut", "fill"],
    ] {
        let mut c = square();
        // Kept by hand, where the automatic order would cut last.
        set(&mut c, "set_run_order", json!({"mode":"manual"}));
        list(&mut c, &order);
        let job = job(c.document());
        assert_eq!(powers(&job.gcode), order.map(power), "{order:?}");
        // Attribution names the one object there is.
        assert!((job.motion_line_metadata.iter()).all(|line| line.object_id == 1));
        let reply = set(&mut c, "prepare_job", json!({ "context": context() }));
        let summary = &reply["summary"];
        assert_eq!(summary["object_count"], 1, "{summary}");
        assert_eq!(summary["ordered_object_ids"], json!([1]));
        assert_eq!(summary["fill"][0]["source_id"], 1);
    }
}

/// Each operation burns exactly what a job with that operation alone burns.
#[test]
fn every_operation_burns_as_it_would_alone() {
    let mut c = square();
    list(&mut c, &["fill", "cut"]);
    let both = job(c.document()).gcode;
    let alone = |operation: &str| {
        let mut c = square();
        list(&mut c, &[operation]);
        job(c.document()).gcode
    };
    let burned = |gcode: &str, power: u32| -> Vec<_> {
        (gcode_runs(gcode).into_iter())
            .filter(|run| u32::from(run.3) == power)
            .collect()
    };
    let rows = burned(&both, 220);
    assert!(rows.len() > 50);
    assert_eq!(rows, burned(&alone("fill"), 220));
    // The whole Cut section is the same, line for line.
    let section = |gcode: &str| {
        let from = gcode.rfind("LASER VECTOR START").unwrap();
        gcode[from..].to_owned()
    };
    assert_eq!(section(&both), section(&alone("cut")));

    // Preview draws the same lines, on the object itself.
    let compiled =
        compile_processing_document(c.document(), PlanarTranslation::explicit_offline(0., 0.))
            .unwrap();
    assert_eq!((compiled.items.len(), compiled.fill_items.len()), (1, 1));
    let lines = cut_preview(&compiled).unwrap();
    assert_eq!(source_id(lines[0].object_id), 1);
    assert_eq!(lines[0].cut[0].len(), 5);
}

#[test]
fn switches_own_settings_and_order_between_layers_are_kept() {
    let mut c = Controller::new();
    for x in [50., 90., 130.] {
        c.add_rectangle(x, 50., 20., 20.).unwrap();
    }
    list(&mut c, &["fill", "cut"]);
    // Object 2 on its own settings, object 3 on a layer that runs first.
    let targets = |id: u64| json!([{"kind":"shape","id":id}]);
    set(
        &mut c,
        "set_targets_layer",
        json!({"targets":targets(3),"layer":4}),
    );
    // It brought the list along; there it only scores.
    set(
        &mut c,
        "remove_layer_operation",
        json!({"layer":4,"number":2}),
    );
    set(
        &mut c,
        "set_layer",
        json!({"layer":4,"operation":"score","score":{"power_percent":44}}),
    );
    set(&mut c, "move_layer", json!({"layer":4,"position":0}));
    let runs = |c: &Controller| -> Vec<(u64, u32)> {
        let job = job(c.document());
        let lines: Vec<_> = job.gcode.lines().collect();
        let mut found: Vec<(u64, u32)> = Vec::new();
        for entry in &job.motion_line_metadata {
            let line = lines[entry.line_number as usize - 1];
            if let Some((_, rest)) = line.split_once('S')
                && line.starts_with("G1")
            {
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                let run = (entry.object_id, digits.parse().unwrap());
                if run.1 != 0 && !found.contains(&run) {
                    found.push(run);
                }
            }
        }
        found
    };
    let mut expected = vec![(3, 440), (1, 220), (2, 220), (1, 330), (2, 330)];
    let mut found = runs(&c);
    found[3..].sort_unstable();
    assert_eq!(
        found, expected,
        "the layer above scores before the engraving"
    );

    let mut own = c.document().clone();
    own.processing_settings[1].follow_layer = false;
    own.processing_settings[1].active_operation = VectorOperation::Score;
    own.processing_settings[1].score.settings.power_percent = 55.;
    own.validate().unwrap();
    c.load_json(&serde_json::to_vec(&own).unwrap()).unwrap();
    expected = vec![(3, 440), (1, 220), (2, 550), (1, 330)];
    let mut found = runs(&c);
    found.sort_by_key(|run| run.1 == 330);
    assert_eq!(found, expected, "own settings run once");

    set(
        &mut c,
        "set_layer",
        json!({"layer":1,"number":1,"output":false}),
    );
    assert_eq!(runs(&c), [(3, 440), (2, 550), (1, 330)]);
    set(
        &mut c,
        "set_layer",
        json!({"layer":1,"number":2,"output":false}),
    );
    assert_eq!(
        runs(&c),
        [(3, 440)],
        "every operation off: the layer is off"
    );
}

/// Two passes asked for as two operations are both cut with Shared edges on,
/// and an operation's outline never shortens another one's leads.
#[test]
fn shared_edges_and_leads_keep_operations_apart() {
    let mut c = square();
    list(&mut c, &["cut", "cut"]);
    for number in [1, 2] {
        set(
            &mut c,
            "set_layer",
            json!({"layer":1,"number":number,"cut":{"shared_edges_enabled":true}}),
        );
    }
    let shared = job(c.document());
    assert_eq!(shared.shared_edges_mm, 0.);
    for number in [1, 2] {
        set(
            &mut c,
            "set_layer",
            json!({"layer":1,"number":number,"cut":{"shared_edges_enabled":false,"leads_enabled":true}}),
        );
    }
    let both = job(c.document());
    assert!(both.lead_crossings.is_empty());
    set(
        &mut c,
        "remove_layer_operation",
        json!({"layer":1,"number":2}),
    );
    let one = job(c.document());
    let moves = |job: &PreparedPlanarJob| job.gcode.matches("\nG1X").count();
    assert_eq!(moves(&one), 6);
    assert_eq!(moves(&both), 2 * moves(&one));
}

#[test]
fn refusals_name_the_object_and_automatic_order_is_refused() {
    let mut c = square();
    list(&mut c, &["score", "cut"]);
    let mut deep = c.document().clone();
    deep.layers[0].more[0]
        .settings
        .cut
        .settings
        .cut_options
        .focus_offset_mm = -12.;
    let error = prepare_ordinary_planar_job(&deep, context()).unwrap_err();
    assert!(error.to_string().contains("object #1 "), "{error}");
    for (action, arguments) in [
        ("add_layer_operation", json!({"layer":1,"operation":"info"})),
        ("add_layer_operation", json!({"layer":2,"operation":"cut"})),
        ("set_layer", json!({"layer":1,"number":3,"output":false})),
        (
            "set_layer",
            json!({"layer":1,"number":2,"operation":"info"}),
        ),
        ("set_layer", json!({"layer":1,"operation":"info"})),
        ("remove_layer_operation", json!({"layer":1,"number":0})),
        ("move_layer_operation", json!({"layer":1,"number":1,"to":3})),
    ] {
        let before = c.document().clone();
        assert!(
            run_action(&mut c, action, arguments.clone()).is_err(),
            "{arguments}"
        );
        assert_eq!(c.document(), &before);
    }
    let mut document = c.document().clone();
    document.processing_ordering =
        lasercraft::model::ProcessingDocumentOrdering::AutoContainedNearby;
    let start = lasercraft::automatic_vector_ordering::GridPoint { x_um: 0, y_um: 0 };
    assert!(lasercraft::automatic_vector_mapping::prepare(&document, context(), start).is_err());
}

/// The whole list is the colour's default, survives undo and a saved project,
/// and a project without one is saved as before.
#[test]
fn defaults_undo_and_files_keep_the_list() {
    let mut c = square();
    let plain = c.project_bytes().unwrap();
    list(&mut c, &["fill", "cut"]);
    let listed = c.document().layers.clone();
    assert!(c.save_layer_default(1).unwrap());
    let bytes = c.project_bytes().unwrap();
    let mut again = Controller::new();
    again.load_project_bytes(&bytes).unwrap();
    assert_eq!(again.document(), c.document());

    let mut other = c.application_peer();
    other.add_rectangle(10., 10., 20., 20.).unwrap();
    assert_eq!(other.document().layers, listed, "drawn");
    let other_square = |c: &mut Controller, layer: u8| {
        c.on_layer(Some(layer), |c| c.add_rectangle(10., 10., 20., 20.))
            .unwrap()
    };
    let mut moved = c.application_peer();
    let id = other_square(&mut moved, 5);
    set(
        &mut moved,
        "set_targets_layer",
        json!({"targets":[{"kind":"shape","id":id}],"layer":1}),
    );
    moved.remove_layer(5).unwrap();
    assert_eq!(moved.document().layers, listed, "moved");
    set(
        &mut moved,
        "remove_layer_operation",
        json!({"layer":1,"number":2}),
    );
    set(&mut moved, "reset_layer", json!({"layer":1}));
    assert_eq!(moved.document().layers, listed, "reset");
    set(&mut c, "clear_layer_default", json!({"layer":1}));
    set(&mut c, "reset_layer", json!({"layer":1}));
    assert!(c.document().layers[0].more.is_empty());

    while c.undo() {}
    c.redo();
    assert_eq!(c.project_bytes().unwrap(), plain);
    let json = serde_json::to_string(c.document()).unwrap();
    assert!(!json.contains("first_output") && !json.contains("several_operations"));
}

#[test]
fn the_cli_edits_the_list() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    handle.add_rectangle(50., 50., 20., 20.).unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let call = |action: &str, arguments: Value| {
        let metadata = handle.metadata();
        let request = json!({
            "action":action,"arguments":arguments,
            "expected_document_id":metadata.document_id,"expected_revision":metadata.revision,
        });
        let socket = server.socket_path().to_str().unwrap();
        invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[request],
        )
        .remove(0)
    };
    let added = call("add_layer_operation", json!({"layer":1,"operation":"cut"}));
    assert_eq!(added["ok"], true, "{added}");
    let moved = call("move_layer_operation", json!({"layer":1,"number":2,"to":1}));
    let row = &moved["result"]["layers"][0];
    assert_eq!(row["settings"]["active_operation"], "cut", "{moved}");
    assert_eq!(row["more"].as_array().unwrap().len(), 1);
    let refused = call("remove_layer_operation", json!({"layer":1,"number":5}));
    assert_eq!(refused["ok"], false);
    assert_eq!(handle.document().layers[0].operation_count(), 2);
}

/// What each object burns, by the powers of `list`.
fn burned(c: &Controller) -> Vec<(u64, VectorOperation)> {
    let output = c.document().for_output().unwrap();
    (output.output_shapes(lasercraft::output::OutputScope::PRIMARY))
        .map(|shape| {
            let binding = output.vector_assignment(shape.id()).unwrap();
            (source_id(shape.id()), binding.active_operation)
        })
        .collect()
}

/// Pasted artwork burns what it burned where it was copied, and leaves what
/// is already there alone, whichever of the two has the list.
#[test]
fn pasting_never_adds_or_loses_an_operation() {
    use VectorOperation::{Cut, Score};
    use lasercraft::{clipboard::PastePlacement, composition::SelectionTarget};
    let copy = |c: &mut Controller| {
        c.copy_fragment(&[SelectionTarget::Shape { id: 1 }])
            .unwrap()
    };
    let paste = |c: &mut Controller, fragment: &_| {
        let guard = c.clipboard_guard().unwrap();
        c.paste_fragment(fragment, PastePlacement::Ordinary, &guard)
    };
    let mut listed = square();
    set(
        &mut listed,
        "add_layer_operation",
        json!({"layer":1,"operation":"cut"}),
    );

    // Onto a sheet whose layer 1 only scores: another colour, with its list.
    let mut plain = square();
    let fragment = copy(&mut listed);
    paste(&mut plain, &fragment).unwrap();
    let mut found = burned(&plain);
    found.sort_by_key(|run| run.0);
    assert_eq!(found, [(1, Score), (2, Score), (2, Cut)]);
    assert_ne!(plain.document().vector_assignment(2).unwrap().layer, 1);
    assert!(plain.undo());
    assert_eq!(burned(&plain), [(1, Score)]);

    // The other way round: the pasted square is still only scored.
    let mut target = square();
    set(
        &mut target,
        "add_layer_operation",
        json!({"layer":1,"operation":"cut"}),
    );
    let fragment = copy(&mut square());
    paste(&mut target, &fragment).unwrap();
    assert_eq!(burned(&target), [(1, Score), (2, Score), (1, Cut)]);

    // The same list: one layer, as with a single operation.
    let fragment = copy(&mut listed);
    paste(&mut listed, &fragment).unwrap();
    assert_eq!(listed.document().layers.len(), 1);
    assert_eq!(
        burned(&listed),
        [(1, Score), (2, Score), (1, Cut), (2, Cut)]
    );

    // Every colour in use: refused, with nothing changed.
    let mut full = square();
    for layer in 2..=16 {
        full.on_layer(Some(layer), |c| c.add_rectangle(10., 10., 5., 5.))
            .unwrap();
    }
    let before = full.document().clone();
    let error = paste(&mut full, &fragment).unwrap_err();
    assert!(error.to_string().contains("no colour is free"), "{error}");
    assert_eq!(full.document(), &before);
}

/// The labels and samples of a test, and a generator's parts, run their own
/// operation, not the list of the layer they land on.
#[test]
fn tests_and_generators_do_not_take_a_layers_list() {
    let mut c = square();
    set(
        &mut c,
        "set_layer",
        json!({"layer":1,"score":{"power_percent":50,"speed_mm_s":150}}),
    );
    set(
        &mut c,
        "add_layer_operation",
        json!({"layer":1,"operation":"cut"}),
    );
    let epoch = c.vector_state().selection_epoch;
    let added = c
        .create_detail_test(&Default::default(), None, epoch)
        .unwrap();
    let runs = burned(&c);
    assert_eq!(runs.len(), 2 + added.len(), "each of them once");
    let extra = |run: &&(u64, VectorOperation)| run.1 == VectorOperation::Cut;
    assert_eq!(runs.iter().filter(extra).count(), 1);
}
