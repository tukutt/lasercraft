//! Air assist chosen for each operation of a layer: what the job asks of each
//! pump model, and what stays as it was.
use lasercraft::{
    Controller,
    air::AirAssist,
    automation::run_action,
    job::{
        HeadAirAssist, HeadAirAssistLevels, MaterialCategory, PlanarAccessories, PlanarJobContext,
        PlanarSetupProfile, prepare_ordinary_planar_job,
    },
    model::Document,
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn act(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments).unwrap()
}
fn refused(c: &mut Controller, action: &str, arguments: Value) -> String {
    run_action(c, action, arguments).unwrap_err().message
}
const OFF: HeadAirAssist = HeadAirAssist::Off;
fn levels(cut: u8, score: u8) -> HeadAirAssist {
    HeadAirAssist::Levels(HeadAirAssistLevels { cut, score })
}

/// The air commands of the job, block by block: `(level, flow)`.
fn air(d: &Document, job: HeadAirAssist, second_model: bool) -> Vec<(Option<u16>, Option<u16>)> {
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
            head_air_assist: job,
            air_pump_v2: second_model,
            ..PlanarAccessories::neutral()
        }),
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    let gcode = prepare_ordinary_planar_job(d, context).unwrap().gcode;
    (gcode.split("# gc={}").skip(1))
        .map(|block| {
            let (before, after) = block.split_once("M204 V0").unwrap();
            let asked = |text: &str| {
                (text.lines().find_map(|line| line.strip_prefix("M15 S")))
                    .map(|s| s.parse().unwrap())
            };
            (
                asked(before),
                asked(after.split("# blockConfig").next().unwrap()),
            )
        })
        .collect()
}

/// Layer 1 engraves, scores and cuts one square; layer 2 cuts another.
fn sheet() -> Controller {
    let mut c = Controller::new();
    for x in [20., 60.] {
        c.add_rectangle(x, 20., 10., 10.).unwrap();
    }
    act(
        &mut c,
        "set_targets_layer",
        json!({"targets":[{"kind":"shape","id":2}],"layer":2}),
    );
    act(&mut c, "set_layer", json!({"layer":1,"operation":"fill"}));
    act(
        &mut c,
        "add_layer_operation",
        json!({"layer":1,"operation":"score"}),
    );
    act(
        &mut c,
        "add_layer_operation",
        json!({"layer":1,"operation":"cut"}),
    );
    act(&mut c, "set_layer", json!({"layer":2,"operation":"cut"}));
    c
}

#[test]
fn each_operation_has_its_level_and_the_others_have_the_jobs() {
    let mut c = sheet();
    // Cuts that follow each other with the same air share a block.
    let plain = [levels(4, 1), OFF].map(|job| air(c.document(), job, false));
    let some = |level| (Some(level), None);
    assert_eq!(plain[0], [some(1), some(1), some(4)]);
    assert_eq!(plain[1], [(None, None); 3]);
    assert!(
        !String::from_utf8(c.json().unwrap())
            .unwrap()
            .contains("\"air\"")
    );

    act(&mut c, "set_layer", json!({"layer":1,"air":{"level":0}}));
    act(
        &mut c,
        "set_layer",
        json!({"layer":1,"number":3,"air":{"level":3}}),
    );
    assert_eq!(
        air(c.document(), levels(4, 1), false),
        [some(0), some(1), some(3), some(4)]
    );
    // With the air off in the job, the level must not go on into the next block.
    assert_eq!(
        air(c.document(), OFF, false),
        [some(0), some(0), some(3), some(0)]
    );
    // The second model takes no level.
    assert_eq!(
        air(c.document(), OFF, true),
        [(None, Some(500)), (None, Some(500)), (None, Some(3900))]
    );
    let lines = act(&mut c, "run_order", json!({}))["lines"].clone();
    assert_eq!(lines[0]["air"], json!({"level":0}));
    assert_eq!(lines[1]["air"], Value::Null);
    assert_eq!(lines[2]["air"], json!({"level":3}));

    // It is saved, follows its operation in the list, and can be undone.
    let saved = c.json().unwrap();
    c.load_json(&saved).unwrap();
    act(
        &mut c,
        "move_layer_operation",
        json!({"layer":1,"number":3,"to":1}),
    );
    assert_eq!(c.document().layers[0].air.cut, Some(AirAssist::Level(3)));
    assert_eq!(
        c.document().layers[0].more[0].air.fill,
        Some(AirAssist::Level(0))
    );
    act(&mut c, "undo", json!({}));
    act(&mut c, "set_layer", json!({"layer":1,"air":"as_in_job"}));
    act(
        &mut c,
        "set_layer",
        json!({"layer":1,"number":3,"air":"as_in_job"}),
    );
    assert_eq!(air(c.document(), OFF, false), plain[1]);
}

