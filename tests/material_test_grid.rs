//! Material test grids: one undoable edit through the controller and the
//! adapters, and per-cell powers and speeds in the prepared job.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    material_context::VectorOperation,
    material_test::{LABEL_SETTINGS, MaterialTestGrid, TestOperation},
    model::{Document, Point, Shape},
    score::PlanarTranslation,
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29., 0.),
        manual_distance_mm: Some(10.),
    }
}

#[test]
fn grid_is_one_selected_undo_step_and_its_job_carries_each_cells_settings() {
    let mut c = Controller::new();
    let grid = MaterialTestGrid::default();
    let ids = c
        .create_material_test_grid(&grid, None, c.vector_state().selection_epoch)
        .unwrap();
    assert_eq!(ids.len(), 25 + 13);
    let state = c.vector_state();
    assert_eq!(state.selection_targets.len(), ids.len());
    // Centred on the 300 × 300 mm canvas.
    let bounds = c.targets_bounds(&state.selection_targets).unwrap();
    assert!(
        (bounds.x + bounds.width / 2. - 150.).abs() < 1e-6,
        "{bounds:?}"
    );
    assert!(
        (bounds.y + bounds.height / 2. - 150.).abs() < 1e-6,
        "{bounds:?}"
    );

    let document = c.document();
    let cell = document.vector_assignment(ids[1]).unwrap();
    assert_eq!(cell.active_operation, VectorOperation::Score);
    assert_eq!(
        (
            cell.score.settings.power_percent,
            cell.score.settings.speed_mm_s
        ),
        (33., 300.)
    );
    assert_eq!(
        document.vector_assignment(ids[30]).unwrap().score.settings,
        LABEL_SETTINGS
    );

    let gcode = c.prepare_job(context()).unwrap().gcode;
    for power in [10, 33, 55, 78, 100] {
        for speed in [10, 83, 155, 228, 300] {
            let settings = format!("S{}F{}\n", power * 10, speed * 60);
            assert!(gcode.contains(&settings), "missing{settings}");
        }
    }
    assert!(gcode.contains("S500F9000"), "labels at 50 % and 150 mm/s");

    assert!(c.undo());
    assert!(c.document().shapes.is_empty());

    let mut engrave = MaterialTestGrid {
        operation: TestOperation::Fill,
        ..grid
    };
    (engrave.columns.count, engrave.rows.count) = (2, 2);
    c.create_material_test_grid(&engrave, None, c.vector_state().selection_epoch)
        .unwrap();
    let gcode = c.prepare_job(context()).unwrap().gcode;
    assert!(gcode.contains("S500F9000"), "labels stay scored");
}

#[test]
fn grid_refuses_a_position_or_size_off_the_canvas() {
    let mut c = Controller::new();
    let epoch = c.vector_state().selection_epoch;
    let error = c
        .create_material_test_grid(
            &MaterialTestGrid::default(),
            Some(Point { x: 250., y: 10. }),
            epoch,
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "The test doesn't fit on the canvas at that position"
    );
    let mut large = MaterialTestGrid::default();
    large.columns.count = 20;
    large.columns.spacing_mm = 10.;
    let error = c
        .create_material_test_grid(&large, None, epoch)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("doesn't fit on the 300 × 300 mm canvas"),
        "{error}"
    );
    assert!(c.document().shapes.is_empty());
}

#[test]
fn grid_refuses_cleanly_when_shape_ids_run_out() {
    let document = Document {
        shapes: vec![Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: u64::MAX - 1,
            x: 10.,
            y: 10.,
            width: 5.,
            height: 5.,
        }],
        ..Document::default()
    }
    .with_vector_bindings();
    let mut c = Controller::new();
    c.load_json(&document.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    let error = c
        .create_material_test_grid(
            &MaterialTestGrid::default(),
            None,
            c.vector_state().selection_epoch,
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "Shape IDs exhausted");
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
}

