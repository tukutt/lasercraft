//! The order the work is done in: what Run order shows is what the job does,
//! in every mode, and projects saved before there was a choice keep their job.
use crate::support::adapters::invoke;
use lasercraft::{
    Controller,
    automation::run_action,
    job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job,
        prepare_planar_job,
    },
    layer_operations::source_id,
    material_context::{VectorAssignment, VectorOperation},
    model::{Document, ProcessingDocumentOrdering},
    run_order::{PlaceReason, RunOrder, RunOrderMode},
    score::PlanarTranslation,
    session::{SessionOwner, SessionServer},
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
fn act(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments).unwrap()
}

/// Rectangles on layers with lists of operations, some objects with their own
/// settings. Every operation of a layer burns at a power of its own, so that
/// the program itself tells what it does.
fn design(layers: &[&[VectorOperation]], own: &[(u8, VectorOperation)]) -> Document {
    let mut c = Controller::new();
    for index in 0..layers.len() * 2 + own.len() {
        let (column, row) = (index % 8, index / 8);
        c.add_rectangle(20. + 30. * column as f64, 20. + 30. * row as f64, 12., 12.)
            .unwrap();
    }
    let mut d = c.document().clone();
    for (index, binding) in d.processing_settings.iter_mut().enumerate() {
        // Each layer has two objects, one early and one late in the document.
        match own.get(index.wrapping_sub(layers.len() * 2)) {
            Some((layer, operation)) => {
                *binding = powered(binding.shape_id, *layer, 9, *operation);
                binding.follow_layer = false;
            }
            None => {
                let layer = index % layers.len();
                *binding = powered(binding.shape_id, layer as u8 + 1, 1, layers[layer][0]);
            }
        }
    }
    d.layers.clear();
    d.list_layers();
    for (index, operations) in layers.iter().enumerate() {
        let layer = index as u8 + 1;
        for (place, operation) in operations.iter().enumerate().skip(1) {
            d.add_layer_operation(layer, *operation).unwrap();
            let entry = d.layers.iter_mut().find(|e| e.layer == layer).unwrap();
            entry.more[place - 1]
                .settings
                .take_settings(&powered(0, layer, place + 1, *operation));
        }
    }
    d.validate().unwrap();
    d
}
/// Power in tenths of a percent: layer, place, operation.
fn power(layer: u8, place: usize, operation: VectorOperation) -> u32 {
    u32::from(layer) * 100 + place as u32 * 10 + operation as u32 + 1
}
fn powered(id: u64, layer: u8, place: usize, operation: VectorOperation) -> VectorAssignment {
    let mut binding = VectorAssignment::defaults(id);
    let percent = f64::from(power(layer, place, operation)) / 10.;
    binding.layer = layer;
    binding.active_operation = operation;
    binding.score.settings.power_percent = percent;
    binding.cut.settings.power_percent = percent;
    binding.fill.settings.power_percent = percent;
    binding.fill.settings.density_lines_per_cm = 10;
    binding
}

