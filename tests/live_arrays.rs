//! Arrays that stay editable: copies follow their source through the shared
//! commands, grouping, undo, sheets, the clipboard and saved projects.
use lasercraft::{
    Controller,
    automation::run_action,
    clipboard::PastePlacement,
    composition::SelectionTarget as T,
    model::{Document, Shape},
    prepared_processing::compile_prepared_document,
    score::PlanarTranslation,
};
use serde_json::{Value, json};

fn run(c: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(c, action, arguments).unwrap_or_else(|e| panic!("{action}: {}", e.message))
}
fn refused(c: &mut Controller, action: &str, arguments: Value) -> String {
    let before = c.document().clone();
    let error = run_action(c, action, arguments).unwrap_err().message;
    assert_eq!(c.document(), &before);
    error
}
fn shapes(ids: &[u64]) -> Value {
    json!(
        ids.iter()
            .map(|id| json!({"kind":"shape","id":id}))
            .collect::<Vec<_>>()
    )
}
fn grid(columns: u32, rows: u32, spacing: f64) -> Value {
    json!({"kind":"grid","columns":columns,"rows":rows,"x_spacing":spacing,"y_spacing":spacing})
}
/// Left, top, width and height, to a thousandth.
fn boxed(c: &Controller, id: u64) -> [f64; 4] {
    let shape = c.document().shapes.iter().find(|s| s.id() == id).unwrap();
    let (x, y, w, h) = shape.bounds();
    [x, y, w, h].map(|v| (v * 1e3).round() / 1e3)
}
fn boxes(c: &Controller) -> Vec<[f64; 4]> {
    c.document()
        .shapes
        .iter()
        .map(|s| boxed(c, s.id()))
        .collect()
}
/// A 10 × 10 square (1) and two copies (2, 3) to its right, 5 mm apart.
fn row() -> Controller {
    let mut c = Controller::new();
    let square = json!({"x":20,"y":20,"width":10,"height":10});
    run(&mut c, "add_rectangle", square);
    let layout = grid(3, 1, 5.);
    let made = run(
        &mut c,
        "array_targets",
        json!({"targets":shapes(&[1]),"layout":layout}),
    );
    assert_eq!(made["shape_ids"], json!([2, 3]));
    c
}

#[test]
fn copies_follow_every_change_of_the_source_in_the_same_undo_step() {
    let mut c = row();
    let made = c.document().clone();
    // Its size: the gaps stay 5 mm.
    run(
        &mut c,
        "resize_targets",
        json!({"targets":shapes(&[1]),"width":20,"height":10,"anchor":"top_left"}),
    );
    assert_eq!(
        boxes(&c),
        [
            [20., 20., 20., 10.],
            [45., 20., 20., 10.],
            [70., 20., 20., 10.]
        ]
    );
    assert!(c.undo());
    assert_eq!(c.document(), &made);
    // Its corners, power and output.
    run(
        &mut c,
        "set_corner_radius",
        json!({"targets":shapes(&[1]),"radius":3}),
    );
    run(
        &mut c,
        "set_power_scale",
        json!({"targets":shapes(&[1]),"percent":80}),
    );
    for id in [2, 3] {
        assert_eq!(c.document().power_scale(id), 80.);
        let shape = c.document().shapes.iter().find(|s| s.id() == id).unwrap();
        assert!(matches!(shape, Shape::Rectangle { corners, .. } if corners.radius == 3.));
    }
    // Its place: the array goes along.
    run(
        &mut c,
        "translate_targets",
        json!({"targets":shapes(&[1]),"delta_x":0,"delta_y":30}),
    );
    assert_eq!(boxed(&c, 3), [50., 50., 10., 10.]);
    // What the job runs is the same three squares.
    let job =
        compile_prepared_document(c.document(), PlanarTranslation::document_coordinates()).unwrap();
    assert_eq!(job.items.len(), 3);
}

#[test]
fn number_spacing_and_kind_are_edited_later() {
    let mut c = row();
    let made = c.document().clone();
    let edit = |c: &mut Controller, id: u64, layout: Value| {
        run(
            c,
            "edit_array",
            json!({"targets":shapes(&[id]),"layout":layout}),
        )
    };
    // From a copy as well; existing copies keep their ids.
    let edited = edit(&mut c, 3, grid(2, 2, 10.));
    assert_eq!(edited["shape_ids"], json!([4]));
    assert_eq!(
        boxes(&c),
        [
            [20., 20., 10., 10.],
            [40., 20., 10., 10.],
            [20., 40., 10., 10.],
            [40., 40., 10., 10.]
        ]
    );
    assert_eq!(c.selection_targets().len(), 4);
    edit(&mut c, 1, grid(2, 1, 1.));
    assert_eq!(boxes(&c), [[20., 20., 10., 10.], [31., 20., 10., 10.]]);
    let circle = json!({"kind":"circular","copies":4,"center":{"x":60,"y":60}});
    edit(&mut c, 1, circle);
    assert_eq!(boxed(&c, 2), [90., 20., 10., 10.]);
    assert_eq!(c.document().shapes.len(), 4);
    assert!(c.undo() && c.undo() && c.undo());
    assert_eq!(c.document(), &made);
    let error = refused(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[1]),"layout":grid(1, 1, 1.)}),
    );
    assert!(error.contains("adds no copies"), "{error}");
}

