//! The slowest laser speed, 1 mm/s: refused wherever a speed is entered and
//! when a job is prepared, while projects that have a slower one still open.
use lasercraft::{
    Controller, automatic_vector_mapping,
    automatic_vector_ordering::GridPoint,
    automation::run_action,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job},
    material_context::VectorAssignment,
    model::Shape,
    recipe_library::RecipeLibrary,
    score::PlanarTranslation,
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
fn run(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments.clone())
        .unwrap_or_else(|e| panic!("{action} {arguments}: {}", e.message))
}
fn refused(c: &mut Controller, action: &str, arguments: Value) -> String {
    let before = c.document().clone();
    let error = run_action(c, action, arguments.clone())
        .err()
        .unwrap_or_else(|| panic!("{action} {arguments} was accepted"));
    assert_eq!(c.document(), &before, "{action}");
    error.message
}
fn one(id: u64) -> Value {
    json!([{"kind":"shape","id":id}])
}
fn square(c: &mut Controller, x: f64) -> u64 {
    let square = json!({"x":x,"y":20,"width":10,"height":10});
    run(c, "add_rectangle", square)["id"].as_u64().unwrap()
}
/// The controller with `edit` made in its project file, as another version or
/// another program could have saved it.
fn reopened(c: &Controller, edit: impl FnOnce(&mut Value)) -> Controller {
    let mut value: Value = serde_json::from_slice(&c.document().to_json().unwrap()).unwrap();
    edit(&mut value);
    let mut next = Controller::new();
    next.load_json(&serde_json::to_vec(&value).unwrap())
        .unwrap();
    next
}
fn prepare(c: &Controller) -> Result<String, String> {
    prepare_ordinary_planar_job(c.document(), context())
        .map(|job| job.gcode)
        .map_err(|e| e.to_string())
}

#[test]
fn a_speed_under_1_mm_s_is_refused_wherever_it_is_entered() {
    let mut c = Controller::new();
    let id = square(&mut c, 20.);
    run(&mut c, "set_layer", json!({"layer":1,"operation":"cut"}));
    run(
        &mut c,
        "add_layer_operation",
        json!({"layer":1,"operation":"score"}),
    );
    let own = square(&mut c, 50.);
    run(
        &mut c,
        "set_processing_mode",
        json!({"id":own,"mode":"cut"}),
    );
    run(
        &mut c,
        "patch_targets_process_settings",
        json!({"targets":one(own),"mode":"cut","patch":{"power_percent":30}}),
    );
    run(
        &mut c,
        "group_targets",
        json!({"targets":[{"kind":"shape","id":id},{"kind":"shape","id":own}]}),
    );
    let full = json!({"power_percent":50,"speed_mm_s":0.99,"passes":1});
    let grid = json!({"operation":"cut","title":"","base":full,
        "columns":{"parameter":"power","min":10,"max":20,"count":2,"spacing_mm":2},
        "rows":{"parameter":"passes","min":1,"max":2,"count":2,"spacing_mm":2}});
    let epoch = c.vector_state().selection_epoch;
    let details = json!({"name":"Slow","material":"Birch"});
    for (action, arguments) in [
        ("set_layer", json!({"layer":1,"cut":{"speed_mm_s":0.99}})),
        ("set_layer", json!({"layer":1,"cut":{"speed_mm_s":1e-300}})),
        ("set_layer", json!({"layer":1,"fill":{"speed_mm_s":0.99}})),
        (
            "set_layer",
            json!({"layer":1,"number":2,"score":{"speed_mm_s":0.99}}),
        ),
        (
            "patch_targets_process_settings",
            json!({"targets":one(own),"mode":"cut","patch":{"speed_mm_s":0.99}}),
        ),
        (
            "set_targets_process_settings",
            json!({"targets":one(own),"mode":"cut","settings":full}),
        ),
        (
            "set_group_process_settings",
            json!({"group_id":1,"mode":"cut","settings":full}),
        ),
        (
            "set_process_settings",
            json!({"id":own,"mode":"score","settings":full}),
        ),
        (
            "set_score_settings",
            json!({"id":own,"settings":{"power_percent":50,"speed_mm_s":0.99}}),
        ),
        (
            "create_material_test_grid",
            json!({"grid":grid,"expected_selection_epoch":epoch}),
        ),
        (
            "create_detail_test",
            json!({"test":{"kind":"fine_detail","power_percent":50,"speed_mm_s":0.99,
            "density_lines_per_cm":100},"expected_selection_epoch":epoch}),
        ),
        (
            "save_user_recipe",
            json!({"details":details,"settings":{"operation":"cut","settings":full}}),
        ),
    ] {
        let message = refused(&mut c, action, arguments);
        assert!(!message.contains("Full schema"), "{message}");
        assert!(
            message.contains('1') && message.to_lowercase().contains("speed")
                || message.contains("Fill parameters"),
            "{action}: {message}"
        );
    }
    assert_eq!(c.layers_with_defaults(), Vec::<u8>::new());

    // Exactly 1 mm/s goes all the way to the job.
    run(
        &mut c,
        "set_layer",
        json!({"layer":1,"cut":{"speed_mm_s":1}}),
    );
    assert!(prepare(&c).unwrap().contains("F60"));
}

