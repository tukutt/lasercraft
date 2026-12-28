//! `export_file`: each format read back by something other than its writer,
//! and measured in millimetres.
use lasercraft::{Controller, automation::run_action};
use serde_json::{Value, json};
use std::path::PathBuf;

fn path(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/export-tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{}-{name}", std::process::id()))
}

fn act(controller: &mut Controller, action: &str, arguments: Value) -> Value {
    run_action(controller, action, arguments).unwrap_or_else(|error| panic!("{action}: {error:?}"))
}

fn export(
    controller: &mut Controller,
    name: &str,
    options: Value,
) -> Result<(Value, Vec<u8>), String> {
    let path = path(name);
    let mut arguments = json!({ "path": path });
    let all = arguments.as_object_mut().unwrap();
    all.extend(options.as_object().unwrap().clone());
    let result = run_action(controller, "export_file", arguments).map_err(|e| e.message);
    let bytes = std::fs::read(&path);
    _ = std::fs::remove_file(&path);
    let result = result.inspect_err(|_| assert!(bytes.is_err(), "a refusal wrote a file"))?;
    Ok((result, bytes.unwrap()))
}

fn select(controller: &mut Controller, id: u64) {
    act(
        controller,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
}

/// A 40 × 10 mm rectangle at (20, 30), scored.
fn rectangle() -> (Controller, u64) {
    let mut controller = Controller::new();
    let id = act(
        &mut controller,
        "add_rectangle",
        json!({"x":20,"y":30,"width":40,"height":10}),
    )["id"]
        .as_u64()
        .unwrap();
    operation(&mut controller, id, "score");
    (controller, id)
}

fn operation(controller: &mut Controller, id: u64, operation: &str) {
    let epoch = controller.vector_state().selection_epoch;
    act(
        controller,
        "set_vector_operation",
        json!({"shape_id":id,"operation":operation,"expected_selection_epoch":epoch}),
    );
}

/// The 10 × 5 px picture's left half is red, its right half see-through.
fn add_picture(controller: &mut Controller, x: f64, y: f64) -> u64 {
    let picture = image::RgbaImage::from_fn(10, 5, |x, _| {
        image::Rgba(if x < 5 { [255, 0, 0, 255] } else { [0; 4] })
    });
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let id = controller
        .import_bitmap(png.get_ref(), Default::default())
        .unwrap()
        .id;
    controller.set_bounds(id, x, y, 10., 5.).unwrap();
    id
}

/// The group code and value pairs of a text DXF.
fn dxf_pairs(bytes: &[u8]) -> Vec<(i32, String)> {
    let text = std::str::from_utf8(bytes).unwrap();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines.len() % 2, 0);
    lines
        .chunks(2)
        .map(|pair| (pair[0].parse().unwrap(), pair[1].to_owned()))
        .collect()
}

/// A polyline's layer, whether it is closed and its corners.
type Polyline = (String, bool, Vec<(f64, f64)>);

fn dxf_polylines(pairs: &[(i32, String)]) -> Vec<Polyline> {
    let mut found = Vec::new();
    let mut inside = false;
    for (code, value) in pairs {
        if *code == 0 {
            inside = value == "LWPOLYLINE";
            if inside {
                found.push((String::new(), false, Vec::new()));
            }
        }
        let (true, Some(last)) = (inside, found.last_mut()) else {
            continue;
        };
        match code {
            8 => last.0 = value.clone(),
            70 => last.1 = value.parse::<i32>().unwrap() & 1 == 1,
            10 => last.2.push((value.parse().unwrap(), f64::NAN)),
            20 => last.2.last_mut().unwrap().1 = value.parse().unwrap(),
            _ => {}
        }
    }
    found
}

#[test]
fn a_dxf_is_in_millimetres_with_y_up_and_closed_outlines() {
    let (mut controller, _) = rectangle();
    let (result, bytes) = export(&mut controller, "sheet.dxf", json!({})).unwrap();
    assert_eq!(result["warnings"], json!([]));
    let pairs = dxf_pairs(&bytes);
    let units = pairs.iter().position(|p| p.1 == "$INSUNITS").unwrap();
    assert_eq!(pairs[units + 1], (70, "4".into()), "millimetres");
    let polylines = dxf_polylines(&pairs);
    assert_eq!(polylines.len(), 1);
    assert!(polylines[0].1);
    // The sheet is 300 mm tall and DXF counts up from its bottom.
    let mut corners = polylines[0].2.clone();
    corners.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        corners,
        [(20., 260.), (20., 270.), (60., 260.), (60., 270.)]
    );
}

