//! Pure processed-gray scan policy; no bitmap preprocessing or device operations.
use crate::model::Point;
use crate::score::{PlanarTranslation, TranslationProvenance, plain_decimal, quantize};
use std::fmt::{self, Write};

use lasercraft_model::raster::RUN_UP_MM as OVER;
/// Scan moves one job may hold: a 2048 × 2048 noisy photo at one record per
/// pixel, which is about what the job's G-code budget can carry.
pub(crate) const MAX_RECORDS: usize = MAX_BYTES / 64;
const MAX_BYTES: usize = crate::job::MAX_PLANAR_JOB_BYTES;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RasterScanParameters {
    pub origin_mm: Point,
    pub translation: PlanarTranslation,
    /// The width of a processed pixel along the scan line.
    pub column_mm: f64,
    /// From one scan line to the next: one row of processed pixels.
    pub pitch_mm: f64,
    pub maximum_power_s: f64,
    pub feed_mm_min: f64,
    pub passes: u8,
    /// Every line from left to right, going back over the picture laser-off.
    pub one_way: bool,
    /// Turns the lines counter-clockwise. `origin_mm` is then in their frame
    /// ([`lasercraft_model::raster_preprocess::on_bed`]).
    pub angle_degrees: f64,
}
impl RasterScanParameters {
    /// Where a point of the scan is on the bed. A line runs along the top of
    /// its row of pixels; turned, it keeps that same shift on the bed, so the
    /// passes of a picture fall on each other.
    pub(crate) fn on_bed(&self, p: Point) -> Point {
        if self.angle_degrees == 0.0 {
            return p;
        }
        let half = self.pitch_mm / 2.0;
        let line = Point {
            x: p.x,
            y: p.y + half,
        };
        let turned = lasercraft_model::raster_preprocess::on_bed(line, self.angle_degrees);
        Point {
            x: turned.x,
            y: turned.y - half,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RasterMoveKind {
    Rapid,
    Linear,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RasterAxes {
    X,
    Y,
    XY,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RasterScanPhase {
    Approach,
    Entry,
    GrayRun,
    Departure,
    RowChange,
    Reposition,
    /// One way: back to the start of the next line, laser-off.
    Return,
}
#[derive(Clone, Debug, PartialEq)]
pub enum RasterScanRecord {
    Initialize {
        feed_mm_min: f64,
        power_s: u16,
    },
    Move {
        kind: RasterMoveKind,
        destination_mm: Point,
        axes: RasterAxes,
        power_s: Option<u16>,
        row_index: u32,
        phase: RasterScanPhase,
    },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RasterScanPolicy {
    GrayscaleZMode,
}
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum RasterScanError {
    #[error("Invalid grayscale dimensions")]
    InvalidDimensions,
    #[error("Invalid scan settings")]
    InvalidSettings,
    #[error("Invalid planar translation")]
    InvalidTranslation,
    #[error("Scan coordinate arithmetic collapsed")]
    Arithmetic,
    #[error("Scan resource limit exceeded")]
    ResourceLimit,
    #[error("Grayscale raster is empty")]
    EmptyRaster,
}
#[derive(Clone, Debug, PartialEq)]
pub struct RasterScanPlan {
    parameters: RasterScanParameters,
    dimensions: (u32, u32),
    records: Vec<RasterScanRecord>,
    active_rows: u32,
    bytes: usize,
}
impl RasterScanPlan {
    pub fn parameters(&self) -> RasterScanParameters {
        self.parameters
    }
    pub fn dimensions(&self) -> (u32, u32) {
        self.dimensions
    }
    pub fn records(&self) -> &[RasterScanRecord] {
        &self.records
    }
    pub fn policy(&self) -> RasterScanPolicy {
        RasterScanPolicy::GrayscaleZMode
    }
    pub fn pitch_mm(&self) -> f64 {
        self.parameters.pitch_mm
    }
    pub fn overscan_mm(&self) -> f64 {
        OVER
    }
    pub fn active_row_count(&self) -> u32 {
        self.active_rows
    }
    pub fn expanded_record_count(&self) -> usize {
        self.records.len() * usize::from(self.parameters.passes)
    }
}
fn q(value: f64) -> Result<f64, RasterScanError> {
    if !value.is_finite() {
        return Err(RasterScanError::Arithmetic);
    }
    quantize(value).map_err(|_| RasterScanError::Arithmetic)
}
fn gray(value: u8) -> u8 {
    if value >= 253 { 255 } else { value }
}
fn scan(
    pixels: &[u8],
    width: usize,
    base: Point,
    p: RasterScanParameters,
    mut keep: impl FnMut(RasterScanRecord) -> Result<(), RasterScanError>,
) -> Result<u32, RasterScanError> {
    let turned = p.angle_degrees != 0.0;
    let mut emit = |mut record| {
        if let RasterScanRecord::Move {
            destination_mm: at,
            axes,
            ..
        } = &mut record
        {
            if turned {
                *at = p.on_bed(*at);
                at.x -= p.translation.x_offset_mm;
                at.y -= p.translation.y_offset_mm;
                *axes = RasterAxes::XY;
            }
            *at = Point {
                x: q(at.x)?,
                y: q(at.y)?,
            };
        }
        keep(record)
    };
    emit(RasterScanRecord::Initialize {
        feed_mm_min: p.feed_mm_min,
        power_s: 0,
    })?;
    let mut active = 0u32;
    let mut old_x = 0.0;
    let mut old_y = 0.0;
    let mut modal = 0;
    for (row_index, row) in pixels.chunks_exact(width).enumerate() {
        let Some(lo) = row.iter().position(|&v| gray(v) != 255) else {
            continue;
        };
        let hi = row.iter().rposition(|&v| gray(v) != 255).unwrap();
        let forward = p.one_way || active.is_multiple_of(2);
        let y = base.y + row_index as f64 * p.pitch_mm;
        let start = base.x + if forward { lo } else { hi + 1 } as f64 * p.column_mm;
        let approach = start + if forward { -OVER } else { OVER };
        if p.one_way && active > 0 {
            emit(RasterScanRecord::Move {
                kind: RasterMoveKind::Linear,
                destination_mm: Point {
                    x: approach,
                    y: old_y,
                },
                axes: RasterAxes::X,
                power_s: None,
                row_index: row_index as u32,
                phase: RasterScanPhase::Return,
            })?;
            old_x = approach;
        }
        old_y = y;
        let mut push = |x: f64, axes, phase, power_s, kind| {
            emit(RasterScanRecord::Move {
                kind,
                destination_mm: Point { x, y },
                axes,
                power_s,
                row_index: row_index as u32,
                phase,
            })
        };
        if active == 0 {
            push(
                approach,
                RasterAxes::XY,
                RasterScanPhase::Approach,
                None,
                RasterMoveKind::Rapid,
            )?;
        } else {
            push(
                old_x,
                RasterAxes::Y,
                RasterScanPhase::RowChange,
                None,
                RasterMoveKind::Linear,
            )?;
            if old_x != approach {
                push(
                    approach,
                    RasterAxes::X,
                    RasterScanPhase::Reposition,
                    None,
                    RasterMoveKind::Linear,
                )?;
            }
        }
        push(
            start,
            RasterAxes::X,
            RasterScanPhase::Entry,
            None,
            RasterMoveKind::Linear,
        )?;
        let mut i = if forward { lo } else { hi };
        loop {
            let value = gray(row[i]);
            let boundary;
            if forward {
                let mut j = i + 1;
                while j <= hi && gray(row[j]) == value {
                    j += 1;
                }
                boundary = j;
                i = j;
            } else {
                let mut j = i;
                while j > lo && gray(row[j - 1]) == value {
                    j -= 1;
                }
                boundary = j;
                i = j;
            }
            let power = ((255 - value) as f64 * p.maximum_power_s / 255.0).floor() as u16;
            push(
                base.x + boundary as f64 * p.column_mm,
                RasterAxes::X,
                RasterScanPhase::GrayRun,
                (power != modal).then_some(power),
                RasterMoveKind::Linear,
            )?;
            modal = power;
            if forward {
                if i > hi {
                    break;
                }
            } else {
                if i == lo {
                    break;
                }
                i -= 1;
            }
        }
        old_x = base.x
            + if forward { hi + 1 } else { lo } as f64 * p.column_mm
            + if forward { OVER } else { -OVER };
        push(
            old_x,
            RasterAxes::X,
            RasterScanPhase::Departure,
            (modal != 0).then_some(0),
            RasterMoveKind::Linear,
        )?;
        modal = 0;
        active += 1;
    }
    Ok(active)
}
fn serialize(records: &[RasterScanRecord], out: &mut impl Write) -> fmt::Result {
    for record in records {
        match record {
            RasterScanRecord::Initialize {
                feed_mm_min,
                power_s,
            } => writeln!(out, "G1F{}S{}", plain_decimal(*feed_mm_min), power_s)?,
            RasterScanRecord::Move {
                kind,
                destination_mm,
                axes,
                power_s,
                ..
            } => {
                write!(
                    out,
                    "G{}",
                    if *kind == RasterMoveKind::Rapid { 0 } else { 1 }
                )?;
                if matches!(axes, RasterAxes::X | RasterAxes::XY) {
                    write!(out, "X{:.3}", destination_mm.x)?;
                }
                if matches!(axes, RasterAxes::Y | RasterAxes::XY) {
                    write!(out, "Y{:.3}", destination_mm.y)?;
                }
                if let Some(power) = power_s {
                    write!(out, "S{power}")?;
                }
                out.write_char('\n')?;
            }
        }
    }
    Ok(())
}
struct Counter(usize);
impl Write for Counter {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        self.0 = self
            .0
            .checked_add(value.len())
            .filter(|&n| n <= MAX_BYTES)
            .ok_or(fmt::Error)?;
        Ok(())
    }
}
pub fn compile_grayscale_scan(
    pixels: &[u8],
    width: u32,
    height: u32,
    p: RasterScanParameters,
) -> Result<RasterScanPlan, RasterScanError> {
    let len = width
        .checked_mul(height)
        .filter(|&n| u64::from(n) <= lasercraft_model::raster::MAX_SCAN_PIXELS)
        .ok_or(RasterScanError::InvalidDimensions)?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 || pixels.len() != len as usize {
        return Err(RasterScanError::InvalidDimensions);
    }
    if !p.maximum_power_s.is_finite()
        || !(0.0..=1000.0).contains(&p.maximum_power_s)
        || !p.feed_mm_min.is_finite()
        || p.feed_mm_min <= 0.0
        || !(1..=10).contains(&p.passes)
        || !p.angle_degrees.is_finite()
        || [p.column_mm, p.pitch_mm]
            .iter()
            .any(|pitch| !(10.0 / 300.0..=10.0).contains(pitch))
    {
        return Err(RasterScanError::InvalidSettings);
    }
    let t = p.translation;
    if !t.x_offset_mm.is_finite()
        || !t.y_offset_mm.is_finite()
        || (t.provenance == TranslationProvenance::DocumentCoordinates
            && (t.x_offset_mm != 0.0 || t.y_offset_mm != 0.0))
    {
        return Err(RasterScanError::InvalidTranslation);
    }
    let mut base = p.origin_mm;
    // Turned lines are moved once they are on the bed.
    if p.angle_degrees == 0.0 {
        base.x -= t.x_offset_mm;
        base.y -= t.y_offset_mm;
    }
    for (origin, size, pitch) in [(base.x, width, p.column_mm), (base.y, height, p.pitch_mm)] {
        let mut prior = q(origin)?;
        for index in 1..=size {
            let next = q(origin + f64::from(index) * pitch)?;
            if next <= prior {
                return Err(RasterScanError::Arithmetic);
            }
            prior = next;
        }
        let low = origin - OVER;
        let high = origin + f64::from(size) * pitch + OVER;
        if q(low)? >= q(origin)? || q(high)? <= prior {
            return Err(RasterScanError::Arithmetic);
        }
    }
    let mut count = 0usize;
    let active = scan(pixels, width as usize, base, p, |_| {
        count = count
            .checked_add(1)
            .filter(|&n| n <= MAX_RECORDS / usize::from(p.passes))
            .ok_or(RasterScanError::ResourceLimit)?;
        Ok(())
    })?;
    if active == 0 {
        return Err(RasterScanError::EmptyRaster);
    }
    let mut records = Vec::with_capacity(count);
    scan(pixels, width as usize, base, p, |record| {
        records.push(record);
        Ok(())
    })?;
    let mut counter = Counter(0);
    serialize(&records, &mut counter).map_err(|_| RasterScanError::ResourceLimit)?;
    if counter
        .0
        .checked_mul(usize::from(p.passes))
        .is_none_or(|n| n > MAX_BYTES)
    {
        return Err(RasterScanError::ResourceLimit);
    }
    Ok(RasterScanPlan {
        parameters: p,
        dimensions: (width, height),
        records,
        active_rows: active,
        bytes: counter.0,
    })
}
pub fn format_scan_pass(plan: &RasterScanPlan) -> Result<String, RasterScanError> {
    let mut out = String::with_capacity(plan.bytes);
    serialize(&plan.records, &mut out).map_err(|_| RasterScanError::ResourceLimit)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_serialization_counts_exact_bytes_and_rejects_overflow() {
        let p = RasterScanParameters {
            origin_mm: Point { x: 0.0, y: 0.0 },
            translation: PlanarTranslation::document_coordinates(),
            column_mm: 10.0 / 60.0,
            pitch_mm: 10.0 / 60.0,
            maximum_power_s: 37.0,
            feed_mm_min: 4800.0,
            passes: 2,
            one_way: false,
            angle_degrees: 0.0,
        };
        let plan = compile_grayscale_scan(&[6, 13], 2, 1, p).unwrap();
        assert_eq!(format_scan_pass(&plan).unwrap().len(), plan.bytes);
        let mut counter = Counter(MAX_BYTES - 1);
        assert!(counter.write_str("ab").is_err());
        let mut counter = Counter(usize::MAX);
        assert!(counter.write_str("a").is_err());
    }
    /// One way: every line starts on the left with its run-up, the laser never
    /// burns on the way back, and the burnt lines are those of both ways.
    #[test]
    fn one_way_burns_every_line_from_left_to_right() {
        let p = RasterScanParameters {
            origin_mm: Point { x: 50.0, y: 50.0 },
            translation: PlanarTranslation::document_coordinates(),
            column_mm: 1.0,
            pitch_mm: 1.0,
            maximum_power_s: 100.0,
            feed_mm_min: 4800.0,
            passes: 1,
            one_way: true,
            angle_degrees: 0.0,
        };
        // A blank line, and lines that start and end in different places.
        let white = 255;
        let pixels = [
            [0, 0, 9, white],
            [white; 4],
            [white, 0, white, 0],
            [0, 0, 0, 0],
        ]
        .concat();
        let run = |one_way| {
            let plan = compile_grayscale_scan(&pixels, 4, 4, RasterScanParameters { one_way, ..p })
                .unwrap();
            let (mut at, mut power) = (Point { x: 0.0, y: 0.0 }, 0);
            let mut burnt = Vec::new();
            for record in plan.records() {
                let RasterScanRecord::Move {
                    destination_mm: to,
                    power_s,
                    phase,
                    ..
                } = record
                else {
                    continue;
                };
                power = power_s.unwrap_or(power);
                if *phase == RasterScanPhase::GrayRun {
                    assert_eq!(at.y, to.y);
                    assert!(!one_way || to.x > at.x, "left to right");
                    burnt.push((to.y, at.x.min(to.x), at.x.max(to.x), power));
                } else {
                    assert_eq!(power, 0, "{phase:?}");
                }
                if *phase == RasterScanPhase::Entry {
                    assert_eq!((to.x - at.x).abs(), OVER, "the run-up");
                }
                if *phase == RasterScanPhase::Return {
                    assert!(one_way && at.y == to.y && to.x < at.x);
                }
                at = *to;
            }
            burnt.sort_by(|a, b| a.partial_cmp(b).unwrap());
            (burnt, format_scan_pass(&plan).unwrap())
        };
        let ((both, _), (one, text)) = (run(false), run(true));
        assert_eq!(one, both);
        assert_eq!(
            text.lines().last().unwrap(),
            "G1X64.000S0",
            "no last return"
        );
    }
    #[test]
    fn inverted_black_image_turned_30_degrees_burns_nothing() {
        let mut png_bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut png_bytes, 20, 20);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[0, 0, 0, 255].repeat(400))
            .unwrap();
        let asset =
            crate::raster::RasterAssetRef::new(crate::raster::decode_png(&png_bytes).unwrap());
        let (sin, cos) = 30f64.to_radians().sin_cos();
        let transform = crate::curves::CurveTransform {
            scale_x: cos / 2.0,
            skew_y: sin / 2.0,
            skew_x: -sin / 2.0,
            scale_y: cos / 2.0,
            translate_x: 10.0,
            translate_y: 0.0,
        };
        use crate::raster::BitmapMode;
        // Pass-through neither inverts nor takes a turned picture.
        for mode in BitmapMode::ALL
            .into_iter()
            .filter(|m| *m != BitmapMode::PassThrough)
        {
            let engrave = crate::raster::EngraveSettings {
                power_percent: 50.0,
                density_lines_cm: 20,
                mode,
                adjust: crate::raster::ImageAdjustments {
                    invert: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            let processed =
                crate::raster_preprocess::preprocess_affine(&asset, transform, engrave).unwrap();
            let (w, h) = processed.dimensions();
            // Nothing burns, not even the padding corners: the scan is empty.
            let scan = compile_grayscale_scan(
                processed.pixels(),
                w,
                h,
                RasterScanParameters {
                    origin_mm: Point { x: 0.0, y: 0.0 },
                    translation: PlanarTranslation::document_coordinates(),
                    column_mm: engrave.pitch_mm(),
                    pitch_mm: engrave.pitch_mm(),
                    maximum_power_s: engrave.power_percent * 10.0,
                    feed_mm_min: engrave.speed_mm_s * 60.0,
                    passes: 1,
                    one_way: false,
                    angle_degrees: 0.0,
                },
            )
            .unwrap_err();
            assert_eq!(scan, RasterScanError::EmptyRaster, "{mode:?}");
        }
    }
}
