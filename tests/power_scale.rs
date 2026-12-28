//! Power scale: the exact power a scaled object is emitted with.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    controller::SelectionChange,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
    material_context::VectorOperation,
    model::{Document, ProcessSettingsPatch, ProcessingMode, Shape},
    raster::{self, EngraveSettings, RasterAssetRef},
    score::PlanarTranslation,
};
use serde_json::json;

fn shape(id: u64) -> [SelectionTarget; 1] {
    [SelectionTarget::Shape { id }]
}

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(3.0),
    }
}

fn gcode(document: &Document) -> String {
    prepare_planar_job(document, context()).unwrap().gcode
}

/// The S values written, in order, without the zeroes of moves with the laser off.
fn powers(gcode: &str) -> Vec<String> {
    let motion = gcode.lines().filter(|line| line.starts_with("G1"));
    motion
        .filter_map(|line| {
            let at = line.find('S')?;
            let digits = line[at + 1..]
                .split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .next()?;
            (digits != "0").then(|| digits.to_owned())
        })
        .collect()
}

/// Two 10 mm squares cut at 40%.
fn squares() -> (Controller, u64, u64) {
    let mut c = Controller::new();
    let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
    let b = c.add_rectangle(40., 10., 10., 10.).unwrap();
    for id in [a, b] {
        c.set_vector_operation(id, VectorOperation::Cut, c.vector_state().selection_epoch)
            .unwrap();
        c.patch_targets_process_settings(
            &shape(id),
            ProcessingMode::Cut,
            ProcessSettingsPatch {
                power_percent: Some(40.),
                ..Default::default()
            },
        )
        .unwrap();
    }
    (c, a, b)
}

