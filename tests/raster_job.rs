use lasercraft::ErrorCode;
use lasercraft::{
    curves::CurveTransform,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
    model::{Document, Shape},
    prepared_processing::PreparedItem,
    raster::{self, EngraveSettings, RasterAssetRef},
    score::PlanarTranslation,
};
fn context(distance: Option<f64>) -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29.0, 0.0),
        manual_distance_mm: distance,
    }
}
fn document() -> Document {
    let mut d = Document::default();
    d.shapes.push(Shape::Bitmap {
        id: 1,
        asset: RasterAssetRef::new(
            raster::decode_png(include_bytes!(
                "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
            ))
            .unwrap(),
        ),
        transform: CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 10.0 / 16.0,
            scale_y: 7.5 / 12.0,
            translate_x: 147.178,
            translate_y: 147.883,
        },
        engrave: EngraveSettings {
            passes: 2,
            ..Default::default()
        },
    });
    d
}
#[test]
fn exact_raster_fixture_envelopes_and_manual_distance() {
    let d = document();
    let before = d.clone();
    let observed: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-017/observed.json"
    ))
    .unwrap();
    let focused = prepare_planar_job(&d, context(Some(10.0))).unwrap();
    assert_eq!(
        raster::sha256(focused.gcode.as_bytes()),
        observed["input_hashes"]["JOB017-gcode.txt"]
            .as_str()
            .unwrap()
    );
    assert_eq!(d, before);
    let neutral = prepare_planar_job(&d, context(None)).unwrap();
    assert_eq!(
        raster::sha256(neutral.gcode.as_bytes()),
        "e951631b878e4ac9edda4d9b2e78c81f6092502fdc0a453268871f59d8296ad9"
    );
    assert_eq!(focused.gcode.replace("G0Z10.000\n", ""), neutral.gcode);
    assert_eq!(neutral.gcode.matches("# M1 LITE BITMAP START").count(), 2);
    assert_eq!(focused.gcode.matches("G0Z10.000\n").count(), 2);
    let PreparedItem::Raster(item) = &focused.processing.items[0] else {
        panic!()
    };
    assert_eq!((item.processed.width, item.processed.height), (60, 45));
    assert_eq!(
        item.processed.pixel_sha256,
        "7478109c086effa7f39ba68f99366eb00359861127a515e0319577df10efcd91"
    );
    assert_eq!(focused.processing.total_outline_length_mm, 0.0);
    assert!(item.processing_length_mm > 0.0);
    for pass in 0..2 {
        let metadata: Vec<_> = focused
            .motion_line_metadata
            .iter()
            .filter(|m| m.pass_index == pass)
            .collect();
        assert_eq!(metadata.len(), 792);
        let lines: Vec<_> = focused.gcode.lines().collect();
        for m in metadata {
            let line = lines[m.line_number as usize - 1];
            assert_eq!(m.object_id, 1);
            if line.starts_with("G0Z") || line.starts_with("G1F") {
                assert_eq!(m.row_index, None);
                assert_eq!(m.raster_phase, None);
            } else {
                assert!(m.row_index.is_some());
                assert!(m.raster_phase.is_some());
            }
        }
    }
}
#[test]
fn whole_failure_and_mixed_order() {
    let mut d = document();
    d.shapes.insert(
        0,
        Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 2,
            x: 20.0,
            y: 20.0,
            width: 5.0,
            height: 5.0,
        },
    );
    d.initialize_vector_bindings();
    let job = prepare_planar_job(&d, context(Some(10.0))).unwrap();
    assert_eq!(
        job.processing
            .items
            .iter()
            .map(|i| i.id())
            .collect::<Vec<_>>(),
        [2, 1]
    );
    assert!(
        job.gcode.find("LASER VECTOR START").unwrap() < job.gcode.find("BITMAP START").unwrap()
    );
    assert!(job.processing.total_outline_length_mm > 0.0);
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[255, 255, 255]).unwrap();
    }
    if let Shape::Bitmap { asset, .. } = &mut d.shapes[1] {
        *asset = RasterAssetRef::new(raster::decode_png(&encoded).unwrap());
    }
    let before = d.clone();
    let err = prepare_planar_job(&d, context(None)).unwrap_err();
    assert_eq!(err.code(), "raster_empty");
    assert!(err.to_string().contains("#1"));
    assert_eq!(d, before);
}