#[test]
fn cli_and_mcp_create_test_grids_with_guards() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (_, state, metadata) = handle.editor_snapshot();
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[json!({
            "action":"create_material_test_grid",
            "arguments":{"position":{"x":10,"y":10},"expected_selection_epoch":state.selection_epoch},
            "expected_document_id":metadata.document_id,
            "expected_revision":metadata.revision,
        })],
    );
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    assert_eq!(cli[0]["result"]["ids"].as_array().unwrap().len(), 38);
    assert_eq!(handle.document().shapes.len(), 38);

    let (_, state, metadata) = handle.editor_snapshot();
    let arguments = json!({
        "grid":{
            "operation":"cut","title":"Cut test",
            "columns":{"parameter":"passes","min":1,"max":3,"count":3,"spacing_mm":2},
            "rows":{"parameter":"speed","min":5,"max":15,"count":2,"spacing_mm":2},
            "base":{"power_percent":100,"speed_mm_s":10,"passes":1}
        },
        "position":{"x":150,"y":150},
        "expected_selection_epoch":state.selection_epoch,
        "expected_document_id":metadata.document_id,
        "expected_revision":metadata.revision,
    });
    let mut refused = arguments.clone();
    refused["grid"]["columns"]["max"] = json!(12);
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test-grid","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_material_test_grid","arguments":refused}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"create_material_test_grid","arguments":arguments}}),
        ],
    );
    assert_eq!(mcp[1]["result"]["isError"], true, "{mcp:?}");
    assert!(
        mcp[1]
            .to_string()
            .contains("Passes must be between 1 and 10"),
        "{mcp:?}"
    );
    let ids = mcp[2]["result"]["structuredContent"]["result"]["ids"]
        .as_array()
        .unwrap_or_else(|| panic!("{mcp:?}"));
    assert_eq!(ids.len(), 6 + 8);
    let document = handle.document();
    let last_cell = document
        .vector_assignment(ids[5].as_u64().unwrap())
        .unwrap();
    assert_eq!(last_cell.active_operation, VectorOperation::Cut);
    assert_eq!(last_cell.cut.settings.passes, 3);
    assert_eq!(last_cell.cut.settings.speed_mm_s, 5.);
    assert_eq!(
        handle.editor_snapshot().1.selection_targets,
        ids.iter()
            .map(|id| SelectionTarget::Shape {
                id: id.as_u64().unwrap()
            })
            .collect::<Vec<_>>()
    );
}

#[test]
fn focus_test_through_the_cli_writes_one_z_per_cell() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (_, state, metadata) = handle.editor_snapshot();
    let grid = json!({
        "operation":"cut","title":"Focus test",
        "columns":{"parameter":"focus","min":-1,"max":1,"count":3,"spacing_mm":2},
        "rows":{"parameter":"power","min":80,"max":80,"count":1,"spacing_mm":2},
        "base":{"power_percent":80,"speed_mm_s":10,"passes":1}
    });
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[json!({
            "action":"create_material_test_grid",
            "arguments":{"grid":grid,"expected_selection_epoch":state.selection_epoch},
            "expected_document_id":metadata.document_id,
            "expected_revision":metadata.revision,
        })],
    );
    assert_eq!(cli[0]["ok"], true, "{cli:?}");
    let ids = cli[0]["result"]["ids"].as_array().unwrap();
    let document = handle.document();
    let offsets: Vec<_> = ids[..3]
        .iter()
        .map(|id| {
            let cell = document.vector_assignment(id.as_u64().unwrap()).unwrap();
            assert_eq!(cell.active_operation, VectorOperation::Cut);
            cell.cut.settings.cut_options.focus_offset_mm
        })
        .collect();
    assert_eq!(offsets, [-1., 0., 1.]);

    // The cells' Z is the Distance (10 mm) plus each offset.
    let mut c = Controller::new();
    let grid: MaterialTestGrid = serde_json::from_value(grid).unwrap();
    c.create_material_test_grid(&grid, None, c.vector_state().selection_epoch)
        .unwrap();
    let gcode = c.prepare_job(context()).unwrap().gcode;
    for z in ["G0Z9.000\n", "G0Z10.000\n", "G0Z11.000\n"] {
        assert!(gcode.contains(z), "missing {z}");
    }
}

