//! Features used together: what the job burns when layers with several
//! operations, clipping masks, arrays, warps, tabs and the rest meet.
use lasercraft::{
    Controller,
    automation::run_action,
    job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, PreparedPlanarJob,
        prepare_ordinary_planar_job,
    },
    model::{Document, Shape},
    score::PlanarTranslation,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    }
}
fn job(document: &Document) -> PreparedPlanarJob {
    prepare_ordinary_planar_job(document, context()).unwrap()
}
fn run(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments.clone())
        .unwrap_or_else(|e| panic!("{action} {arguments}: {}", e.message))
}
fn shapes(ids: &[u64]) -> Value {
    (ids.iter())
        .map(|id| json!({"kind":"shape","id":id}))
        .collect()
}
fn square(c: &mut Controller, x: f64, y: f64, side: f64) -> u64 {
    c.add_rectangle(x, y, side, side).unwrap()
}
/// The objects the job moves for.
fn burned(document: &Document) -> BTreeSet<u64> {
    (job(document).motion_line_metadata.iter())
        .map(|line| line.object_id)
        .collect()
}

#[test]
fn a_clipping_mask_never_burns_whatever_its_layer_runs() {
    let mut c = Controller::new();
    let (art, mask) = (square(&mut c, 20., 20., 30.), square(&mut c, 30., 30., 30.));
    run(
        &mut c,
        "make_clipping_mask",
        json!({"targets":shapes(&[art, mask]),"mask":mask}),
    );
    assert_eq!(burned(c.document()), [art].into());
    run(&mut c, "set_layer", json!({"layer":1,"operation":"score"}));
    run(
        &mut c,
        "add_layer_operation",
        json!({"layer":1,"operation":"cut"}),
    );
    assert_eq!(burned(c.document()), [art].into());
}

fn row(c: &mut Controller, id: u64) {
    let layout = json!({"kind":"grid","columns":3,"rows":1,"x_spacing":5,"y_spacing":5});
    run(
        c,
        "array_targets",
        json!({"targets":shapes(&[id]),"layout":layout}),
    );
}

#[test]
fn a_copy_switched_off_or_hidden_stays_so_when_the_array_follows() {
    let mut c = Controller::new();
    square(&mut c, 20., 20., 10.);
    row(&mut c, 1);
    run(
        &mut c,
        "set_targets_output",
        json!({"targets":shapes(&[2]),"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":false}),
    );
    run(
        &mut c,
        "set_object_state",
        json!({"targets":shapes(&[3]),"hidden":true}),
    );
    assert_eq!(burned(c.document()), [1].into());
    run(
        &mut c,
        "resize_targets",
        json!({"targets":shapes(&[1]),"width":12,"height":12}),
    );
    assert_eq!(c.document().shapes[1].bounds().2, 12.);
    assert_eq!(burned(c.document()), [1].into());
}

#[test]
fn a_copy_made_into_a_clipping_mask_keeps_clipping() {
    let mut c = Controller::new();
    square(&mut c, 20., 20., 10.);
    row(&mut c, 1);
    let art = square(&mut c, 30., 15., 30.);
    run(
        &mut c,
        "make_clipping_mask",
        json!({"targets":shapes(&[2, art]),"mask":2}),
    );
    run(
        &mut c,
        "resize_targets",
        json!({"targets":shapes(&[1]),"width":12,"height":12}),
    );
    assert_eq!(c.document().clip_masks.len(), 1);
    assert_eq!(burned(c.document()), [1, 3, art].into());
}

/// The three numbered labels 007, 008 and 009.
fn labels() -> Controller {
    let mut c = Controller::new();
    run(
        &mut c,
        "add_text",
        json!({"spec":{"text":"{serial}","font":{"family":"Lato"},"font_size_pt":20,
            "variables":{"serial_start":7,"serial_digits":3}},
            "placement":{"center_x_mm":40,"baseline_y_mm":40}}),
    );
    row(&mut c, 1);
    c
}
fn serials(c: &Controller) -> Vec<String> {
    let mut found: Vec<_> = (c.document().shapes.iter())
        .map(|shape| match shape {
            Shape::Text { spec, .. } => {
                let variables = spec.variables.as_ref().unwrap();
                variables.resolve(&spec.text).unwrap().0
            }
            _ => "path".into(),
        })
        .collect();
    found.sort();
    found
}
fn places(c: &Controller) -> Vec<[f64; 2]> {
    (c.document().shapes.iter())
        .map(|s| [s.bounds().0, s.bounds().1].map(|v| (v * 1e3).round() / 1e3))
        .collect()
}