#[test]
fn shared_viewer_keeps_raster_attribution_and_atomic_rejections() {
    let d = document();
    let bytes = lasercraft::project::encode_project(&d).unwrap();
    let mut controller = lasercraft::controller::Controller::new();
    controller.load_project_bytes(&bytes).unwrap();
    let source = controller.document().clone();
    controller
        .begin_prepared_preview(context(Some(10.0)))
        .unwrap();
    let local = controller.prepared_preview_local().unwrap();
    assert!(
        local
            .timeline
            .vertices
            .iter()
            .any(|v| v.object_id == Some(1) && v.pass_index == Some(1) && v.row_index.is_some())
    );
    assert!(local.timeline.vertices.iter().any(|v| v.raster_phase
        == Some(lasercraft::raster_scan::RasterScanPhase::GrayRun)
        && !v.travel
        && v.style_token == 0.0));
    assert_eq!(controller.document(), &source);
    for (color, data, code) in [
        (png::ColorType::Rgba, vec![0, 0, 0, 0], "raster_empty"),
        (png::ColorType::Grayscale, vec![255], "raster_empty"),
    ] {
        let mut encoded = Vec::new();
        {
            let mut e = png::Encoder::new(&mut encoded, 1, 1);
            e.set_color(color);
            e.set_depth(png::BitDepth::Eight);
            let mut writer = e.write_header().unwrap();
            writer.write_image_data(&data).unwrap();
        }
        let mut failed = d.clone();
        if let Shape::Bitmap {
            asset, transform, ..
        } = &mut failed.shapes[0]
        {
            *asset = RasterAssetRef::new(raster::decode_png(&encoded).unwrap());
            transform.scale_x = 1.0;
            transform.scale_y = 1.0;
        }
        let before = failed.clone();
        assert_eq!(
            prepare_planar_job(&failed, context(None))
                .unwrap_err()
                .code(),
            code
        );
        assert_eq!(failed, before);
    }
}

#[test]
fn expanded_scan_budget_is_whole_document() {
    let pixels: Vec<u8> = (0..1500 * 1500).map(|i| (i % 2) as u8).collect();
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, 1500, 1500);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
    let asset = RasterAssetRef::new(raster::decode_png(&encoded).unwrap());
    let mut d = Document::default();
    for id in 1..=2 {
        d.shapes.push(Shape::Bitmap {
            id,
            asset: asset.clone(),
            transform: CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                scale_x: 1.0 / 6.0,
                scale_y: 1.0 / 6.0,
                translate_x: 0.0,
                translate_y: 0.0,
            },
            engrave: EngraveSettings::default(),
        });
    }
    let error = prepare_planar_job(&d, context(None)).unwrap_err();
    assert_eq!(error.code(), "raster_resource_limit");
    assert!(error.to_string().contains("#2"));
}

fn scan_lines(job: &lasercraft::job::PreparedPlanarJob) -> Vec<&str> {
    job.gcode
        .lines()
        .filter(|l| l.starts_with("G1X") || l.starts_with("G1Y"))
        .collect()
}

