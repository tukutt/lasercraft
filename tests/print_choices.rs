//! Which images are printed and the colours of shapes, through the commands.
use lasercraft::{Controller, controller::SelectionChange, tool::Tool};
use serde_json::{Value, json};

fn run(c: &mut Controller, action: &str, arguments: Value) -> Value {
    lasercraft::automation::run_action(c, action, arguments)
        .unwrap_or_else(|error| panic!("{action}: {error:?}"))
}

/// A square on layer 1 and a 20 mm picture.
fn design() -> (Controller, Value, Value, u64) {
    let mut c = Controller::new();
    let square = c.add_rectangle(10., 10., 10., 10.).unwrap();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm"><circle cx="20" cy="20" r="20" fill="#00a0ff"/></svg>"##;
    let picture = c.import_bitmap(svg, Default::default()).unwrap().id;
    let target = |id: u64| json!([{"kind":"shape","id":id}]);
    (c, target(square), target(picture), picture)
}

#[test]
fn a_picture_moves_between_the_laser_and_print_layers() {
    let (mut c, square, picture, id) = design();
    let start = c.document().clone();
    let refused = |c: &mut Controller, action: &str, arguments: Value| {
        assert!(lasercraft::automation::run_action(c, action, arguments).is_err());
    };
    refused(
        &mut c,
        "set_images_printed",
        json!({"targets":square,"printed":true}),
    );
    refused(
        &mut c,
        "set_images_printed",
        json!({"targets":picture,"printed":true,"layer":1}),
    );
    refused(
        &mut c,
        "set_targets_layer",
        json!({"targets":picture,"layer":3}),
    );
    run(
        &mut c,
        "set_images_printed",
        json!({"targets":picture,"printed":true}),
    );
    let layer = c.document().image_print_layer(id).unwrap();
    assert_eq!(
        c.cut_list()[0].layer,
        layer,
        "printed before the laser cuts"
    );
    assert_eq!(c.document().tool_runs()[0].tool, Tool::Inkjet);
    // Another colour makes another print layer, and the old one stays, empty.
    run(
        &mut c,
        "set_targets_layer",
        json!({"targets":picture,"layer":9}),
    );
    assert_eq!(c.document().image_print_layer(id), Some(9));
    assert!(!c.document().layer_has_objects(layer));
    assert!(c.document().layer(layer).is_some());
    refused(
        &mut c,
        "set_targets_layer",
        json!({"targets":picture,"layer":1}),
    );
    run(
        &mut c,
        "set_images_printed",
        json!({"targets":picture,"printed":false}),
    );
    assert_eq!(c.document().tool_runs(), start.tool_runs());
    while c.undo() {}
    assert!(c.document().shapes.is_empty());
}

#[test]
fn a_printed_picture_is_still_printed_in_the_project_it_is_pasted_in() {
    let (mut c, _, picture, id) = design();
    run(
        &mut c,
        "set_images_printed",
        json!({"targets":picture,"printed":true}),
    );
    let target = lasercraft::composition::SelectionTarget::Shape { id };
    c.select_targets(vec![target], SelectionChange::Replace)
        .unwrap();
    let fragment = c.copy_fragment(&[target]).unwrap();
    let mut other = Controller::new();
    let guard = other.clipboard_guard().unwrap();
    let position = lasercraft::model::Point { x: 100., y: 100. };
    let placement = lasercraft::clipboard::PastePlacement::Pointer { position };
    other.paste_fragment(&fragment, placement, &guard).unwrap();
    let pasted = other.document().shapes[0].id();
    // What is drawn beside it is not printed.
    let outline = other.add_rectangle(10., 10., 10., 10.).unwrap();
    assert_eq!(other.document().shape_tool(outline), Tool::Laser);
    assert_eq!(other.document().shape_tool(pasted), Tool::Inkjet);
}

#[test]
fn the_command_sets_the_colours_of_shapes_only() {
    let (mut c, square, picture, _) = design();
    let both = json!([square[0], picture[0]]);
    run(
        &mut c,
        "set_print_colours",
        json!({"targets":both,"fill":"none","line":"#12ab34","line_width_mm":1.5}),
    );
    let paint = c.document().print_paint(&c.document().shapes[0]);
    assert_eq!((paint.fill, paint.line_width_mm), (None, 1.5));
    assert_eq!(paint.line.unwrap().to_string(), "#12AB34");
    assert_eq!(c.document().print_styles.len(), 1);
    for wrong in [
        json!({"targets":square,"fill":"red"}),
        json!({"targets":square,"line_width_mm":0}),
        json!({"targets":picture,"fill":"#000000"}),
    ] {
        assert!(lasercraft::automation::run_action(&mut c, "set_print_colours", wrong).is_err());
    }
}