/// Each engraved cell burns its rows at its own spacing: 11.49 mm high cells at
/// 10 and 20 lines per cm have rows 1 mm and 0.5 mm apart.
#[test]
fn density_test_spaces_the_engraved_rows_of_each_cell() {
    for operation in ["fill", "bitmap"] {
        let grid: MaterialTestGrid = serde_json::from_value(json!({
            "operation":operation,"title":"",
            "columns":{"parameter":"density","min":10,"max":20,"count":2,"spacing_mm":5},
            "rows":{"parameter":"power","min":20,"max":20,"count":1,"spacing_mm":2},
            "base":{"power_percent":20,"speed_mm_s":100,"passes":1}
        }))
        .unwrap();
        let mut c = Controller::new();
        let ids = c
            .create_material_test_grid(&grid, None, c.vector_state().selection_epoch)
            .unwrap();
        let cells: Vec<_> = ids[..2]
            .iter()
            .map(|id| {
                let shapes = &c.document().shapes;
                shapes.iter().find(|s| s.id() == *id).unwrap().bounds()
            })
            .collect();
        let gcode = c.prepare_job(context()).unwrap().gcode;
        for (&(x, y, width, height), (pitch, count)) in cells.iter().zip([(1., 12), (0.5, 23)]) {
            // The job places the canvas 29 mm to the left (see `context`).
            let rows = burned_rows(&gcode, x - 29. + width / 2., y - 0.001..y + height);
            assert_eq!(rows.len(), count, "{operation}: {rows:?}");
            for pair in rows.windows(2) {
                assert!(
                    (pair[1] - pair[0] - pitch).abs() < 0.0015,
                    "{operation}: {rows:?}"
                );
            }
        }
    }
}

/// The Y of every powered horizontal move that crosses `x` inside `range`.
fn burned_rows(gcode: &str, x: f64, range: std::ops::Range<f64>) -> Vec<f64> {
    let (mut at, mut power, mut relative) = ((0., 0.), 0., false);
    let mut rows = Vec::new();
    for line in gcode.lines() {
        match line.trim() {
            "G90" => relative = false,
            "G91" => relative = true,
            _ => {}
        }
        if !line.starts_with("G0") && !line.starts_with("G1") {
            continue;
        }
        let value = |axis: char| {
            let rest = &line[line.find(axis)? + 1..];
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                .unwrap_or(rest.len());
            rest[..end].parse::<f64>().ok()
        };
        let base = if relative { at } else { (0., 0.) };
        let to = (
            value('X').map_or(at.0, |v| v + base.0),
            value('Y').map_or(at.1, |v| v + base.1),
        );
        power = value('S').unwrap_or(power);
        let crosses = at.0.min(to.0) < x && x <= at.0.max(to.0);
        if line.starts_with("G1") && power > 0. && crosses && range.contains(&to.1) {
            rows.push(to.1);
        }
        at = to;
    }
    rows.sort_by(f64::total_cmp);
    rows
}