#[test]
fn density_sets_the_line_pitch_and_processed_grid() {
    for density in [20u16, 100] {
        let mut d = document();
        if let Shape::Bitmap { engrave, .. } = &mut d.shapes[0] {
            engrave.density_lines_cm = density;
            engrave.passes = 1;
        }
        let job = prepare_planar_job(&d, context(None)).unwrap();
        let PreparedItem::Raster(item) = &job.processing.items[0] else {
            panic!()
        };
        // 10 × 7.5 mm at one pixel per line pitch.
        let expected = (density as u32, (7.5 * f64::from(density) / 10.0) as u32);
        assert_eq!((item.processed.width, item.processed.height), expected);
        let pitch = 10.0 / f64::from(density);
        assert_eq!(item.scan.pitch_mm(), pitch);
        // Row changes step by exactly one pitch (to the G-code's 3 decimals).
        let ys: Vec<f64> = scan_lines(&job)
            .iter()
            .filter_map(|l| l.strip_prefix("G1Y"))
            .map(|y| y.parse().unwrap())
            .collect();
        assert!(ys.len() > 2);
        for pair in ys.windows(2) {
            let rows = (pair[1] - pair[0]) / pitch;
            assert!(
                (rows - rows.round()).abs() < 0.01 && rows >= 0.99,
                "{pair:?}"
            );
        }
        // Every powered X stays inside the image plus overscan.
        let (x0, x1) = (147.178 - 29.0 - 10.0, 147.178 - 29.0 + 10.0 + 10.0);
        for l in scan_lines(&job) {
            if let Some(x) = l.strip_prefix("G1X") {
                let x: f64 = x.split('S').next().unwrap().parse().unwrap();
                assert!((x0 - 0.01..=x1 + 0.01).contains(&x), "{l}");
            }
        }
    }
    let mut d = document();
    if let Shape::Bitmap { engrave, .. } = &mut d.shapes[0] {
        engrave.density_lines_cm = 301;
    }
    assert_eq!(
        prepare_planar_job(&d, context(None)).unwrap_err().code(),
        "raster_invalid_geometry"
    );
}

#[test]
fn dithered_bitmap_burns_only_full_power_or_nothing() {
    for mode in raster::BitmapMode::ALL {
        let mut d = document();
        if let Shape::Bitmap { engrave, .. } = &mut d.shapes[0] {
            engrave.mode = mode;
            engrave.power_percent = 40.0;
            engrave.passes = 1;
        }
        let job = prepare_planar_job(&d, context(None)).unwrap();
        let powers: std::collections::BTreeSet<u16> = scan_lines(&job)
            .iter()
            .filter_map(|l| l.split_once('S'))
            .map(|(_, s)| s.parse().unwrap())
            .collect();
        if matches!(
            mode,
            raster::BitmapMode::Grayscale | raster::BitmapMode::PassThrough
        ) {
            assert!(powers.len() > 2, "{powers:?}");
        } else {
            assert_eq!(powers, [0, 400].into(), "{mode:?}");
        }
    }
}

/// A picture `width` pixels wide at (40, 50), `pixel_mm` to the pixel.
fn picture(width: usize, gray: &[u8], pixel_mm: f64, engrave: EngraveSettings) -> Document {
    let mut png = Vec::new();
    let height = gray.len() / width;
    let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(gray)
        .unwrap();
    let mut d = Document::default();
    d.shapes.push(Shape::Bitmap {
        id: 1,
        asset: RasterAssetRef::new(raster::decode_png(&png).unwrap()),
        transform: CurveTransform {
            scale_x: pixel_mm,
            scale_y: pixel_mm,
            translate_x: 40.0,
            translate_y: 50.0,
            ..Default::default()
        },
        engrave,
    });
    d
}

/// The burned stretches of the job's G-code, read as the machine does: the
/// scan line's Y, then where the beam goes on and off and its power.
fn burned_runs(d: &Document) -> Vec<(f64, f64, f64, u16)> {
    let context = PlanarJobContext {
        translation: PlanarTranslation::explicit_offline(0.0, 0.0),
        ..context(None)
    };
    gcode_runs(&prepare_planar_job(d, context).unwrap().gcode)
}