#[test]
fn the_whole_array_moves_turns_and_scales_as_one() {
    let mut c = row();
    let all = shapes(&[1, 2, 3]);
    run(
        &mut c,
        "translate_targets",
        json!({"targets":all,"delta_x":30,"delta_y":5}),
    );
    run(
        &mut c,
        "rotate_targets",
        json!({"targets":all,"degrees":90}),
    );
    let turned = boxes(&c);
    // The row stands upright round its middle, the gaps still 5 mm.
    assert_eq!(turned[0], [65., 10., 10., 10.]);
    assert_eq!(turned[2], [65., 40., 10., 10.]);
    // An edit after the turn goes along the turned row.
    run(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[2]),"layout":grid(2, 1, 20.)}),
    );
    assert_eq!(boxes(&c), [[65., 10., 10., 10.], [65., 40., 10., 10.]]);
    run(
        &mut c,
        "resize_targets",
        json!({"targets":shapes(&[1, 2]),"width":20,"height":80,"anchor":"top_left"}),
    );
    assert_eq!(boxes(&c), [[65., 10., 20., 20.], [65., 70., 20., 20.]]);
    run(
        &mut c,
        "set_corner_radius",
        json!({"targets":shapes(&[1]),"radius":2}),
    );
    assert_eq!(boxes(&c), [[65., 10., 20., 20.], [65., 70., 20., 20.]]);
}

#[test]
fn mirroring_the_whole_array_keeps_it_together() {
    let mut c = row();
    let all = shapes(&[1, 2, 3]);
    run(
        &mut c,
        "flip_targets",
        json!({"targets":all,"axis":"horizontal"}),
    );
    let mut lefts: Vec<_> = boxes(&c).iter().map(|b| b[0]).collect();
    lefts.sort_by(f64::total_cmp);
    assert_eq!(lefts, [20., 35., 50.]);
    // It now runs to the left, and goes on that way.
    run(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[1]),"layout":grid(3, 1, 8.)}),
    );
    let lefts: Vec<_> = boxes(&c).iter().map(|b| b[0]).collect();
    assert_eq!(lefts, [50., 32., 14.]);
    assert_eq!(c.document().arrays.len(), 1);
}

#[test]
fn a_copy_changed_or_deleted_on_its_own_leaves_the_array() {
    let mut c = row();
    run(
        &mut c,
        "translate_targets",
        json!({"targets":shapes(&[2]),"delta_x":0,"delta_y":40}),
    );
    assert_eq!(c.document().arrays[0].copies, [vec![None], vec![Some(3)]]);
    run(
        &mut c,
        "translate_targets",
        json!({"targets":shapes(&[1]),"delta_x":0,"delta_y":5}),
    );
    // The changed copy stays, the other follows.
    assert_eq!(boxed(&c, 2), [35., 60., 10., 10.]);
    assert_eq!(boxed(&c, 3), [50., 25., 10., 10.]);
    // Laying the array out again fills the gap.
    run(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[1]),"layout":grid(3, 1, 5.)}),
    );
    assert_eq!(boxed(&c, 4), [35., 25., 10., 10.]);
    run(&mut c, "delete_targets", json!({"targets":shapes(&[3, 4])}));
    assert!(c.document().arrays.is_empty());
    // Without its source, the copies are ordinary objects.
    assert!(c.undo());
    run(&mut c, "delete_targets", json!({"targets":shapes(&[1])}));
    assert!(c.document().arrays.is_empty());
    assert_eq!(c.document().shapes.len(), 3);
}

#[test]
fn release_leaves_the_copies_as_ordinary_objects() {
    let mut c = row();
    let before = boxes(&c);
    assert_eq!(
        run(&mut c, "release_array", json!({"targets":shapes(&[3])}))["released"],
        1
    );
    assert_eq!(boxes(&c), before);
    run(
        &mut c,
        "translate_targets",
        json!({"targets":shapes(&[1]),"delta_x":0,"delta_y":9}),
    );
    assert_eq!(boxed(&c, 2), before[1]);
    let error = refused(&mut c, "release_array", json!({"targets":shapes(&[1])}));
    assert!(error.contains("Select an array"), "{error}");
}