#[test]
fn items_of_an_array_that_are_nested_or_aligned_stay_where_they_are_put() {
    for action in ["nest", "nest_in_shape", "align"] {
        let mut c = Controller::new();
        square(&mut c, 20., 20., 30.);
        run(
            &mut c,
            "array_targets",
            json!({"targets":shapes(&[1]),
                "layout":{"kind":"grid","columns":1,"rows":3,"x_spacing":5,"y_spacing":40}}),
        );
        let sheet = square(&mut c, 100., 100., 110.);
        let all = shapes(&[1, 2, 3]);
        match action {
            "nest" => run(
                &mut c,
                "nest_targets",
                json!({"targets":all,"spacing_mm":1,
                    "area":{"x":100,"y":100,"width":110,"height":40}}),
            ),
            "nest_in_shape" => run(
                &mut c,
                "nest_in_shape",
                json!({"targets":all,"sheet":sheet,"spacing_mm":1}),
            ),
            _ => {
                run(
                    &mut c,
                    "select_targets",
                    json!({"targets":all,"change":"replace"}),
                );
                let epoch = c.vector_state().selection_epoch;
                run(
                    &mut c,
                    "align_targets",
                    json!({"targets":all,"mode":"top","expected_selection_epoch":epoch}),
                )
            }
        };
        let at = places(&c);
        if action == "align" {
            assert_eq!(at[0], at[1]);
            assert_eq!(at[1], at[2]);
        } else {
            for (i, [x, y]) in at[..3].iter().enumerate() {
                assert!(
                    *x >= 100. && *y >= 100. && x + 30. <= 210. && y + 30. <= 210.,
                    "{action}: {at:?}"
                );
                for [x2, y2] in &at[..i] {
                    assert!(
                        (x - x2).abs() >= 30.9 || (y - y2).abs() >= 30.9,
                        "{action}: {at:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn numbered_copies_keep_their_numbers_when_the_text_becomes_a_path() {
    let outlines = |c: &Controller| -> Vec<Vec<[i64; 2]>> {
        (c.document().shapes.iter())
            .map(|shape| {
                let (x, y, ..) = shape.bounds();
                let path = lasercraft::path_ops::world_curves(shape).unwrap();
                (path.segments())
                    .map(|s| kurbo::ParamCurve::start(&s))
                    .map(|p| {
                        [
                            ((p.x - x) * 100.).round() as i64,
                            ((p.y - y) * 100.).round() as i64,
                        ]
                    })
                    .collect()
            })
            .collect()
    };
    for action in ["convert", "bolden", "warp"] {
        let mut c = labels();
        assert_eq!(serials(&c), ["007", "008", "009"]);
        match action {
            "convert" => run(&mut c, "convert_text_to_path", json!({"id":1})),
            "bolden" => run(
                &mut c,
                "bolden_targets",
                json!({"targets":shapes(&[1]),"distance_mm":0.1}),
            ),
            _ => run(
                &mut c,
                "bridge_targets",
                json!({"targets":shapes(&[1]),"width_mm":0.5}),
            ),
        };
        let found = outlines(&c);
        assert_ne!(found[0], found[1], "{action}");
        assert_ne!(found[1], found[2], "{action}");
        assert_ne!(found[0], found[2], "{action}");
    }
}

#[test]
fn an_array_of_numbered_arrays_never_repeats_a_number() {
    let mut c = labels();
    let layout = json!({"kind":"grid","columns":1,"rows":2,"x_spacing":5,"y_spacing":5});
    run(
        &mut c,
        "array_targets",
        json!({"targets":shapes(&[1, 2, 3]),"layout":layout}),
    );
    assert_eq!(serials(&c), ["007", "008", "009", "010", "011", "012"]);
    run(&mut c, "advance_text_variables", json!({"by":1}));
    assert_eq!(serials(&c), ["013", "014", "015", "016", "017", "018"]);
    run(&mut c, "advance_text_variables", json!({"by":-1}));
    assert_eq!(serials(&c), ["007", "008", "009", "010", "011", "012"]);
    run(&mut c, "advance_text_variables", json!({"to":20}));
    let after = serials(&c);
    let first: u32 = after[0].parse().unwrap();
    let expected: Vec<_> = (first..first + 6).map(|n| format!("{n:03}")).collect();
    assert_eq!(after, expected);
}

#[test]
fn two_arrays_of_one_object_grow_separately() {
    let mut c = Controller::new();
    square(&mut c, 20., 20., 10.);
    let grid = |columns: u32, rows: u32| json!({"kind":"grid","columns":columns,"rows":rows,"x_spacing":5,"y_spacing":5});
    run(
        &mut c,
        "array_targets",
        json!({"targets":shapes(&[1]),"layout":grid(2, 1)}),
    );
    run(
        &mut c,
        "array_targets",
        json!({"targets":shapes(&[1]),"layout":grid(1, 2)}),
    );
    assert_eq!(c.document().shapes.len(), 3);
    run(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[2]),"layout":grid(3, 1)}),
    );
    assert_eq!(c.document().shapes.len(), 4);
}

#[test]
fn copies_of_an_array_go_on_from_where_they_were_put() {
    let layout = json!({"kind":"circular","copies":3,"center":{"x":60,"y":60}});
    let ring = || {
        let mut c = Controller::new();
        square(&mut c, 40., 55., 10.);
        run(
            &mut c,
            "array_targets",
            json!({"targets":shapes(&[1]),"layout":layout}),
        );
        c
    };
    // What a later change of its power leaves in place.
    let check = |c: &mut Controller, source: u64, what: &str| {
        let before = places(c);
        run(
            c,
            "set_power_scale",
            json!({"targets":shapes(&[source]),"percent":50}),
        );
        assert_eq!(places(c), before, "{what}");
        assert_eq!(c.document().power_scale(source + 1), 50., "{what}");
    };
    let mut c = ring();
    let all: Vec<_> = [1, 2, 3]
        .map(|id| lasercraft::composition::SelectionTarget::Shape { id })
        .into();
    let fragment = c.copy_fragment(&all).unwrap();
    let guard = c.clipboard_guard().unwrap();
    let position = lasercraft::model::Point { x: 150., y: 100. };
    let placement = lasercraft::clipboard::PastePlacement::Pointer { position };
    c.paste_fragment(&fragment, placement, &guard).unwrap();
    check(&mut c, 4, "pasted");

    let mut c = ring();
    let epoch = c.vector_state().selection_epoch;
    run(
        &mut c,
        "create_line",
        json!({"start":{"x":120,"y":20},"end_point":{"x":10,"y":90},"expected_selection_epoch":epoch}),
    );
    run(
        &mut c,
        "mirror_targets",
        json!({"targets":shapes(&[1, 2, 3, 4]),"line":4,"copy":true}),
    );
    check(&mut c, 5, "mirrored");

    let mut c = ring();
    run(
        &mut c,
        "group_targets",
        json!({"targets":shapes(&[1, 2, 3])}),
    );
    let sheet = square(&mut c, 130., 100., 150.);
    run(
        &mut c,
        "nest_in_shape",
        json!({"targets":[{"kind":"group","id":1}],"sheet":sheet,"copies":2,"rotate":true}),
    );
    check(&mut c, 1, "nested");
    check(&mut c, 5, "nested copy");
}

#[test]
fn artwork_whose_layer_is_off_stays_out_of_the_job_it_is_pasted_into() {
    let mut c = Controller::new();
    square(&mut c, 20., 20., 10.);
    run(&mut c, "set_layer", json!({"layer":1,"operation":"cut"}));
    run(&mut c, "set_layer", json!({"layer":1,"output":false}));
    let one = [lasercraft::composition::SelectionTarget::Shape { id: 1 }];
    let fragment = c.copy_fragment(&one).unwrap();
    run(&mut c, "add_sheet", json!({}));
    square(&mut c, 60., 60., 10.);
    run(&mut c, "set_layer", json!({"layer":1,"operation":"score"}));
    let guard = c.clipboard_guard().unwrap();
    let placement = lasercraft::clipboard::PastePlacement::Ordinary;
    let pasted = c.paste_fragment(&fragment, placement, &guard).unwrap();
    assert_eq!(burned(c.document()), [1].into());
    // It can be switched on like any other object.
    let id = pasted.inserted.shape_ids[0];
    run(
        &mut c,
        "set_targets_output",
        json!({"targets":shapes(&[id]),"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":true}),
    );
    assert_eq!(burned(c.document()), [1, id].into());
}

#[test]
fn copies_close_up_at_once_when_part_of_the_original_is_deleted() {
    let mut c = Controller::new();
    square(&mut c, 20., 20., 10.);
    square(&mut c, 40., 20., 10.);
    run(
        &mut c,
        "array_targets",
        json!({"targets":shapes(&[1, 2]),
            "layout":{"kind":"grid","columns":2,"rows":1,"x_spacing":5,"y_spacing":5}}),
    );
    assert_eq!(places(&c), [[20., 20.], [40., 20.], [55., 20.], [75., 20.]]);
    run(&mut c, "delete_targets", json!({"targets":shapes(&[2])}));
    assert_eq!(places(&c), [[20., 20.], [35., 20.]]);
}