pub(crate) fn gcode_runs(gcode: &str) -> Vec<(f64, f64, f64, u16)> {
    let (mut x, mut y, mut power) = (0.0, 0.0, 0);
    let mut runs = Vec::new();
    for line in gcode.lines() {
        if !line.starts_with("G0X") && !line.starts_with("G1") {
            continue;
        }
        let word = |letter: char| -> Option<f64> {
            let rest = &line[line.find(letter)? + 1..];
            let end = rest
                .find(|c: char| c.is_ascii_alphabetic())
                .unwrap_or(rest.len());
            rest[..end].parse().ok()
        };
        if let Some(s) = word('S') {
            power = s as u16;
        }
        let to = word('X').unwrap_or(x);
        y = word('Y').unwrap_or(y);
        if power > 0 && to != x {
            runs.push((y, to.min(x), to.max(x), power));
        }
        x = to;
    }
    runs
}

/// One direction burns the same lines as both, all from left to right, and the
/// preview plays the way back. Both ways stay the
/// default, which an older project does not name.
#[test]
fn one_direction_burns_the_same_picture_over_a_longer_path() {
    use lasercraft::material_context::ScanMode;
    let gray: Vec<u8> = (0..24 * 16).map(|i| (i % 23 * 11) as u8).collect();
    let scanned = |scan_mode| {
        let engrave = EngraveSettings {
            power_percent: 50.0,
            passes: 2,
            scan_mode,
            ..Default::default()
        };
        picture(24, &gray, 0.5, engrave)
    };
    let (both, one) = (scanned(ScanMode::Zigzag), scanned(ScanMode::OneWay));
    let sorted = |d: &Document| {
        let mut runs = burned_runs(d);
        runs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        runs
    };
    assert_eq!(sorted(&both), sorted(&one));
    let played = |d: &Document| {
        let mut controller = lasercraft::controller::Controller::new();
        let bytes = lasercraft::project::encode_project(d).unwrap();
        controller.load_project_bytes(&bytes).unwrap();
        assert_eq!(controller.document(), d, "saved and read the same");
        controller
            .begin_prepared_preview(context(Some(10.0)))
            .unwrap();
        let local = controller.prepared_preview_local().unwrap();
        let back = local
            .timeline
            .vertices
            .iter()
            .any(|v| v.raster_phase == Some(lasercraft::raster_scan::RasterScanPhase::Return));
        (back, local.timeline.total_distance_mm)
    };
    let ((no_return, short), (returns, long)) = (played(&both), played(&one));
    assert!(!no_return && returns);
    // The time is worked out from this path.
    assert!(long > short * 1.5, "{long} mm against {short} mm");

    let saved = |d: &Document| serde_json::to_string(&d.shapes[0]).unwrap();
    assert!(!saved(&both).contains("scan_mode"));
    assert!(saved(&one).contains("scan_mode"));
}

#[test]
fn threshold_emits_exactly_the_pixels_darker_than_its_level() {
    let gray = [0, 90, 200, 255, 90, 0, 255, 127, 128, 255, 255, 255];
    let engrave = EngraveSettings {
        power_percent: 40.0,
        density_lines_cm: 10,
        mode: raster::BitmapMode::Threshold,
        ..Default::default()
    };
    // 1 mm pixels at 10 lines per cm, scanned there and back. Level 128 is
    // darker than 128 itself and the blank third row is skipped.
    assert_eq!(
        burned_runs(&picture(4, &gray, 1.0, engrave)),
        [
            (50.0, 40.0, 42.0, 400),
            (51.0, 43.0, 44.0, 400),
            (51.0, 40.0, 42.0, 400),
        ]
    );
    let lower = EngraveSettings {
        threshold: 90.0,
        ..engrave
    };
    assert_eq!(
        burned_runs(&picture(4, &gray, 1.0, lower)),
        [(50.0, 40.0, 41.0, 400), (51.0, 41.0, 42.0, 400)]
    );
}