#[test]
fn only_the_scaled_object_changes_power_and_nothing_else_moves() {
    let (mut c, _, b) = squares();
    let plain = gcode(c.document());
    assert_eq!(powers(&plain), ["400", "400"]);
    assert!(c.set_power_scale(&shape(b), 80.).unwrap());
    let scaled = gcode(c.document());
    assert_eq!(powers(&scaled), ["400", "320"]);
    // Only the second square's power is written differently.
    let moves = |gcode: &str| {
        let lines = gcode
            .lines()
            .filter(|l| l.starts_with("G0") || l.starts_with("G1"));
        lines
            .map(|l| l.replace("S400", "S").replace("S320", "S"))
            .collect::<Vec<_>>()
    };
    assert_eq!(moves(&plain), moves(&scaled));
    // Above the range the laser stays at full power; one undo step each.
    c.set_power_scale(&shape(b), 200.).unwrap();
    c.patch_targets_process_settings(
        &shape(b),
        ProcessingMode::Cut,
        ProcessSettingsPatch {
            power_percent: Some(70.),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(powers(&gcode(c.document())), ["400", "1000"]);
    assert!(c.set_power_scale(&shape(b), 100.).unwrap());
    assert!(c.document().power_scales.is_empty());
    assert!(!c.set_power_scale(&shape(b), 100.).unwrap());
    assert!(c.set_power_scale(&shape(b), 0.).is_err());
    c.undo();
    assert_eq!(c.document().power_scale(b), 200.);
}

#[test]
fn automatic_cut_order_uses_the_scaled_power() {
    let (mut c, _, b) = squares();
    c.set_power_scale(&shape(b), 80.).unwrap();
    let mut document = c.document().clone();
    document.processing_ordering =
        lasercraft::model::ProcessingDocumentOrdering::AutoContainedNearby;
    let start = lasercraft::automatic_vector_ordering::GridPoint { x_um: 0, y_um: 0 };
    let job = lasercraft::automatic_vector_mapping::prepare(&document, context(), start).unwrap();
    let mut written = powers(&job.job().gcode);
    written.sort();
    assert_eq!(written, ["320", "400"]);
}

#[test]
fn a_scaled_object_keeps_the_edge_it_shares() {
    let mut c = Controller::new();
    let ids = [10., 20.].map(|x| c.add_rectangle(x, 10., 10., 10.).unwrap());
    for id in ids {
        c.set_vector_operation(id, VectorOperation::Cut, c.vector_state().selection_epoch)
            .unwrap();
        let patch = ProcessSettingsPatch {
            power_percent: Some(40.),
            shared_edges_enabled: Some(true),
            ..Default::default()
        };
        c.patch_targets_process_settings(&shape(id), ProcessingMode::Cut, patch)
            .unwrap();
    }
    let burned = |c: &Controller| {
        let gcode = gcode(c.document());
        let moves = gcode.lines().filter(|line| line.starts_with("G1X"));
        moves.count()
    };
    assert_eq!(burned(&c), 7, "the common edge is cut once");
    c.set_power_scale(&shape(ids[1]), 80.).unwrap();
    assert_eq!(burned(&c), 8, "two powers, two cuts");
}

#[test]
fn an_image_is_engraved_at_its_scaled_power() {
    let mut document = Document::default();
    document.shapes.push(Shape::Bitmap {
        id: 1,
        asset: RasterAssetRef::new(
            raster::decode_png(include_bytes!(
                "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
            ))
            .unwrap(),
        ),
        transform: lasercraft::curves::CurveTransform {
            translate_x: 50.,
            translate_y: 50.,
            ..Default::default()
        },
        engrave: EngraveSettings {
            power_percent: 60.,
            ..Default::default()
        },
    });
    let peak = |document: &Document| {
        let powers = powers(&gcode(document));
        powers
            .iter()
            .map(|s| s.parse::<f64>().unwrap())
            .fold(0., f64::max)
    };
    let full = peak(&document);
    document.set_power_scale(&[1], 50.);
    assert!(full > 0.);
    // Grey levels round to whole S steps.
    assert!((peak(&document) - full / 2.).abs() <= 1., "{full}");
    let mut halved = document.clone();
    halved.set_power_scale(&[1], 100.);
    if let Shape::Bitmap { engrave, .. } = &mut halved.shapes[0] {
        engrave.power_percent = 30.;
    }
    assert_eq!(gcode(&document), gcode(&halved));
}

#[test]
fn the_scale_follows_copies_and_leaves_with_the_object() {
    let (mut c, _, b) = squares();
    c.set_power_scale(&shape(b), 80.).unwrap();
    c.select_targets(shape(b).to_vec(), SelectionChange::Replace)
        .unwrap();
    c.duplicate_targets(&shape(b)).unwrap();
    let copy = c.document().shapes.last().unwrap().id();
    assert_ne!(copy, b);
    assert_eq!(c.document().power_scale(copy), 80.);
    c.delete_targets(&shape(b)).unwrap();
    assert_eq!(c.document().power_scales.len(), 1);
    // It is saved, and an older project without it opens at 100%.
    let saved = c.document().to_json().unwrap();
    assert_eq!(&Document::from_json(&saved).unwrap(), c.document());
    let mut old: serde_json::Value = serde_json::from_slice(saved.as_ref()).unwrap();
    old.as_object_mut().unwrap().remove("power_scales");
    let old = Document::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(old.power_scale(copy), 100.);
}

#[test]
fn the_command_scales_targets_and_refuses_what_is_out_of_range() {
    let (mut c, a, b) = squares();
    let run = |c: &mut Controller, arguments| {
        lasercraft::automation::run_action(c, "set_power_scale", arguments)
    };
    let targets = json!([{"kind":"shape","id":a},{"kind":"shape","id":b}]);
    run(&mut c, json!({"targets":targets,"percent":55})).unwrap();
    assert_eq!(powers(&gcode(c.document())), ["220"; 2]);
    for percent in [json!(0), json!(201), json!(null)] {
        assert!(run(&mut c, json!({"targets":targets,"percent":percent})).is_err());
    }
    assert_eq!(c.document().power_scale(a), 55.);
}