#[test]
fn groups_inside_and_around_an_array_keep_working() {
    let mut c = Controller::new();
    for x in [20, 32] {
        let square = json!({"x":x,"y":20,"width":10,"height":10});
        run(&mut c, "add_rectangle", square);
    }
    run(&mut c, "group_targets", json!({"targets":shapes(&[1, 2])}));
    let group = json!([{"kind":"group","id":1}]);
    run(
        &mut c,
        "array_targets",
        json!({"targets":group,"layout":grid(1, 2, 5.)}),
    );
    assert_eq!(c.document().groups.len(), 2);
    // Group the whole array, then make it longer: new copies join the group.
    let both = json!([{"kind":"group","id":1},{"kind":"group","id":2}]);
    let whole = run(&mut c, "group_targets", json!({"targets":both}))["group_id"].clone();
    run(
        &mut c,
        "edit_array",
        json!({"targets":[{"kind":"group","id":whole}],"layout":grid(1, 3, 5.)}),
    );
    let outer = (c.document().groups.iter())
        .find(|g| json!(g.id) == whole)
        .unwrap();
    assert_eq!(outer.members.len(), 3);
    assert_eq!(c.document().groups.len(), 4);
    assert_eq!(c.document().shapes.len(), 6);
    // Taking one shape out of the source takes it out of every copy.
    run(&mut c, "delete_targets", json!({"targets":shapes(&[2])}));
    assert_eq!(c.document().shapes.len(), 3);
    assert_eq!(c.document().arrays[0].copies.len(), 2);
    assert!(c.undo());
    assert_eq!(c.document().shapes.len(), 6);
    // Ungrouping changes nothing about the array.
    run(
        &mut c,
        "ungroup_targets",
        json!({"targets":[{"kind":"group","id":whole}]}),
    );
    run(&mut c, "ungroup_targets", json!({"targets":group}));
    run(
        &mut c,
        "translate_targets",
        json!({"targets":shapes(&[1, 2]),"delta_x":3,"delta_y":0}),
    );
    assert_eq!(boxes(&c)[4][0], 23.);
}

#[test]
fn copies_follow_the_path_they_lie_on() {
    let mut c = Controller::new();
    run(
        &mut c,
        "add_rectangle",
        json!({"x":200,"y":200,"width":4,"height":4}),
    );
    let epoch = c.vector_state().selection_epoch;
    run(
        &mut c,
        "create_line",
        json!({"start":{"x":20,"y":50},"end_point":{"x":60,"y":0},"expected_selection_epoch":epoch}),
    );
    let layout = json!({"kind":"path","path":2,"spacing_mm":20});
    run(
        &mut c,
        "array_targets",
        json!({"targets":shapes(&[1]),"layout":layout}),
    );
    assert_eq!(c.document().shapes.len(), 6);
    // A longer path takes more copies; a moved one takes them along.
    run(&mut c, "set_line", json!({"id":2,"length_mm":80}));
    assert_eq!(c.document().shapes.len(), 7);
    run(
        &mut c,
        "translate_targets",
        json!({"targets":shapes(&[2]),"delta_x":0,"delta_y":10}),
    );
    assert_eq!(boxed(&c, 3), [18., 58., 4., 4.]);
    // Turned with its path and source, the whole stays together.
    let all: Vec<u64> = c.document().shapes.iter().map(|s| s.id()).collect();
    run(
        &mut c,
        "rotate_targets",
        json!({"targets":shapes(&all),"degrees":30}),
    );
    let turned = boxes(&c);
    run(
        &mut c,
        "set_power_scale",
        json!({"targets":shapes(&[1]),"percent":90}),
    );
    assert_eq!(boxes(&c), turned);
    let error = refused(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[1]),"layout":{"kind":"path","path":3,"copies":4}}),
    );
    assert!(error.contains("part of the array"), "{error}");
}

fn serials(c: &Controller) -> Vec<String> {
    (c.document().shapes.iter())
        .map(|shape| match shape {
            Shape::Text { spec, .. } => {
                let variables = spec.variables.as_ref().unwrap();
                variables.resolve(&spec.text).unwrap().0
            }
            _ => panic!("a text"),
        })
        .collect()
}