#[test]
fn an_image_speed_under_1_mm_s_is_refused() {
    let mut c = Controller::new();
    let image = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let id = c
        .import_bitmap(png.get_ref(), Default::default())
        .unwrap()
        .id;
    let Some(Shape::Bitmap { engrave, .. }) = c.document().shapes.first().cloned() else {
        panic!("an image");
    };
    let mut settings = json!(engrave);
    settings["speed_mm_s"] = json!(0.99);
    let message = refused(
        &mut c,
        "set_engrave_settings",
        json!({"targets":one(id),"settings":settings}),
    );
    assert_eq!(message, "The slowest laser speed is 1 mm/s");

    // One that was saved before opens, and says which image when prepared.
    let mut old = c.document().clone();
    if let Some(Shape::Bitmap { engrave, .. }) = old.shapes.first_mut() {
        engrave.speed_mm_s = 0.5;
    }
    let error = prepare_ordinary_planar_job(&old, context()).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "The Engrave speed of object #{id} is under 1 mm/s, the slowest allowed for the laser"
        )
    );
}

#[test]
fn a_project_with_a_slower_speed_opens_unchanged_and_is_refused_when_prepared() {
    let mut c = Controller::new();
    let id = square(&mut c, 20.);
    run(
        &mut c,
        "set_layer",
        json!({"layer":1,"operation":"cut","name":"Outside"}),
    );
    let of = |place: &str| {
        format!("The Cut speed of {place} is under 1 mm/s, the slowest allowed for the laser")
    };
    let slow_layer = |value: &mut Value| {
        value["layers"][0]["settings"]["cut"]["settings"]["speed_mm_s"] = json!(0.5);
        value["processing_settings"][0]["cut"]["settings"]["speed_mm_s"] = json!(0.5);
    };
    let mut old = reopened(&c, slow_layer);
    let speed = |c: &Controller| {
        let a: &VectorAssignment = c.document().vector_assignment(id).unwrap();
        a.cut.settings.speed_mm_s
    };
    assert_eq!(speed(&old), 0.5);
    assert_eq!(prepare(&old), Err(of("Outside")));
    let start = GridPoint { x_um: 0, y_um: 0 };
    let automatic = automatic_vector_mapping::prepare(old.document(), context(), start);
    assert_eq!(automatic.unwrap_err().to_string(), of("Outside"));
    assert!(run_action(&mut old, "prepare_job", json!({"context":context()})).is_err());

    // Everything but a slow speed can still be edited, and saved again.
    run(
        &mut old,
        "translate_targets",
        json!({"targets":one(id),"delta_x":5,"delta_y":0}),
    );
    run(
        &mut old,
        "set_layer",
        json!({"layer":1,"cut":{"power_percent":40}}),
    );
    run(&mut old, "duplicate_targets", json!({"targets":one(id)}));
    assert_eq!(speed(&old), 0.5);
    assert!(
        refused(
            &mut old,
            "set_layer",
            json!({"layer":1,"cut":{"speed_mm_s":0.6}})
        )
        .contains("1 mm/s")
    );
    assert!(refused(&mut old, "save_layer_default", json!({"layer":1})).contains("1 mm/s"));
    let mut again = Controller::new();
    again
        .load_project_bytes(&old.project_bytes().unwrap())
        .unwrap();
    assert_eq!(again.document(), old.document());

    // Raising the speed is all it takes; what doesn't burn is not checked.
    run(
        &mut again,
        "set_layer",
        json!({"layer":1,"cut":{"speed_mm_s":5}}),
    );
    prepare(&again).unwrap();
    run(
        &mut old,
        "set_layer",
        json!({"layer":1,"operation":"score"}),
    );
    prepare(&old).unwrap();

    // An operation of a layer, and an object with its own settings.
    run(
        &mut c,
        "add_layer_operation",
        json!({"layer":1,"operation":"cut"}),
    );
    let several = reopened(&c, |value| {
        value["layers"][0]["more"][0]["settings"]["cut"]["settings"]["speed_mm_s"] = json!(0.5);
    });
    assert_eq!(prepare(&several), Err(of("operation 2 of Outside")));
    run(
        &mut c,
        "remove_layer_operation",
        json!({"layer":1,"number":2}),
    );
    let own = reopened(&c, |value| {
        let a = &mut value["processing_settings"][0];
        a["follow_layer"] = json!(false);
        a["cut"]["settings"]["speed_mm_s"] = json!(0.5);
    });
    assert_eq!(prepare(&own), Err(of(&format!("object #{id}"))));
}