#[test]
fn a_dxf_circle_stays_within_a_hundredth_of_a_millimetre() {
    let mut controller = Controller::new();
    act(
        &mut controller,
        "import_svg_design",
        json!({"svg":r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><circle cx="50" cy="50" r="40" fill="none" stroke="black"/></svg>"#}),
    );
    let (x, y, width, height) = controller.document().shapes[0].bounds();
    let centre = (x + width / 2., 300. - y - height / 2.);
    let (_, bytes) = export(&mut controller, "circle.dxf", json!({})).unwrap();
    let polylines = dxf_polylines(&dxf_pairs(&bytes));
    let points = &polylines[0].2;
    assert!(points.len() > 30);
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
        for p in [*a, ((a.0 + b.0) / 2., (a.1 + b.1) / 2.)] {
            let radius = (p.0 - centre.0).hypot(p.1 - centre.1);
            assert!((radius - width / 2.).abs() < 0.011, "{radius}");
        }
    }
}

#[test]
fn a_pdf_is_at_real_size() {
    let (mut controller, _) = rectangle();
    let (_, bytes) = export(&mut controller, "sheet.pdf", json!({})).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.5"));
    let text = String::from_utf8_lossy(&bytes);
    let page = text.split("/MediaBox").nth(1).unwrap();
    let page = &page[page.find('[').unwrap() + 1..page.find(']').unwrap()];
    let size: Vec<f64> = page
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    assert_eq!(size[..2], [0., 0.]);
    for side in &size[2..] {
        assert!((side * 25.4 / 72. - 300.).abs() < 1e-3, "{side} pt");
    }
    // The PDF importer reads points and counts them down the page again.
    let mut reopened = Controller::new();
    let source = path("reopen.pdf");
    std::fs::write(&source, &bytes).unwrap();
    act(
        &mut reopened,
        "import_design_file",
        json!({ "path": source }),
    );
    std::fs::remove_file(source).unwrap();
    let (_, _, width, height) = reopened.document().shapes[0].bounds();
    assert!((width - 40.).abs() < 1e-3 && (height - 10.).abs() < 1e-3);
}

#[test]
fn a_png_has_the_chosen_resolution_and_fills_what_is_engraved() {
    let (mut controller, id) = rectangle();
    let picture = add_picture(&mut controller, 100., 100.);
    // 254 DPI is ten pixels to the millimetre.
    let picture_of = |controller: &mut Controller, options: Value| {
        let (result, bytes) = export(controller, "sheet.png", options).unwrap();
        let info = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .unwrap();
        let dims = info.info().pixel_dims.unwrap();
        assert_eq!((dims.xppu, dims.unit), (10_000, png::Unit::Meter));
        (result, image::load_from_memory(&bytes).unwrap().to_rgb8())
    };
    let (_, sheet) = picture_of(&mut controller, json!({"dpi":254}));
    assert_eq!(sheet.dimensions(), (3000, 3000));
    let white = [255; 3];
    assert_eq!(sheet.get_pixel(200, 350).0, [0; 3], "the left side");
    assert_eq!(sheet.get_pixel(400, 350).0, white, "a scored inside");
    assert_eq!(sheet.get_pixel(1020, 1020).0, [255, 0, 0]);
    assert_eq!(sheet.get_pixel(1080, 1020).0, white, "see-through");
    assert_eq!(sheet.get_pixel(990, 1020).0, white);

    operation(&mut controller, id, "fill");
    let (_, sheet) = picture_of(&mut controller, json!({"dpi":254}));
    assert_eq!(sheet.get_pixel(400, 350).0, [0; 3], "an engraved inside");

    // A selection is cropped to its own size.
    select(&mut controller, picture);
    let (result, crop) = picture_of(&mut controller, json!({"dpi":254,"selection_only":true}));
    assert_eq!(crop.dimensions(), (100, 50));
    for (side, mm) in [("x", 100.), ("y", 100.), ("width", 10.), ("height", 5.)] {
        assert!((result["page"][side].as_f64().unwrap() - mm).abs() < 1e-9);
    }
    assert_eq!(crop.get_pixel(20, 20).0, [255, 0, 0]);
}

#[test]
fn registration_marks_are_drawn_where_the_reply_says() {
    let (mut controller, id) = rectangle();
    operation(&mut controller, id, "fill");
    select(&mut controller, id);
    let options = json!({"dpi":254,"selection_only":true,"registration_marks":true});
    let (result, bytes) = export(&mut controller, "marks.png", options).unwrap();
    assert_eq!(
        result["registration_marks"],
        json!([
            {"x":12.0,"y":22.0},{"x":68.0,"y":22.0},{"x":68.0,"y":48.0},{"x":12.0,"y":48.0}
        ])
    );
    assert_eq!(result["warnings"], json!([]));
    // Print and cut offers the same marks to align to.
    let offered = controller.document().registration_marks().unwrap();
    assert_eq!(json!(offered), result["registration_marks"]);
    let picture = image::load_from_memory(&bytes).unwrap().to_rgb8();
    let page = |axis: &str| result["page"][axis].as_f64().unwrap();
    let ink = |x: f64, y: f64| {
        let at = |mm: f64, axis| ((mm - page(axis)) * 10.) as u32;
        picture.get_pixel(at(x, "x"), at(y, "y")).0[0] < 128
    };
    for mark in result["registration_marks"].as_array().unwrap() {
        let (x, y) = (mark["x"].as_f64().unwrap(), mark["y"].as_f64().unwrap());
        assert!(ink(x, y) && ink(x + 3.5, y) && ink(x, y - 3.5));
        let ring = 2. * std::f64::consts::FRAC_1_SQRT_2;
        assert!(ink(x + ring, y + ring) && !ink(x + 1., y + 1.));
    }

    let options = json!({"selection_only":true,"registration_marks":true});
    let (_, bytes) = export(&mut controller, "marks.dxf", options).unwrap();
    let polylines = dxf_polylines(&dxf_pairs(&bytes));
    let marks = polylines.iter().filter(|p| p.0 == "Registration marks");
    // Two lines and a ring each.
    assert_eq!(marks.count(), 12);

    // Marks around artwork at the edge are off the sheet, and the reply says so.
    controller.set_bounds(id, 2., 30., 40., 10.).unwrap();
    let (result, _) = export(
        &mut controller,
        "edge.pdf",
        json!({"registration_marks":true}),
    )
    .unwrap();
    assert!(
        result["warnings"][0]
            .as_str()
            .unwrap()
            .contains("off the sheet")
    );
    assert!(result["page"]["x"].as_f64().unwrap() < -9.);
}

#[test]
fn hidden_objects_and_what_a_mask_hides_are_left_out() {
    let (mut controller, _) = rectangle();
    let hidden = act(
        &mut controller,
        "add_rectangle",
        json!({"x":100,"y":100,"width":5,"height":5}),
    )["id"]
        .clone();
    act(
        &mut controller,
        "set_object_state",
        json!({"targets":[{"kind":"shape","id":hidden}],"hidden":true}),
    );
    let (_, bytes) = export(&mut controller, "hidden.dxf", json!({})).unwrap();
    assert_eq!(dxf_polylines(&dxf_pairs(&bytes)).len(), 1);
    let (_, svg) = export(&mut controller, "hidden.svg", json!({})).unwrap();
    assert_eq!(String::from_utf8(svg).unwrap().matches("<rect").count(), 1);

    // A mask over the rectangle's left half; the mask itself is not drawn.
    let mask = act(
        &mut controller,
        "add_rectangle",
        json!({"x":10,"y":20,"width":30,"height":30}),
    )["id"]
        .as_u64()
        .unwrap();
    let mut document = controller.document().clone();
    document.make_clip_mask(mask, vec![1], false).unwrap();
    let exported = document
        .export(&lasercraft::export::ExportOptions {
            format: lasercraft::export::ExportFormat::Dxf,
            only: None,
            dpi: 300,
            registration_marks: false,
        })
        .unwrap();
    let polylines = dxf_polylines(&dxf_pairs(&exported.bytes));
    assert_eq!(polylines.len(), 1);
    let right = polylines[0].2.iter().map(|p| p.0).fold(0., f64::max);
    assert!((right - 40.).abs() < 1e-3, "{right}");
}

#[test]
fn a_selection_exports_as_a_cropped_filled_svg() {
    let (mut controller, id) = rectangle();
    operation(&mut controller, id, "fill");
    act(
        &mut controller,
        "add_rectangle",
        json!({"x":100,"y":100,"width":5,"height":5}),
    );
    select(&mut controller, id);
    let (_, svg) = export(
        &mut controller,
        "selection.svg",
        json!({"selection_only":true}),
    )
    .unwrap();
    let svg = String::from_utf8(svg).unwrap();
    assert!(
        svg.contains(r#"width="40mm" height="10mm" viewBox="20 30 40 10""#),
        "{svg}"
    );
    assert_eq!(svg.matches("<rect").count(), 1);
    assert!(svg.contains(r##"fill="#000" stroke="none"/>"##), "{svg}");
}

#[test]
fn exports_that_cannot_be_right_are_refused() {
    let (mut controller, _) = rectangle();
    let mut refused =
        |name: &str, options: Value| export(&mut controller, name, options).expect_err(name);
    assert!(refused("plate.eps", json!({})).contains(".svg, .pdf, .dxf or .png"));
    assert!(refused("plate", json!({})).contains(".svg, .pdf, .dxf or .png"));
    assert!(refused("plate.pdf", json!({"dpi":300})).contains("Only a PNG"));
    assert!(refused("plate.png", json!({"dpi":9})).contains("10 to 2400"));
    // 28,346 pixels a side.
    assert!(refused("plate.png", json!({"dpi":2400})).contains("lower resolution"));

    let mut empty = Controller::new();
    let error = export(&mut empty, "a.pdf", json!({"selection_only":true})).unwrap_err();
    assert_eq!(error, "Select objects to export");
    let error = export(&mut empty, "a.pdf", json!({"registration_marks":true})).unwrap_err();
    assert!(error.contains("nothing visible"));
    add_picture(&mut empty, 10., 10.);
    let error = export(&mut empty, "a.dxf", json!({})).unwrap_err();
    assert!(error.contains("can't hold images"));
    act(
        &mut empty,
        "add_rectangle",
        json!({"x":20,"y":30,"width":40,"height":10}),
    );
    let (result, _) = export(&mut empty, "a.dxf", json!({})).unwrap();
    assert_eq!(
        result["warnings"],
        json!(["A DXF file can't hold images; left out: 1"])
    );
}