#[test]
fn serial_numbers_count_from_copy_to_copy_and_on_to_the_next_batch() {
    let mut c = Controller::new();
    run(
        &mut c,
        "add_text",
        json!({"spec":{"text":"{serial}","font":{"family":"Lato"},"font_size_pt":20,
            "variables":{"serial_start":7,"serial_digits":3}},
            "placement":{"center_x_mm":40,"baseline_y_mm":40}}),
    );
    let layout = json!({"kind":"grid","columns":1,"rows":4,"x_spacing":0,"y_spacing":20,
        "spacing":"center_to_center"});
    run(
        &mut c,
        "array_targets",
        json!({"targets":shapes(&[1]),"layout":layout}),
    );
    assert_eq!(serials(&c), ["007", "008", "009", "010"]);
    run(&mut c, "advance_text_variables", json!({"by":1}));
    assert_eq!(serials(&c), ["011", "012", "013", "014"]);
    run(&mut c, "advance_text_variables", json!({"by":-1}));
    assert_eq!(serials(&c), ["007", "008", "009", "010"]);
    // Released, each keeps the number it has.
    run(&mut c, "release_array", json!({"targets":shapes(&[1])}));
    assert_eq!(serials(&c), ["007", "008", "009", "010"]);
}

#[test]
fn an_array_of_an_array_follows_too() {
    let mut c = row();
    let all = shapes(&[1, 2, 3]);
    run(
        &mut c,
        "array_targets",
        json!({"targets":all,"layout":grid(1, 2, 5.)}),
    );
    assert_eq!(c.document().shapes.len(), 6);
    run(
        &mut c,
        "set_corner_radius",
        json!({"targets":shapes(&[1]),"radius":2}),
    );
    assert!(
        (c.document().shapes.iter())
            .all(|s| matches!(s, Shape::Rectangle { corners, .. } if corners.radius == 2.))
    );
    // A longer row is longer in its copy as well.
    run(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[2]),"layout":grid(4, 1, 5.)}),
    );
    assert_eq!(c.document().shapes.len(), 8);
    let mut found = boxes(&c);
    found.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let expected: Vec<_> = [20., 35., 50., 65.]
        .iter()
        .flat_map(|x| [[*x, 20., 10., 10.], [*x, 35., 10., 10.]])
        .collect();
    assert_eq!(found, expected);
    run(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&[2]),"layout":grid(2, 1, 5.)}),
    );
    assert_eq!(c.document().shapes.len(), 4);
}

#[test]
fn arrays_survive_saving_sheets_and_the_clipboard_and_old_projects_open() {
    let mut c = row();
    let json = c.document().to_json().unwrap();
    assert_eq!(&Document::from_json(&json).unwrap(), c.document());
    // A project from before arrays were kept has no such field.
    let mut old: Value = serde_json::from_slice(&json).unwrap();
    old.as_object_mut().unwrap().remove("arrays").unwrap();
    let mut opened = Controller::new();
    opened
        .load_json(&serde_json::to_vec(&old).unwrap())
        .unwrap();
    assert!(opened.document().arrays.is_empty());
    assert_eq!(opened.document().shapes, c.document().shapes);
    // The whole array is copied as one; a part of it as plain objects.
    let all = [1, 2, 3].map(|id| T::Shape { id });
    let whole = c.copy_fragment(&all).unwrap();
    let whole = c
        .decode_clipboard_fragment(&whole.encode().unwrap())
        .unwrap();
    let part = c.copy_fragment(&all[1..]).unwrap();
    let paste = |c: &mut Controller, fragment| {
        let guard = c.clipboard_guard().unwrap();
        c.paste_fragment(fragment, PastePlacement::Ordinary, &guard)
            .unwrap()
            .inserted
            .shape_ids
    };
    run(&mut c, "add_sheet", json!({}));
    let first = paste(&mut c, &whole);
    paste(&mut c, &part);
    assert_eq!(c.document().arrays.len(), 1);
    assert_eq!(c.document().arrays[0].source, first[..1]);
    run(
        &mut c,
        "edit_array",
        json!({"targets":shapes(&first[..1]),"layout":grid(5, 1, 5.)}),
    );
    assert_eq!(c.document().shapes.len(), 7);
    // The first sheet's array is as it was.
    let sheet = c.sheet_document(1).unwrap();
    assert_eq!((sheet.arrays.len(), sheet.shapes.len()), (1, 3));
}

#[test]
fn imported_artwork_joins_a_sheet_with_an_array_and_can_be_arrayed() {
    let mut c = row();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><path d="M2 2H8V8H2Z"/><path d="M12 2H18V8H12Z"/></svg>"#;
    c.import_svg_design(svg).unwrap();
    assert_eq!(c.document().arrays.len(), 1);
    let imported = c.selection_targets().to_vec();
    let shapes_before = c.document().shapes.len();
    run(
        &mut c,
        "array_targets",
        json!({"targets":imported,"layout":grid(1, 3, 2.)}),
    );
    let added = shapes_before - 3;
    assert_eq!(c.document().shapes.len(), shapes_before + 2 * added);
    run(
        &mut c,
        "set_power_scale",
        json!({"targets":imported,"percent":70}),
    );
    let scaled = (c.document().shapes.iter())
        .filter(|s| c.document().power_scale(s.id()) == 70.)
        .count();
    assert_eq!(scaled, 3 * added);
}