#[test]
fn bitmap_test_through_mcp_engraves_black_squares_at_each_setting() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (_, state, metadata) = handle.editor_snapshot();
    let grid = json!({
        "operation":"bitmap","title":"Bitmap test",
        "columns":{"parameter":"power","min":20,"max":40,"count":2,"spacing_mm":2},
        "rows":{"parameter":"speed","min":100,"max":200,"count":2,"spacing_mm":2},
        "base":{"power_percent":20,"speed_mm_s":100,"passes":1}
    });
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test-grid","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_material_test_grid","arguments":{
                "grid":grid,"expected_selection_epoch":state.selection_epoch,
                "expected_document_id":metadata.document_id,"expected_revision":metadata.revision}}}),
        ],
    );
    let ids = mcp[1]["result"]["structuredContent"]["result"]["ids"]
        .as_array()
        .unwrap_or_else(|| panic!("{mcp:?}"));
    let document = handle.document();
    let settings: Vec<_> = ids[..4]
        .iter()
        .map(|id| {
            let id = id.as_u64().unwrap();
            match document.shapes.iter().find(|s| s.id() == id).unwrap() {
                Shape::Bitmap { engrave, .. } => (engrave.power_percent, engrave.speed_mm_s),
                other => panic!("{other:?}"),
            }
        })
        .collect();
    assert_eq!(
        settings,
        [(20., 200.), (40., 200.), (20., 100.), (40., 100.)]
    );
    // Cells carry no vector binding; the labels are scored.
    assert_eq!(document.processing_settings.len(), ids.len() - 4);

    let mut c = Controller::new();
    let grid: MaterialTestGrid = serde_json::from_value(grid).unwrap();
    c.create_material_test_grid(&grid, None, c.vector_state().selection_epoch)
        .unwrap();
    let gcode = c.prepare_job(context()).unwrap().gcode;
    assert_eq!(gcode.matches("# M1 LITE BITMAP START").count(), 4);
    assert!(gcode.contains("S500F9000"), "labels at 50 % and 150 mm/s");
}

/// Job coordinates that are the canvas's own.
fn unmoved() -> PlanarJobContext {
    PlanarJobContext {
        translation: PlanarTranslation::explicit_offline(0., 0.),
        ..context()
    }
}

/// The fine detail test is one undo step; its G-code burns five lines and
/// four gaps of each width, leaves the holes bare and scores the labels.
#[test]
fn fine_detail_burns_lines_and_holes_of_the_labelled_sizes() {
    use lasercraft::detail_test::DetailTest;
    let mut c = Controller::new();
    let test = DetailTest {
        power_percent: 30.,
        speed_mm_s: 200.,
        ..Default::default()
    };
    let epoch = c.vector_state().selection_epoch;
    let error = c.create_detail_test(&test, Some(Point { x: 250., y: 10. }), epoch);
    assert!(error.unwrap_err().to_string().contains("doesn't fit"));
    assert!(c.document().shapes.is_empty());
    let ids = c.create_detail_test(&test, None, epoch).unwrap();
    assert_eq!(ids.len(), 4 * (1 + 2 * 7));
    let state = c.vector_state();
    assert_eq!(state.selection_targets.len(), ids.len());
    let document = c.document();
    let bounds: Vec<_> = document.shapes.iter().map(Shape::bounds).collect();
    // No label or sample touches another.
    for (i, a) in bounds.iter().enumerate() {
        for b in &bounds[i + 1..] {
            let apart = a.0 + a.2 < b.0 || b.0 + b.2 < a.0 || a.1 + a.3 < b.1 || b.1 + b.3 < a.1;
            assert!(apart, "{a:?} {b:?}");
        }
    }

    let gcode = c.prepare_job(unmoved()).unwrap().gcode;
    assert!(gcode.contains("S500F9000"), "labels at 50 % and 150 mm/s");
    let runs = crate::raster_job::gcode_runs(&gcode);
    // Burned stretches at 30 % through the middle of the object `index`.
    let through = |index: usize| -> Vec<f64> {
        let (x, y, width, height) = bounds[index];
        let middle = y + height / 2.;
        let near = (runs.iter())
            .filter(|run| run.3 == 300 && run.1 > x - 1. && run.2 < x + width + 1.)
            .map(|run| run.0)
            .min_by(|a, b| (a - middle).abs().total_cmp(&(b - middle).abs()))
            .unwrap();
        assert!((near - middle).abs() <= 0.1, "a scan line crosses it");
        let mut row: Vec<_> = (runs.iter())
            .filter(|run| run.3 == 300 && run.0 == near)
            .filter(|run| run.1 > x - 1. && run.2 < x + width + 1.)
            .collect();
        row.sort_by(|a, b| a.1.total_cmp(&b.1));
        row.windows(2)
            .flat_map(|pair| [pair[0].2 - pair[0].1, pair[1].1 - pair[0].2])
            .chain(row.last().map(|run| run.2 - run.1))
            .collect()
    };
    // Each row: its name, then a label and a sample per size.
    let sample = |row: usize, column: usize| row * 15 + 1 + column * 2 + 1;
    for (column, diameter) in [3., 2., 1.5, 1., 0.7, 0.5, 0.3].into_iter().enumerate() {
        let widths = through(sample(1, column));
        assert_eq!(widths.len(), 3, "{diameter}: {widths:?}");
        // To within one of the 0.1 mm scan steps.
        assert!(
            (widths[1] - diameter).abs() < 0.101,
            "{diameter}: {widths:?}"
        );
    }
    for (column, width) in [1., 0.7, 0.5, 0.4, 0.3, 0.2, 0.1].into_iter().enumerate() {
        let widths = through(sample(2, column));
        assert_eq!(widths.len(), 9, "{width}: {widths:?}");
        assert!(
            widths.iter().all(|w| (w - width).abs() < 0.0021),
            "{widths:?}"
        );
    }

    assert!(c.undo());
    assert!(c.document().shapes.is_empty());
}