#[test]
fn halftone_emits_dots_at_the_chosen_spacing() {
    let engrave = EngraveSettings {
        power_percent: 25.0,
        density_lines_cm: 100,
        mode: raster::BitmapMode::Halftone,
        halftone: raster::Halftone {
            spacing_mm: 2.0,
            angle_degrees: 0.0,
        },
        ..Default::default()
    };
    // 80 % white over 10 × 10 mm: dots of 0.2 of a 2 × 2 mm cell, so with a
    // radius of 0.505 mm, centred every 2 mm from the corner.
    let runs = burned_runs(&picture(10, &[204; 100], 1.0, engrave));
    assert!(runs.iter().all(|run| run.3 == 250));
    let row = |y: f64| -> Vec<(f64, f64)> {
        let mut found: Vec<_> = runs
            .iter()
            .filter(|run| (run.0 - y).abs() < 1e-6)
            .map(|run| (run.1, run.2))
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found
    };
    assert_eq!(
        row(52.0),
        [
            (40.0, 40.5),
            (41.5, 42.5),
            (43.5, 44.5),
            (45.5, 46.5),
            (47.5, 48.5),
            (49.5, 50.0)
        ]
    );
    assert!(row(51.0).is_empty(), "between two rows of dots");
}

#[test]
fn pass_through_emits_one_line_per_pixel_row_at_the_pixel_tones() {
    // 0.3 mm pixels match no density: nothing is resampled, and neither the
    // density nor the adjustments count.
    let gray = [0, 0, 255, 51, 255, 102, 102, 0];
    let engrave = EngraveSettings {
        power_percent: 50.0,
        density_lines_cm: 200,
        mode: raster::BitmapMode::PassThrough,
        adjust: raster::ImageAdjustments {
            invert: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let d = picture(4, &gray, 0.3, engrave);
    assert_eq!(
        burned_runs(&d),
        [
            (50.0, 40.0, 40.6, 500),
            (50.0, 40.9, 41.2, 400),
            (50.3, 40.9, 41.2, 500),
            (50.3, 40.3, 40.9, 300),
        ]
    );
    let mut turned = d;
    if let Shape::Bitmap { transform, .. } = &mut turned.shapes[0] {
        transform.skew_x = 0.1;
        transform.skew_y = -0.1;
    }
    let error = prepare_planar_job(&turned, context(None)).unwrap_err();
    assert_eq!(error.code(), "raster_pass_through");
    assert!(error.to_string().contains("upright"), "{error}");
}

/// The canvas draws `preprocess_affine`; the G-code must burn the same
/// pixels, each with its power, in every mode.
#[test]
fn every_mode_burns_the_pixels_the_canvas_shows() {
    let gray: Vec<u8> = (0..24 * 16).map(|i| (i % 24 * 11) as u8).collect();
    for mode in raster::BitmapMode::ALL {
        let engrave = EngraveSettings {
            power_percent: 100.0,
            density_lines_cm: 40,
            mode,
            ..Default::default()
        };
        let d = picture(24, &gray, 0.5, engrave);
        let Shape::Bitmap {
            asset, transform, ..
        } = &d.shapes[0]
        else {
            unreachable!()
        };
        let shown =
            lasercraft::raster_preprocess::preprocess_affine(asset, *transform, engrave).unwrap();
        let (width, height) = shown.dimensions();
        let pixel_mm = 12.0 / f64::from(width);
        let mut burned = vec![0u16; (width * height) as usize];
        for (y, from, to, power) in burned_runs(&d) {
            let row = ((y - 50.0) / pixel_mm).round() as usize;
            let column = |x: f64| ((x - 40.0) / pixel_mm).round() as usize;
            burned[row * width as usize..][column(from)..column(to)].fill(power);
        }
        let expected: Vec<u16> = (shown.pixels().iter())
            .map(|&v| {
                if v >= 253 {
                    0
                } else {
                    (f64::from(255 - v) * 1000.0 / 255.0) as u16
                }
            })
            .collect();
        assert_eq!(burned, expected, "{mode:?}");
    }
}