#[test]
fn a_saved_material_with_a_slower_speed_still_loads_but_is_not_given() {
    let mut c = Controller::new();
    let id = square(&mut c, 20.);
    let settings =
        json!({"operation":"cut","settings":{"power_percent":50,"speed_mm_s":5,"passes":1}});
    let details = json!({"name":"Clean","material":"Birch"});
    let (added, library) = c
        .edit_recipe_library(|library| {
            library.add(
                serde_json::from_value(details).unwrap(),
                serde_json::from_value(settings).unwrap(),
            )
        })
        .unwrap();
    let text = String::from_utf8(library.encode()).unwrap();
    let old = text.replace("\"speed_mm_s\":5.0", "\"speed_mm_s\":0.5");
    assert_ne!(old, text);
    let old = RecipeLibrary::decode(old.as_bytes()).unwrap();
    c.edit_recipe_library(|library| {
        *library = old;
        Ok(())
    })
    .unwrap();
    run(
        &mut c,
        "select_targets",
        json!({"targets":one(id),"change":"replace"}),
    );
    let epoch = c.vector_state().selection_epoch;
    let message = refused(
        &mut c,
        "apply_user_recipe",
        json!({"id":added,"targets":one(id),
        "expected_selection_epoch":epoch}),
    );
    assert!(message.contains("under 1 mm/s"), "{message}");
}

#[test]
fn the_blade_and_the_pen_keep_their_own_limits() {
    let mut c = Controller::new();
    square(&mut c, 20.);
    run(&mut c, "set_tool", json!({"tool":"fine_blade"}));
    run(
        &mut c,
        "set_layer",
        json!({"layer":1,"blade":{"speed_mm_s":1}}),
    );
    // The laser settings under the blade don't stop its job.
    run(&mut c, "set_layer", json!({"layer":1,"name":"Cuts"}));
    let old = reopened(&c, |value| {
        for operation in ["score", "cut"] {
            value["processing_settings"][0][operation] = json!({
                "settings":{"power_percent":1.0,"speed_mm_s":0.5,"passes":1},"origin":{"kind":"custom"}});
            value["layers"][0]["settings"][operation] =
                value["processing_settings"][0][operation].clone();
        }
    });
    if let Err(error) = prepare(&old) {
        assert!(!error.contains("slowest"), "{error}");
    }
}