#[test]
fn the_second_model_takes_percent_for_cuts_only() {
    let mut c = sheet();
    act(
        &mut c,
        "set_layer",
        json!({"layer":2,"air":{"flow_percent":40}}),
    );
    assert_eq!(
        air(c.document(), OFF, true),
        [
            (None, Some(500)),
            (None, Some(500)),
            (None, Some(3900)),
            (None, Some(1560))
        ]
    );
    // Percent never becomes a level.
    assert_eq!(air(c.document(), OFF, false), [(None, None); 3]);
    let first = c
        .document()
        .check_air_for_pump(false)
        .unwrap_err()
        .to_string();
    assert!(
        first.contains("Layer 2") && first.contains("percent"),
        "{first}"
    );
    c.document().check_air_for_pump(true).unwrap();
    act(&mut c, "set_layer", json!({"layer":2,"air":{"level":2}}));
    c.document().check_air_for_pump(false).unwrap();
    let second = c
        .document()
        .check_air_for_pump(true)
        .unwrap_err()
        .to_string();
    assert!(second.contains("level"), "{second}");
    // Out of the job, it stops nothing.
    act(&mut c, "set_layer", json!({"layer":2,"output":false}));
    c.document().check_air_for_pump(true).unwrap();

    for (layer, bad) in [
        (1, json!({"flow_percent":50})),
        (2, json!({"flow_percent":0})),
        (2, json!({"flow_percent":101})),
        (2, json!({"level":5})),
    ] {
        refused(&mut c, "set_layer", json!({"layer":layer,"air":bad}));
    }
    act(&mut c, "set_tool", json!({"layer":2,"tool":"fine_blade"}));
    let text = refused(&mut c, "set_layer", json!({"layer":2,"air":{"level":1}}));
    assert!(text.contains("Only laser layers"), "{text}");
}

#[test]
fn a_cut_without_air_is_marked_and_a_score_does_not_take_the_cuts_air() {
    let mut c = sheet();
    act(&mut c, "set_layer", json!({"layer":2,"air":{"level":0}}));
    let order = act(&mut c, "run_order", json!({}));
    let off: Vec<_> = (order["lines"].as_array().unwrap().iter())
        .map(|line| line["air_off"] == true)
        .collect();
    assert_eq!(off, [false, false, false, true]);
    act(&mut c, "set_layer", json!({"layer":2,"operation":"score"}));
    assert_eq!(c.document().work_plan().lines[2].air, None);
    // Moved to a colour not in use, the object keeps it.
    act(&mut c, "set_layer", json!({"layer":2,"operation":"cut"}));
    act(
        &mut c,
        "set_targets_layer",
        json!({"targets":[{"kind":"shape","id":2}],"layer":5}),
    );
    let entry = c.document().layer(5).unwrap();
    assert_eq!(entry.air.cut, Some(AirAssist::Level(0)));
}

#[test]
fn images_have_an_air_of_their_own() {
    let mut c = Controller::new();
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/layer-air.png");
    let picture = image::GrayImage::from_pixel(8, 8, image::Luma([0]));
    picture.save(&path).unwrap();
    act(&mut c, "import_bitmap_file", json!({"path":path}));
    std::fs::remove_file(path).unwrap();
    c.add_rectangle(20., 20., 12., 12.).unwrap();
    act(&mut c, "set_image_air", json!({"air":{"level":2}}));
    assert_eq!(
        air(c.document(), levels(4, 1), false),
        [(Some(2), None), (Some(1), None)]
    );
    refused(&mut c, "set_image_air", json!({"air":{"flow_percent":50}}));
    act(&mut c, "undo", json!({}));
    assert_eq!(c.document().image_air, None);
}