/// The powers the program burns at, in order, repeats left out.
fn burned(gcode: &str) -> Vec<u32> {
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
/// What Run order shows, as the powers the program must then have. Lines that
/// hold the objects with their own settings have those objects' power.
fn shown(d: &Document) -> Vec<u32> {
    let mut powers: Vec<u32> = Vec::new();
    for line in d.work_plan().lines {
        let place = if line.own_settings > 0 {
            9
        } else {
            line.key.number.into()
        };
        let power = power(line.key.layer, place, line.key.operation);
        if powers.last() != Some(&power) {
            powers.push(power);
        }
    }
    powers
}

#[test]
fn what_is_shown_is_what_the_job_does_in_every_mode() {
    use VectorOperation::{Cut, Fill, Score};
    let all = [Score, Fill, Cut];
    let mut seed = 11u32;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    let mut early = 0;
    for round in 0..60 {
        let lists: Vec<Vec<VectorOperation>> = (0..3)
            .map(|_| {
                let several = round % 2 == 0;
                let count = if several { 1 + pick(3) } else { 1 };
                (0..count).map(|_| all[pick(3)]).collect()
            })
            .collect();
        let lists: Vec<&[VectorOperation]> = lists.iter().map(Vec::as_slice).collect();
        // Own settings that differ from the layer's first operation.
        let own: Vec<_> = (1..=3u8)
            .filter_map(|layer| {
                let operation = all[pick(3)];
                (pick(2) == 0 && operation != lists[usize::from(layer) - 1][0])
                    .then_some((layer, operation))
            })
            .collect();
        let mut d = design(&lists, &own);
        for move_layer in 0..pick(3) {
            d.layers.rotate_left(move_layer);
        }
        let check = |d: &Document| {
            let job = prepare_ordinary_planar_job(d, context()).unwrap();
            assert!(job.processing.vector_execution_plan.is_some() || lists.concat() == [Fill; 3]);
            assert_eq!(
                burned(&job.gcode),
                shown(d),
                "{lists:?} {own:?} {:?}",
                d.run_order
            );
            let plan = d.work_plan();
            assert_eq!(plan.steps.len(), 1);
            plan
        };
        let plan = check(&d);
        assert_eq!(plan.mode, RunOrderMode::Automatic);
        let cuts: Vec<bool> = plan.lines.iter().map(|line| line.cuts()).collect();
        assert!(cuts.is_sorted(), "cuts last: {cuts:?}");
        // In the automatic order, the diagnostic job does the same.
        let other = prepare_planar_job(&d, context()).unwrap();
        assert_eq!(burned(&other.gcode), shown(&d));

        let mut before = d.clone();
        before.run_order = None;
        let plan = check(&before);
        assert_eq!(plan.mode, RunOrderMode::Earlier);
        early += usize::from(plan.lines.iter().any(|line| line.cuts_before.is_some()));
        // Taken over by hand it is the same job.
        let same = prepare_ordinary_planar_job(&before, context()).unwrap();
        before.set_run_order(false);
        check(&before);
        let kept = prepare_ordinary_planar_job(&before, context()).unwrap();
        assert_eq!(kept.gcode, same.gcode);

        let count = plan.lines.len();
        for _ in 0..3 {
            let (from, to) = (1 + pick(count), 1 + pick(count));
            let moved = d.work_plan().lines[from - 1].key;
            d.move_work_line(from, to).unwrap();
            assert_eq!(d.work_plan().lines[to - 1].key, moved);
            check(&d);
        }
    }
    assert!(early > 10, "the earlier order cut early only {early} times");
}

/// An ordering of single objects, set by automation, goes on as it did.
#[test]
fn orderings_of_single_objects_are_shown_as_they_run() {
    use VectorOperation::{Cut, Score};
    let mut d = design(&[&[Cut], &[Score]], &[(1, Score)]);
    d.processing_ordering = ProcessingDocumentOrdering::StableLayerPriority;
    d.planning_assignments = (d.shapes.iter())
        .map(|shape| lasercraft::model::PlanningAssignment {
            shape_id: shape.id(),
            layer_id: 1,
            priority_id: -(shape.id() as i32),
        })
        .collect();
    d.validate().unwrap();
    let job = prepare_ordinary_planar_job(&d, context()).unwrap();
    assert_eq!(burned(&job.gcode), shown(&d));
    assert_eq!(d.work_plan().mode, RunOrderMode::Earlier);
    // Moving a line leaves it, in the same edit.
    d.move_work_line(1, 2).unwrap();
    assert_eq!(
        d.processing_ordering,
        ProcessingDocumentOrdering::DocumentOrder
    );
    let job = prepare_ordinary_planar_job(&d, context()).unwrap();
    assert_eq!(burned(&job.gcode), shown(&d));

    let mut d = design(&[&[Cut]], &[(1, Score)]);
    d.processing_ordering = ProcessingDocumentOrdering::AutoContainedNearby;
    assert_eq!(shown(&d), [power(1, 9, Score), power(1, 1, Cut)]);
}

#[test]
fn each_step_does_its_own_lines_when_a_layer_is_split_over_steps() {
    use VectorOperation::{Cut, Score};
    let mut c = Controller::new();
    c.load_json(
        &design(&[&[Score, Cut], &[Score], &[Score]], &[])
            .to_json()
            .unwrap(),
    )
    .unwrap();
    act(&mut c, "set_tool", json!({"tool":"pen","layer":2}));
    act(&mut c, "set_tool", json!({"tool":"fine_blade","layer":3}));
    let order = act(&mut c, "run_order", json!({}));
    let told: Vec<_> = (order["lines"].as_array().unwrap().iter())
        .map(|line| {
            let text = |key: &str| line[key].as_str().unwrap().to_owned();
            (
                text("name"),
                text("work"),
                text("reason"),
                line["step"].as_u64().unwrap(),
            )
        })
        .collect();
    let line = |name: &str, work: &str, reason: &str, step| {
        (name.to_owned(), work.to_owned(), reason.to_owned(), step)
    };
    assert_eq!(
        told,
        [
            line("Layer 1", "Score", "layer_order", 1),
            line("Layer 2", "Draw", "before_cuts", 1),
            line("Layer 1", "Cut", "cuts_last", 2),
            line("Layer 3", "Cut", "cuts_last", 2),
        ]
    );
    assert_eq!(order["steps"][1]["fit"], json!(["fine_blade"]));
    let d = c.document();
    let steps = d.tool_steps();
    let programs: Vec<_> = (steps.iter())
        .map(|step| {
            let job = prepare_ordinary_planar_job(&d.for_runs(&step.runs), context()).unwrap();
            let objects: std::collections::BTreeSet<u64> = (job.motion_line_metadata.iter())
                .map(|line| line.object_id)
                .collect();
            (burned(&job.gcode), objects.into_iter().collect::<Vec<_>>())
        })
        .collect();
    assert_eq!(programs[0].0, [power(1, 1, Score)]);
    assert_eq!(programs[1].0, [power(1, 2, Cut)]);
    assert_eq!(
        (&programs[0].1[..], &programs[1].1[..]),
        (&[1, 2, 4, 5][..], &[1, 3, 4, 6][..])
    );
}

/// A layer with a picture goes out where its line is, not always first.
#[test]
fn images_are_a_line_that_can_be_moved() {
    let mut c = Controller::new();
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/run-order.png");
    let picture = image::GrayImage::from_pixel(16, 16, image::Luma([0]));
    picture.save(&path).unwrap();
    let image = act(&mut c, "import_bitmap_file", json!({"path":path}));
    let image = image["id"].as_u64().unwrap();
    c.add_rectangle(20., 20., 12., 12.).unwrap();
    let order = |c: &Controller| -> Vec<u64> {
        let job = prepare_ordinary_planar_job(c.document(), context()).unwrap();
        let mut ids: Vec<u64> = (job.motion_line_metadata.iter())
            .map(|line| source_id(line.object_id))
            .collect();
        ids.dedup();
        ids
    };
    let square = image + 1;
    assert_eq!(order(&c), [image, square]);
    let reply = act(&mut c, "move_run_order_line", json!({"line":1,"to":2}));
    assert_eq!(reply["run_order"]["mode"], "manual");
    assert_eq!(reply["run_order"]["lines"][1]["name"], "Images");
    assert_eq!(order(&c), [square, image]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_order_is_saved_undone_and_never_changed_by_opening() {
    use VectorOperation::{Cut, Score};
    let mut c = Controller::new();
    assert_eq!(
        c.document().run_order,
        Some(RunOrder::Automatic),
        "a new project"
    );
    act(&mut c, "add_sheet", json!({}));
    assert_eq!(c.document().run_order, Some(RunOrder::Automatic));

    let mut old = design(&[&[Cut], &[Score]], &[]);
    old.run_order = None;
    let json = old.to_json().unwrap();
    assert!(
        !String::from_utf8(json.clone())
            .unwrap()
            .contains("run_order")
    );
    c.load_json(&json).unwrap();
    let job = |c: &Controller| {
        let job = prepare_ordinary_planar_job(c.document(), context()).unwrap();
        burned(&job.gcode)
    };
    let (cut, score) = (power(1, 1, Cut), power(2, 1, Score));
    assert_eq!(
        (c.document().run_order.clone(), job(&c)),
        (None, vec![cut, score])
    );
    // Other edits do not convert it either.
    act(&mut c, "move_layer", json!({"layer":2,"position":0}));
    assert_eq!(
        (c.document().run_order.clone(), job(&c)),
        (None, vec![score, cut])
    );
    act(&mut c, "undo", json!({}));
    let order = act(&mut c, "run_order", json!({}));
    assert_eq!(
        (&order["mode"], &order["lines"][0]["cuts_before"]),
        (&json!("earlier"), &json!(2))
    );

    act(&mut c, "set_run_order", json!({"mode":"automatic"}));
    assert_eq!(job(&c), [score, cut]);
    assert_eq!(
        c.document().work_plan().lines[1].reason,
        Some(PlaceReason::CutsLast)
    );
    act(&mut c, "move_run_order_line", json!({"line":2,"to":1}));
    assert_eq!(job(&c), [cut, score]);
    // By hand, the layer list no longer decides.
    act(&mut c, "move_layer", json!({"layer":2,"position":0}));
    assert_eq!(job(&c), [cut, score]);
    let saved = c.document().to_json().unwrap();
    for expected in [
        vec![cut, score],
        vec![cut, score],
        vec![score, cut],
        vec![cut, score],
    ] {
        assert_eq!(job(&c), expected);
        act(&mut c, "undo", json!({}));
    }
    c.load_json(&saved).unwrap();
    assert_eq!(
        (c.document().run_order_mode(), job(&c)),
        (RunOrderMode::Manual, vec![cut, score])
    );
    for bad in [json!({"line":0,"to":1}), json!({"line":1,"to":3})] {
        assert!(run_action(&mut c, "move_run_order_line", bad).is_err());
    }
}

#[test]
fn the_command_line_and_mcp_read_and_change_the_order() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let old = design(&[&[VectorOperation::Cut], &[VectorOperation::Score]], &[]);
    let guarded = |mut request: Value, flat: bool| {
        let metadata = handle.metadata();
        let guards = if flat {
            &mut request["arguments"]
        } else {
            &mut request
        };
        guards["expected_document_id"] = json!(metadata.document_id);
        guards["expected_revision"] = json!(metadata.revision);
        request
    };
    let cli = |line: Value| {
        let stream = ["--socket", socket, "api", "stream"];
        let reply = invoke(env!("CARGO_BIN_EXE_lasercraft-cli"), &stream, &[line]).remove(0);
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    };
    cli(guarded(
        json!({"action":"load_json","arguments":{"document":old}}),
        false,
    ));
    let order = cli(json!({"action":"run_order","arguments":{}}));
    assert_eq!(order["mode"], "automatic", "{order}");
    assert_eq!(order["lines"][0]["name"], "Layer 2");
    let moved = json!({"action":"move_run_order_line","arguments":{"line":2,"to":1}});
    let moved = cli(guarded(moved, false));
    assert_eq!(moved["run_order"]["lines"][0]["cuts_before"], 2, "{moved}");

    let call =
        |id: u32, call: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":call});
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"order-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            call(2, json!({"name":"run_order","arguments":{}})),
            call(
                3,
                guarded(
                    json!({"name":"set_run_order","arguments":{"mode":"automatic"}}),
                    true,
                ),
            ),
        ],
    );
    let result = |index: usize| &mcp[index]["result"]["structuredContent"]["result"];
    assert_eq!(result(1)["mode"], "manual", "{mcp:?}");
    assert_eq!(
        result(2)["run_order"]["lines"][0]["name"],
        "Layer 2",
        "{mcp:?}"
    );
    assert_eq!(handle.document().run_order, Some(RunOrder::Automatic));
}