#[test]
fn image_mode_test_burns_one_gradient_per_mode_through_the_cli() {
    use lasercraft::raster::BitmapMode;
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let (_, state, metadata) = handle.editor_snapshot();
    let request = |test: serde_json::Value| {
        let call = json!({
            "action":"create_detail_test",
            "arguments":{"test":test,"expected_selection_epoch":state.selection_epoch},
            "expected_document_id":metadata.document_id,
            "expected_revision":metadata.revision,
        });
        let socket = server.socket_path().to_str().unwrap();
        invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[call],
        )
        .remove(0)
    };
    let test = |power: f64| json!({"kind":"image_modes","power_percent":power,"speed_mm_s":100,"density_lines_per_cm":50});
    let refused = request(test(101.));
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(handle.document().shapes.is_empty());
    let added = request(test(40.));
    assert_eq!(added["ok"], true, "{added}");
    let document = handle.document();
    let modes: Vec<_> = (document.shapes.iter())
        .filter_map(|shape| match shape {
            Shape::Bitmap { engrave, .. } => Some(engrave.mode),
            _ => None,
        })
        .collect();
    assert_eq!(modes, BitmapMode::ALL);

    let mut c = Controller::new();
    let epoch = c.vector_state().selection_epoch;
    let settings = serde_json::from_value(test(40.)).unwrap();
    c.create_detail_test(&settings, None, epoch).unwrap();
    let runs = crate::raster_job::gcode_runs(&c.prepare_job(unmoved()).unwrap().gcode);
    for shape in &c.document().shapes {
        let Shape::Bitmap { engrave, .. } = shape else {
            continue;
        };
        let (x, y, width, height) = shape.bounds();
        let inside: Vec<_> = (runs.iter())
            .filter(|run| run.0 >= y - 1e-6 && run.0 < y + height)
            .filter(|run| run.1 >= x - 1e-3 && run.2 <= x + width + 1e-3)
            .collect();
        let powers: std::collections::BTreeSet<_> = inside.iter().map(|run| run.3).collect();
        let grayscale = matches!(
            engrave.mode,
            BitmapMode::Grayscale | BitmapMode::PassThrough
        );
        assert_eq!(powers.last(), Some(&400), "{:?}", engrave.mode);
        assert_eq!(
            powers.len() > 1,
            grayscale,
            "{:?}: {powers:?}",
            engrave.mode
        );
        // The dark end is on the left, whatever the mode.
        let ink = |from: f64, to: f64| -> f64 {
            let (from, to) = (x + from, x + to);
            (inside.iter())
                .map(|run| (run.2.min(to) - run.1.max(from)).max(0.) * f64::from(run.3))
                .sum()
        };
        assert!(ink(0., 15.) > 2. * ink(35., 50.), "{:?}", engrave.mode);
    }
}
