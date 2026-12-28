//! Slanting objects: `skew_targets` on every kind of artwork.
use lasercraft::handles::ResizeAnchor;
use lasercraft::model::{Document, Shape};
use lasercraft::score::PlanarTranslation;
use lasercraft::text::{FontRegistry, TextPlacement, TextSpec};
use lasercraft::{composition::SelectionTarget, controller::Controller};

fn target(id: u64) -> SelectionTarget {
    SelectionTarget::Shape { id }
}
fn close(got: (f64, f64, f64, f64), want: (f64, f64, f64, f64)) {
    for (a, b) in [
        (got.0, want.0),
        (got.1, want.1),
        (got.2, want.2),
        (got.3, want.3),
    ] {
        assert!((a - b).abs() < 1e-6, "{got:?} is not {want:?}");
    }
}

#[test]
fn a_skew_leans_the_top_right_and_lowers_the_right_side() {
    let mut c = Controller::new();
    let id = c.add_rectangle(100., 100., 40., 20.).unwrap();
    // 45 degrees moves the top as far as the box is high, about its centre.
    assert!(
        c.skew_targets(&[target(id)], 45., 0., ResizeAnchor::Center)
            .unwrap()
    );
    close(c.document().shapes[0].bounds(), (90., 100., 60., 20.));
    let transform = c.document().shapes[0].transform();
    assert!(transform.skew_x < 0., "the top goes right: {transform:?}");
    assert!(c.undo());

    // Held by its left side, the right side drops by its width.
    c.skew_targets(&[target(id)], 0., 45., ResizeAnchor::Left)
        .unwrap();
    close(c.document().shapes[0].bounds(), (100., 100., 40., 60.));
    assert!(c.document().shapes[0].transform().skew_y > 0.);

    // The opposite angle puts it back; the project keeps the slant.
    let saved = Document::from_json(&c.json().unwrap()).unwrap();
    assert_eq!(c.document(), &saved);
    c.skew_targets(&[target(id)], 0., -45., ResizeAnchor::Left)
        .unwrap();
    close(c.document().shapes[0].bounds(), (100., 100., 40., 20.));
}

#[test]
fn text_pictures_and_groups_slant_and_still_compile() {
    let mut c = Controller::new();
    let spec = TextSpec::new("ABC", FontRegistry::standard().list()[0].clone(), 24.);
    let placement = TextPlacement::Centered {
        center_x_mm: 100.,
        baseline_y_mm: 100.,
    };
    let text = c.add_text(spec.clone(), placement).unwrap();
    let ellipse = c.add_ellipse(150., 150., 20., 10.).unwrap();
    let before = [0, 1].map(|i| c.document().shapes[i].bounds());
    let group = c.group_targets(&[target(text), target(ellipse)]).unwrap();
    let group = SelectionTarget::Group { id: group.group_id };
    c.skew_targets(&[group], 20., 0., ResizeAnchor::Center)
        .unwrap();
    let after = [0, 1].map(|i| c.document().shapes[i].bounds());
    // One slant for the whole group: the upper object goes right, the lower left.
    let middle = |b: (f64, f64, f64, f64)| b.0 + b.2 / 2.;
    assert!(middle(after[0]) > middle(before[0]) + 1.);
    assert!(middle(after[1]) < middle(before[1]) - 1.);
    assert_eq!(after[1].1, before[1].1);

    // The text stays text, and new content keeps the slant.
    let skew = c.document().shapes[0].transform().skew_x;
    let spec = TextSpec {
        text: "EDIT".into(),
        ..spec
    };
    c.set_text(text, spec).unwrap();
    assert!(matches!(c.document().shapes[0], Shape::Text { .. }));
    assert_eq!(c.document().shapes[0].transform().skew_x, skew);
    let output = lasercraft::processing::compile_processing_document(
        c.document(),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert_eq!(output.items.len(), 2);
}

#[test]
fn a_picture_slants_and_its_empty_corners_stay_unburned() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::GrayImage::from_pixel(40, 40, image::Luma([0]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut c = Controller::new();
    let options = lasercraft::raster::BitmapImportOptions {
        width_mm: Some(20.),
    };
    c.import_bitmap(&png.into_inner(), options).unwrap();
    let before = c.document().shapes[0].bounds();
    c.skew_targets(&[target(1)], 45., 0., ResizeAnchor::Center)
        .unwrap();
    close(
        c.document().shapes[0].bounds(),
        (before.0 - 10., before.1, 40., 20.),
    );
    let Shape::Bitmap {
        asset,
        transform,
        engrave,
        ..
    } = &c.document().shapes[0]
    else {
        panic!("still a picture")
    };
    let burned =
        lasercraft::raster_preprocess::preprocess_affine(asset, *transform, *engrave).unwrap();
    let (width, height) = burned.dimensions();
    let at = |x: f64, y: f64| {
        let column = (f64::from(width) * x) as usize;
        burned.pixels()[(f64::from(height) * y) as usize * width as usize + column]
    };
    assert_eq!([at(0.05, 0.05), at(0.95, 0.95)], [255, 255]);
    assert_eq!([at(0.95, 0.05), at(0.5, 0.5), at(0.05, 0.95)], [0, 0, 0]);
}

#[test]
fn a_skew_that_leaves_the_bed_or_flattens_changes_nothing() {
    let mut c = Controller::new();
    let id = c.add_rectangle(2., 100., 40., 120.).unwrap();
    let before = c.document().clone();
    let off = c.skew_targets(&[target(id)], 80., 0., ResizeAnchor::BottomLeft);
    assert!(off.is_err(), "the top would be 680 mm to the right");
    for (horizontal, vertical) in [
        (81., 0.),
        (0., -90.),
        (f64::NAN, 0.),
        (45., -45.),
        (60., -60.),
    ] {
        let refused = c.skew_targets(&[target(id)], horizontal, vertical, ResizeAnchor::Center);
        assert!(refused.is_err(), "{horizontal} {vertical}");
    }
    assert!(
        !c.skew_targets(&[target(id)], 0., 0., ResizeAnchor::Center)
            .unwrap()
    );
    assert_eq!(c.document(), &before);
}
