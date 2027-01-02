//! Bounded bitmap processing: luminance, resize to the line pitch, image
//! adjustments and the bitmap mode. Pass-through skips all of that.
//! Pure functions over grayscale buffers; source assets stay immutable.
use crate::raster::{
    BitmapMode, EngraveSettings, ImageAdjustments, ImageEffect, RasterAsset, sha256,
};
use std::fmt;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RasterPreprocessPolicy {
    Grayscale11BitDrop4VerticalFraction,
    AffineNearestLinePitch,
    PassThrough,
    TurnedLines,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RasterPreprocessError {
    #[error("Invalid grayscale target dimensions")]
    InvalidDimensions,
    #[error("Grayscale resize arithmetic failed")]
    Arithmetic,
    #[error("Grayscale preprocessing resource limit exceeded")]
    ResourceLimit,
    #[error(
        "Pass-through needs an upright picture: turn it to a multiple of 90° or choose another bitmap mode"
    )]
    PassThroughTurned,
    #[error(
        "Pass-through needs 1 to 300 pixels per cm at this size: resize the picture or choose another bitmap mode"
    )]
    PassThroughPitch,
}
pub struct ProcessedGrayscale {
    policy: RasterPreprocessPolicy,
    dimensions: (u32, u32),
    pixels: Vec<u8>,
    source_asset_sha256: String,
    source_rgba_sha256: String,
    pixel_sha256: String,
}
impl fmt::Debug for ProcessedGrayscale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessedGrayscale")
            .field("dimensions", &self.dimensions)
            .field("pixel_sha256", &self.pixel_sha256)
            .field("source_asset_sha256", &self.source_asset_sha256)
            .finish()
    }
}
impl ProcessedGrayscale {
    pub fn dimensions(&self) -> (u32, u32) {
        self.dimensions
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    pub fn source_asset_sha256(&self) -> &str {
        &self.source_asset_sha256
    }
    pub fn source_rgba_sha256(&self) -> &str {
        &self.source_rgba_sha256
    }
    pub fn pixel_sha256(&self) -> &str {
        &self.pixel_sha256
    }
    pub fn policy(&self) -> RasterPreprocessPolicy {
        self.policy
    }
}
fn dimensions(w: u32, h: u32) -> Result<usize, RasterPreprocessError> {
    if w == 0 || h == 0 {
        return Err(RasterPreprocessError::InvalidDimensions);
    }
    if w > 16384 || h > 16384 {
        return Err(RasterPreprocessError::ResourceLimit);
    }
    w.checked_mul(h)
        .filter(|&n| n as usize <= crate::raster::MAX_PIXELS)
        .map(|n| n as usize)
        .ok_or(RasterPreprocessError::ResourceLimit)
}
/// One processed pixel per scan line pitch in both directions.
pub fn target_dimensions(
    width_mm: f64,
    height_mm: f64,
    density_lines_cm: u16,
) -> Result<(u32, u32), RasterPreprocessError> {
    let axis = |mm: f64| -> Result<u32, RasterPreprocessError> {
        if !mm.is_finite() || mm <= 0.0 || density_lines_cm == 0 {
            return Err(RasterPreprocessError::InvalidDimensions);
        }
        let value = (mm * f64::from(density_lines_cm)) / 10.0;
        if !value.is_finite() {
            return Err(RasterPreprocessError::Arithmetic);
        }
        let floor = value.floor();
        let result = (floor + if value - floor > 0.1 { 1.0 } else { 0.0 }).max(1.0);
        if result > 16384.0 {
            return Err(RasterPreprocessError::ResourceLimit);
        }
        Ok(result as u32)
    };
    let (w, h) = (axis(width_mm)?, axis(height_mm)?);
    dimensions(w, h)?;
    Ok((w, h))
}
struct Axis {
    a: usize,
    b: usize,
    coefficient: u64,
}
fn axis_table(
    source: u32,
    target: u32,
    horizontal: bool,
) -> Result<Vec<Axis>, RasterPreprocessError> {
    (0..target)
        .map(|i| {
            let mut c = (f64::from(i) + 0.5) * f64::from(source) / f64::from(target) - 0.5;
            if horizontal {
                c = c.clamp(0.0, f64::from(source - 1));
            }
            let floor = c.floor();
            let coefficient = ((c - floor) * 2048.0).round_ties_even();
            if !coefficient.is_finite() || !(0.0..=2048.0).contains(&coefficient) {
                return Err(RasterPreprocessError::Arithmetic);
            }
            let index = |v: f64| v.clamp(0.0, f64::from(source - 1)) as usize;
            Ok(Axis {
                a: index(floor),
                b: index(floor + 1.0),
                coefficient: coefficient as u64,
            })
        })
        .collect()
}
/// The Studio bilinear resampler over one 8-bit channel of `source_width`.
fn resample(
    channel: &[u8],
    source_width: u32,
    target_width: u32,
    target_height: u32,
) -> Result<Vec<u8>, RasterPreprocessError> {
    let source_height = (channel.len() / source_width as usize) as u32;
    let xs = axis_table(source_width, target_width, true)?;
    let ys = axis_table(source_height, target_height, false)?;
    let mut pixels = Vec::with_capacity(dimensions(target_width, target_height)?);
    for y in &ys {
        for x in &xs {
            let sample =
                |row: usize, col: usize| u64::from(channel[row * source_width as usize + col]);
            let h0 = sample(y.a, x.a) * (2048 - x.coefficient) + sample(y.a, x.b) * x.coefficient;
            let h1 = sample(y.b, x.a) * (2048 - x.coefficient) + sample(y.b, x.b) * x.coefficient;
            let t0 = ((h0 >> 4) * (2048 - y.coefficient)) >> 16;
            let t1 = ((h1 >> 4) * y.coefficient) >> 16;
            let value = (t0 + t1 + 2) >> 2;
            if value > 255 {
                return Err(RasterPreprocessError::Arithmetic);
            }
            pixels.push(value as u8);
        }
    }
    Ok(pixels)
}
pub fn preprocess_grayscale(
    asset: &RasterAsset,
    target_width: u32,
    target_height: u32,
) -> Result<ProcessedGrayscale, RasterPreprocessError> {
    dimensions(target_width, target_height)?;
    let info = asset.info();
    let (w, h) = (info.pixel_width, info.pixel_height);
    let source_len = dimensions(w, h)?
        .checked_mul(4)
        .ok_or(RasterPreprocessError::Arithmetic)?;
    if asset.rgba_bytes().len() != source_len {
        return Err(RasterPreprocessError::Arithmetic);
    }
    let pixels = resample(
        &luminance(asset.rgba_bytes()),
        w,
        target_width,
        target_height,
    )?;
    let pixel_sha256 = sha256(&pixels);
    Ok(ProcessedGrayscale {
        policy: RasterPreprocessPolicy::Grayscale11BitDrop4VerticalFraction,
        dimensions: (target_width, target_height),
        pixels,
        source_asset_sha256: info.sha256.clone(),
        source_rgba_sha256: info.rgba_sha256.clone(),
        pixel_sha256,
    })
}

/// Resample to the line pitch of `settings`, then adjust and apply its mode.
/// Axis-aligned artwork, flipped or not, uses the byte-exact Studio resampler
/// (a flip mirrors the resampled image); other affine artwork uses inverse
/// nearest mapping on the same scan grid (modelled).
/// Adjustments act only on the image's own pixels: transparent pixels and the
/// padding around rotated or sheared artwork stay white (never burned), even
/// with invert or negative brightness.
/// The rows are horizontal: [`preprocess_lines`] has those of a turned scan.
pub fn preprocess_affine(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    settings: EngraveSettings,
) -> Result<ProcessedGrayscale, RasterPreprocessError> {
    if settings.mode == BitmapMode::PassThrough {
        return pass_through(asset, transform);
    }
    let (mut processed, coverage) = tones(asset, transform, settings)?;
    let width = processed.dimensions.0 as usize;
    let upright = kurbo::Affine::IDENTITY;
    dither(&mut processed.pixels, width, &settings, &coverage, upright);
    processed.pixel_sha256 = sha256(&processed.pixels);
    Ok(processed)
}

/// From a frame whose rows are scan lines turned counter-clockwise by
/// `degrees`, as the scan angle of a filled shape, to the bed.
pub fn bed_from_lines(degrees: f64) -> kurbo::Affine {
    kurbo::Affine::rotate(-degrees.to_radians())
}

/// Where a point of that frame is on the bed.
pub fn on_bed(p: crate::model::Point, degrees: f64) -> crate::model::Point {
    let p = bed_from_lines(degrees) * kurbo::Point::new(p.x, p.y);
    crate::model::Point { x: p.x, y: p.y }
}

/// The picture with one row per scan line, and the corner of that grid in the
/// frame of the lines ([`bed_from_lines`]), in mm. The picture is resampled and
/// adjusted upright, so its tones and effects don't change with the angle; then
/// its rows are turned, and the bitmap mode follows the lines.
pub fn preprocess_lines(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    settings: EngraveSettings,
    degrees: f64,
) -> Result<(ProcessedGrayscale, crate::model::Point), RasterPreprocessError> {
    if degrees == 0.0 || settings.mode == BitmapMode::PassThrough {
        let (x, y, ..) = asset
            .bounds(transform)
            .map_err(|_| RasterPreprocessError::InvalidDimensions)?;
        let processed = preprocess_affine(asset, transform, settings)?;
        return Ok((processed, crate::model::Point { x, y }));
    }
    turned_lines(
        asset,
        transform,
        settings,
        degrees,
        &tones(asset, transform, settings)?,
    )
}

/// [`preprocess_lines`] from the [`tones`] of the picture.
fn turned_lines(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    settings: EngraveSettings,
    degrees: f64,
    (upright, covered): &(ProcessedGrayscale, Vec<u8>),
) -> Result<(ProcessedGrayscale, crate::model::Point), RasterPreprocessError> {
    let (x, y, w, h) = asset
        .bounds(transform)
        .map_err(|_| RasterPreprocessError::InvalidDimensions)?;
    let pitch = settings.pitch_mm();
    let to_bed = bed_from_lines(degrees);
    let corners: Vec<_> = (asset.corners(transform))
        .map_err(|_| RasterPreprocessError::InvalidDimensions)?
        .into_iter()
        .map(|p| to_bed.inverse() * kurbo::Point::new(p.x, p.y))
        .collect();
    let area = kurbo::Rect::from_points(corners[0], corners[0]);
    let area = corners.iter().fold(area, |area, &p| area.union_pt(p));
    let (width, height) =
        target_dimensions(area.width(), area.height(), settings.density_lines_cm)?;
    let count = dimensions(width, height)?;
    // From a pixel of the turned grid to one of the upright grid.
    let (columns, rows) = upright.dimensions;
    let per_mm = kurbo::Affine::scale_non_uniform(f64::from(columns) / w, f64::from(rows) / h);
    let to_upright = per_mm
        * kurbo::Affine::translate((-x, -y))
        * to_bed
        * kurbo::Affine::translate((area.x0, area.y0))
        * kurbo::Affine::scale(pitch);
    let mut pixels = vec![255; count];
    let mut coverage = vec![0; count];
    for (i, (value, cover)) in pixels.iter_mut().zip(&mut coverage).enumerate() {
        let (column, row) = (i as u32 % width, i as u32 / width);
        let at = to_upright * kurbo::Point::new(f64::from(column) + 0.5, f64::from(row) + 0.5);
        if at.x < 0.0 || at.y < 0.0 || at.x >= f64::from(columns) || at.y >= f64::from(rows) {
            continue;
        }
        *value = between(&upright.pixels, upright.dimensions, at);
        *cover = between(covered, upright.dimensions, at);
    }
    dither(
        &mut pixels,
        width as usize,
        &settings,
        &coverage,
        to_upright,
    );
    let processed = ProcessedGrayscale {
        policy: RasterPreprocessPolicy::TurnedLines,
        dimensions: (width, height),
        pixel_sha256: sha256(&pixels),
        pixels,
        source_asset_sha256: upright.source_asset_sha256.clone(),
        source_rgba_sha256: upright.source_rgba_sha256.clone(),
    };
    let corner = crate::model::Point {
        x: area.x0,
        y: area.y0,
    };
    Ok((processed, corner))
}

/// Most pixels worked out to show the passes of a picture together. Above
/// that they are shown with fewer lines, so that the design stays quick to
/// edit.
const MAX_SHOWN_PIXELS: f64 = 6_000_000.0;
/// Passes worked out at the same time, which also bounds their memory.
const SHOWN_THREADS: usize = 4;

/// What all the passes burn together, upright: each pixel has the darkest of
/// the turned ones under its centre, pass by pass.
pub fn preprocess_shown(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    mut settings: EngraveSettings,
) -> Result<ProcessedGrayscale, RasterPreprocessError> {
    let mut angles: Vec<f64> = Vec::new();
    for pass in 0..settings.passes {
        let degrees = settings.line_angle(pass);
        // Turned tones stay the same: only dots fall elsewhere.
        if angles.is_empty()
            || (settings.mode != BitmapMode::Grayscale && !angles.contains(&degrees))
        {
            angles.push(degrees);
        }
    }
    if angles == [0.0] {
        return preprocess_affine(asset, transform, settings);
    }
    let (x, y, w, h) = asset
        .bounds(transform)
        .map_err(|_| RasterPreprocessError::InvalidDimensions)?;
    let (width, height) = target_dimensions(w, h, settings.density_lines_cm)?;
    let all = f64::from(width) * f64::from(height) * angles.len() as f64;
    if angles.len() > 1 && all > MAX_SHOWN_PIXELS {
        let fewer = f64::from(settings.density_lines_cm) * (MAX_SHOWN_PIXELS / all).sqrt();
        settings.density_lines_cm = (fewer as u16).max(crate::raster::MIN_DENSITY_LINES_CM);
    }
    let (width, height) = target_dimensions(w, h, settings.density_lines_cm)?;
    let from_shown = kurbo::Affine::translate((x, y))
        * kurbo::Affine::scale_non_uniform(w / f64::from(width), h / f64::from(height));
    let tones = tones(asset, transform, settings)?;
    let count = dimensions(width, height)?;
    // The darkest of some of the passes.
    let darkest = |angles: &[f64]| -> Result<Vec<u8>, RasterPreprocessError> {
        let mut pixels = vec![255_u8; count];
        for &degrees in angles {
            let (turned, corner) = turned_lines(asset, transform, settings, degrees, &tones)?;
            let to_turned = kurbo::Affine::scale(1.0 / settings.pitch_mm())
                * kurbo::Affine::translate((-corner.x, -corner.y))
                * bed_from_lines(degrees).inverse()
                * from_shown;
            let (columns, rows) = turned.dimensions;
            let (right, bottom) = (f64::from(columns), f64::from(rows));
            for (i, shown) in pixels.iter_mut().enumerate() {
                let (column, row) = (i as u32 % width, i as u32 / width);
                let at =
                    to_turned * kurbo::Point::new(f64::from(column) + 0.5, f64::from(row) + 0.5);
                if at.x >= 0.0 && at.y >= 0.0 && at.x < right && at.y < bottom {
                    let burned = turned.pixels[at.y as usize * columns as usize + at.x as usize];
                    *shown = burned.min(*shown);
                }
            }
        }
        Ok(pixels)
    };
    let side_by_side = angles.len().div_ceil(SHOWN_THREADS);
    let mut groups = angles.chunks(side_by_side);
    let first = groups.next().unwrap_or_default();
    let pixels = std::thread::scope(|scope| {
        let others: Vec<_> = groups.map(|group| scope.spawn(|| darkest(group))).collect();
        let mut pixels = darkest(first)?;
        for other in others {
            let other = other
                .join()
                .unwrap_or(Err(RasterPreprocessError::Arithmetic))?;
            for (shown, burned) in pixels.iter_mut().zip(other) {
                *shown = burned.min(*shown);
            }
        }
        Ok(pixels)
    })?;
    let (source, _) = tones;
    Ok(ProcessedGrayscale {
        policy: RasterPreprocessPolicy::TurnedLines,
        dimensions: (width, height),
        pixel_sha256: sha256(&pixels),
        pixels,
        ..source
    })
}

/// The value at a point of a grid, between its four nearest pixel centres.
fn between(pixels: &[u8], (width, height): (u32, u32), at: kurbo::Point) -> u8 {
    let axis = |v: f64, size: u32| {
        let v = (v - 0.5).clamp(0.0, f64::from(size - 1));
        let low = v.floor();
        (
            low as usize,
            (low as usize + 1).min(size as usize - 1),
            v - low,
        )
    };
    let ((left, right, x), (top, bottom, y)) = (axis(at.x, width), axis(at.y, height));
    let value = |row: usize, column: usize| f64::from(pixels[row * width as usize + column]);
    let along = |row| value(row, left) * (1.0 - x) + value(row, right) * x;
    (along(top) * (1.0 - y) + along(bottom) * y).round() as u8
}

/// The resampled and adjusted picture before its bitmap mode, and its coverage.
fn tones(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    settings: EngraveSettings,
) -> Result<(ProcessedGrayscale, Vec<u8>), RasterPreprocessError> {
    let (mut processed, coverage) = resample_affine(asset, transform, settings.density_lines_cm)?;
    let width = processed.dimensions.0 as usize;
    if settings.adjust != ImageAdjustments::default() {
        // Adjust the image's own tones: undo the composite onto white, then
        // composite once afterwards, so alpha applies exactly once and only
        // the image burns.
        for (v, &c) in processed.pixels.iter_mut().zip(&coverage) {
            let ink = (255 - u32::from(*v)) * 255;
            *v = if c == 0 {
                255
            } else {
                255 - ((ink + u32::from(c) / 2) / u32::from(c)).min(255) as u8
            };
        }
        adjust(
            &mut processed.pixels,
            width,
            settings.adjust,
            settings.pitch_mm(),
        );
        for (v, &c) in processed.pixels.iter_mut().zip(&coverage) {
            let ink = (255 - u32::from(*v)) * u32::from(c);
            *v = 255 - ((ink + 127) / 255) as u8;
        }
    }
    Ok((processed, coverage))
}

/// Columns and rows, and the width and height of one pixel in mm.
type PixelGrid = ((u32, u32), (f64, f64));

/// The width of a processed pixel and the distance between two scan lines.
pub fn scan_pitch_mm(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    settings: EngraveSettings,
) -> Result<(f64, f64), RasterPreprocessError> {
    if settings.mode == BitmapMode::PassThrough {
        return Ok(pass_through_grid(asset, transform)?.1);
    }
    Ok((settings.pitch_mm(), settings.pitch_mm()))
}

/// The columns and rows an upright picture burns in Pass-through mode, and
/// the size of each of its pixels in mm.
fn pass_through_grid(
    asset: &crate::raster::RasterAssetRef,
    t: crate::curves::CurveTransform,
) -> Result<PixelGrid, RasterPreprocessError> {
    let (_, _, w, h) = asset
        .bounds(t)
        .map_err(|_| RasterPreprocessError::InvalidDimensions)?;
    let (columns, rows) = (asset.info.pixel_width, asset.info.pixel_height);
    let (scale, skew) = (
        t.scale_x.abs().max(t.scale_y.abs()),
        t.skew_x.abs().max(t.skew_y.abs()),
    );
    // A quarter turn leaves rounding dust in the other two factors.
    let (columns, rows) = if skew <= scale * 1e-9 {
        (columns, rows)
    } else if scale <= skew * 1e-9 {
        (rows, columns)
    } else {
        return Err(RasterPreprocessError::PassThroughTurned);
    };
    let pitch = |mm: f64, pixels: u32| {
        let (finest, coarsest) = (
            10.0 / f64::from(crate::raster::MAX_DENSITY_LINES_CM),
            10.0 / f64::from(crate::raster::MIN_DENSITY_LINES_CM),
        );
        let pitch = mm / f64::from(pixels);
        (finest * (1.0 - 1e-9)..=coarsest * (1.0 + 1e-9))
            .contains(&pitch)
            .then(|| pitch.clamp(finest, coarsest))
            .ok_or(RasterPreprocessError::PassThroughPitch)
    };
    Ok(((columns, rows), (pitch(w, columns)?, pitch(h, rows)?)))
}

/// The picture's own pixels, flipped or turned as it is placed.
fn pass_through(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
) -> Result<ProcessedGrayscale, RasterPreprocessError> {
    let (dimensions, pitch_mm) = pass_through_grid(asset, transform)?;
    let per_mm = (1.0 / pitch_mm.0, 1.0 / pitch_mm.1);
    let (pixels, _) = nearest(asset, transform, dimensions, per_mm)?;
    Ok(ProcessedGrayscale {
        policy: RasterPreprocessPolicy::PassThrough,
        dimensions,
        pixel_sha256: sha256(&pixels),
        pixels,
        source_asset_sha256: asset.info.sha256.clone(),
        source_rgba_sha256: asset.info.rgba_sha256.clone(),
    })
}

/// The resampled luminance (composited onto white) and its coverage: the
/// resampled alpha, 0 outside the transformed image.
fn resample_affine(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    density_lines_cm: u16,
) -> Result<(ProcessedGrayscale, Vec<u8>), RasterPreprocessError> {
    let source = asset
        .asset()
        .map_err(|_| RasterPreprocessError::Arithmetic)?;
    let (_, _, w, h) = asset
        .bounds(transform)
        .map_err(|_| RasterPreprocessError::InvalidDimensions)?;
    let (width, height) = target_dimensions(w, h, density_lines_cm)?;
    if transform.skew_x == 0.0 && transform.skew_y == 0.0 {
        let alpha: Vec<u8> = source
            .rgba_bytes()
            .iter()
            .skip(3)
            .step_by(4)
            .copied()
            .collect();
        let mut coverage = if alpha.iter().all(|&a| a == 255) {
            vec![255; dimensions(width, height)?]
        } else {
            resample(&alpha, source.info().pixel_width, width, height)?
        };
        let mut processed = preprocess_grayscale(source, width, height)?;
        // Studio resamples the unflipped image, then mirrors the result.
        let (flip_x, flip_y) = (transform.scale_x < 0.0, transform.scale_y < 0.0);
        for pixels in [&mut processed.pixels, &mut coverage] {
            // Reversing the whole buffer turns it 180°; undo the row reversal
            // when only one axis is flipped.
            if flip_x != flip_y {
                pixels
                    .chunks_exact_mut(width as usize)
                    .for_each(<[u8]>::reverse);
            }
            if flip_y {
                pixels.reverse();
            }
        }
        if flip_x || flip_y {
            processed.pixel_sha256 = sha256(&processed.pixels);
        }
        return Ok((processed, coverage));
    }
    let per_mm = f64::from(density_lines_cm) / 10.0;
    let (pixels, coverage) = nearest(asset, transform, (width, height), (per_mm, per_mm))?;
    let processed = ProcessedGrayscale {
        policy: RasterPreprocessPolicy::AffineNearestLinePitch,
        dimensions: (width, height),
        pixel_sha256: sha256(&pixels),
        pixels,
        source_asset_sha256: asset.info.sha256.clone(),
        source_rgba_sha256: asset.info.rgba_sha256.clone(),
    };
    Ok((processed, coverage))
}

/// The luminance and alpha of the source pixel under the centre of each pixel
/// of a grid over the placed picture's box; white and 0 beside the picture.
fn nearest(
    asset: &crate::raster::RasterAssetRef,
    transform: crate::curves::CurveTransform,
    (width, height): (u32, u32),
    per_mm: (f64, f64),
) -> Result<(Vec<u8>, Vec<u8>), RasterPreprocessError> {
    let source = asset
        .asset()
        .map_err(|_| RasterPreprocessError::Arithmetic)?;
    let (x, y, ..) = asset
        .bounds(transform)
        .map_err(|_| RasterPreprocessError::InvalidDimensions)?;
    let gray = luminance(source.rgba_bytes());
    let inverse = crate::raster::checked_sampling_inverse(transform)
        .map_err(|_| RasterPreprocessError::Arithmetic)?;
    let mut pixels = vec![255; dimensions(width, height)?];
    let mut coverage = vec![0; pixels.len()];
    for row in 0..height {
        for col in 0..width {
            let local = inverse
                * kurbo::Point::new(
                    x + (f64::from(col) + 0.5) / per_mm.0,
                    y + (f64::from(row) + 0.5) / per_mm.1,
                );
            if !local.x.is_finite() || !local.y.is_finite() {
                return Err(RasterPreprocessError::Arithmetic);
            }
            if local.x >= 0.0
                && local.y >= 0.0
                && local.x < f64::from(asset.info.pixel_width)
                && local.y < f64::from(asset.info.pixel_height)
            {
                let index = local.y.floor() as usize * asset.info.pixel_width as usize
                    + local.x.floor() as usize;
                pixels[(row * width + col) as usize] = gray[index];
                coverage[(row * width + col) as usize] = source.rgba_bytes()[index * 4 + 3];
            }
        }
    }
    Ok((pixels, coverage))
}

/// Luminance of each RGBA pixel (Rec. 601; exact for gray pixels), with
/// transparency composited onto white.
pub fn luminance(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| {
            let v = if r == g && g == b {
                u32::from(r)
            } else {
                (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) + 500) / 1000
            };
            let a = u32::from(a);
            ((v * a + 255 * (255 - a) + 127) / 255) as u8
        })
        .collect()
}

/// Apply the black and white points, invert, brightness, contrast and gamma
/// (in that order), then sharpen or blur, then the effect. Default adjustments
/// leave the pixels unchanged. `pitch_mm` is the size of a pixel.
pub fn adjust(pixels: &mut [u8], width: usize, a: ImageAdjustments, pitch_mm: f64) {
    if a == ImageAdjustments::default() || width == 0 {
        return;
    }
    let lut: [u8; 256] = std::array::from_fn(|i| {
        let mut v = (i as f64 - a.black_point) / (a.white_point - a.black_point);
        v = v.clamp(0.0, 1.0);
        if a.invert {
            v = 1.0 - v;
        }
        v += a.brightness / 100.0;
        v = (v - 0.5) * (1.0 + a.contrast / 100.0) + 0.5;
        (v.clamp(0.0, 1.0).powf(1.0 / a.gamma) * 255.0).round() as u8
    });
    for v in pixels.iter_mut() {
        *v = lut[usize::from(*v)];
    }
    let detail = a.detail_mm / pitch_mm;
    // At full strength a sharpened edge overshoots twice its contrast, and a
    // blurred one is all blur.
    let strength = a.sharpen / if a.sharpen > 0.0 { 50.0 } else { 100.0 };
    if a.sharpen != 0.0 && a.detail_mm > 0.0 {
        let soft = blurred(pixels, width, detail);
        for (v, soft) in pixels.iter_mut().zip(soft) {
            let own = f64::from(*v);
            *v = to_gray(own + strength * (own - f64::from(soft)));
        }
    } else if a.sharpen != 0.0 {
        let height = pixels.len() / width;
        let source = pixels.to_vec();
        let at = |x: usize, y: usize| f64::from(source[y * width + x]);
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        sum += at(nx, ny);
                    }
                }
                let count = ((y + 1).min(height - 1) - y.saturating_sub(1) + 1)
                    * ((x + 1).min(width - 1) - x.saturating_sub(1) + 1);
                let v = at(x, y);
                pixels[y * width + x] = to_gray(v + strength * (v - sum / count as f64));
            }
        }
    }
    draw_effect(pixels, width, a.effect, detail.max(0.7));
}

fn to_gray(value: f64) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

/// Edges are where a pixel differs from the blurred picture around it, or
/// from its neighbour towards the light; `detail` is in pixels.
fn draw_effect(pixels: &mut [u8], width: usize, effect: ImageEffect, detail: f64) {
    /// A pixel this much darker than what is around it is on an edge.
    const EDGE: f64 = 3.0;
    /// Emboss keeps the tones, a little flatter, under its light and shadow.
    const TONE: (f64, f64) = (0.826, 23.0);
    const LIGHT: f64 = 5.0;
    match effect {
        ImageEffect::None => {}
        ImageEffect::Sketch | ImageEffect::Outline => {
            let soft = blurred(pixels, width, detail);
            for (v, soft) in pixels.iter_mut().zip(soft) {
                let (own, soft) = (f64::from(*v), f64::from(soft));
                *v = match effect {
                    ImageEffect::Outline if own < soft - EDGE => 0,
                    ImageEffect::Outline => 255,
                    _ if own == 0.0 => 0,
                    _ => to_gray(own / soft.max(own) * 255.0),
                };
            }
        }
        ImageEffect::Emboss => {
            let soft = blurred(pixels, width, detail * 0.3);
            let height = pixels.len() / width;
            let across = (detail.round() as usize).max(1);
            let down = ((detail * 1.5).round() as usize).max(1);
            for (i, v) in pixels.iter_mut().enumerate() {
                let x = (i % width + across).min(width - 1);
                let y = (i / width + down).min(height - 1);
                let light = f64::from(soft[y * width + x]) - f64::from(soft[i]);
                *v = to_gray(f64::from(*v) * TONE.0 + TONE.1 + LIGHT * light);
            }
        }
    }
}

/// The picture blurred by nearly a Gaussian of deviation `sigma` pixels: three
/// running means each way, so that a wide blur costs no more than a small one.
fn blurred(pixels: &[u8], width: usize, sigma: f64) -> Vec<f32> {
    let mut out: Vec<f32> = pixels.iter().map(|&v| f32::from(v)).collect();
    let height = pixels.len() / width;
    // A mean over 2r + 1 pixels; the two outermost count for the part of r
    // beyond a whole number.
    let radius = ((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0;
    let mut line = Vec::with_capacity(width.max(height));
    for row in out.chunks_exact_mut(width) {
        line.clear();
        line.extend_from_slice(row);
        running_means(&mut line, radius);
        row.copy_from_slice(&line);
    }
    for x in 0..width {
        line.clear();
        line.extend(out[x..].iter().step_by(width));
        running_means(&mut line, radius);
        for (y, &v) in line.iter().enumerate() {
            out[y * width + x] = v;
        }
    }
    out
}

fn running_means(line: &mut [f32], radius: f64) {
    let (whole, part) = (radius.floor() as isize, radius.fract());
    let size = 2.0 * radius + 1.0;
    let last = line.len() as isize - 1;
    let mut source = line.to_vec();
    for _ in 0..3 {
        // Beyond its ends the line goes on as it ended.
        let at = |i: isize| f64::from(source[i.clamp(0, last) as usize]);
        let mut sum: f64 = (-whole..=whole).map(at).sum();
        for (i, v) in line.iter_mut().enumerate() {
            let i = i as isize;
            let ends = at(i - whole - 1) + at(i + whole + 1);
            *v = ((sum + part * ends) / size) as f32;
            sum += at(i + whole + 1) - at(i - whole);
        }
        source.copy_from_slice(line);
    }
}

/// Error-diffusion kernels as (dx, dy, weight) taps over a divisor. Atkinson
/// deliberately spreads only 6/8 of the error.
const FLOYD: (i32, &[(isize, usize, i32)]) = (16, &[(1, 0, 7), (-1, 1, 3), (0, 1, 5), (1, 1, 1)]);
const JARVIS: (i32, &[(isize, usize, i32)]) = (
    48,
    &[
        (1, 0, 7),
        (2, 0, 5),
        (-2, 1, 3),
        (-1, 1, 5),
        (0, 1, 7),
        (1, 1, 5),
        (2, 1, 3),
        (-2, 2, 1),
        (-1, 2, 3),
        (0, 2, 5),
        (1, 2, 3),
        (2, 2, 1),
    ],
);
const STUCKI: (i32, &[(isize, usize, i32)]) = (
    42,
    &[
        (1, 0, 8),
        (2, 0, 4),
        (-2, 1, 2),
        (-1, 1, 4),
        (0, 1, 8),
        (1, 1, 4),
        (2, 1, 2),
        (-2, 2, 1),
        (-1, 2, 2),
        (0, 2, 4),
        (1, 2, 2),
        (2, 2, 1),
    ],
);
const ATKINSON: (i32, &[(isize, usize, i32)]) = (
    8,
    &[
        (1, 0, 1),
        (2, 0, 1),
        (-1, 1, 1),
        (0, 1, 1),
        (1, 1, 1),
        (0, 2, 1),
    ],
);
const SIERRA: (i32, &[(isize, usize, i32)]) = (
    32,
    &[
        (1, 0, 5),
        (2, 0, 3),
        (-2, 1, 2),
        (-1, 1, 4),
        (0, 1, 5),
        (1, 1, 4),
        (2, 1, 2),
        (-1, 2, 2),
        (0, 2, 3),
        (1, 2, 2),
    ],
);

/// Turn a grayscale buffer into pure black (0) and white (255) for every mode
/// except Grayscale and Pass-through, which keep its tones. Pixels with zero `coverage`
/// (transparent or outside the image) end white and take no part in error
/// diffusion.
/// `to_upright` places the pixels on the upright grid, which the dots of a
/// halftone keep to however the lines are turned.
pub fn dither(
    pixels: &mut [u8],
    width: usize,
    settings: &EngraveSettings,
    coverage: &[u8],
    to_upright: kurbo::Affine,
) {
    match settings.mode {
        BitmapMode::Grayscale | BitmapMode::PassThrough => {}
        BitmapMode::Threshold => {
            for v in pixels.iter_mut() {
                *v = if f64::from(*v) < settings.threshold {
                    0
                } else {
                    255
                };
            }
        }
        BitmapMode::Halftone => {
            let dots_per_pixel = settings.pitch_mm() / settings.halftone.spacing_mm;
            halftone(
                pixels,
                width,
                dots_per_pixel,
                settings.halftone.angle_degrees,
                to_upright,
            );
        }
        BitmapMode::Bayer => bayer(pixels, width),
        BitmapMode::Floyd => diffuse(pixels, width, FLOYD, coverage),
        BitmapMode::Jarvis => diffuse(pixels, width, JARVIS, coverage),
        BitmapMode::Stucki => diffuse(pixels, width, STUCKI, coverage),
        BitmapMode::Atkinson => diffuse(pixels, width, ATKINSON, coverage),
        BitmapMode::Sierra => diffuse(pixels, width, SIERRA, coverage),
    }
    for (v, _) in pixels.iter_mut().zip(coverage).filter(|(_, c)| **c == 0) {
        *v = 255;
    }
}

fn diffuse(
    pixels: &mut [u8],
    width: usize,
    (divisor, taps): (i32, &[(isize, usize, i32)]),
    coverage: &[u8],
) {
    if width == 0 {
        return;
    }
    let height = pixels.len() / width;
    let mut work: Vec<i32> = pixels.iter().map(|&v| i32::from(v)).collect();
    for y in 0..height {
        for x in 0..width {
            if coverage[y * width + x] == 0 {
                continue;
            }
            let old = work[y * width + x];
            let new = if old < 128 { 0 } else { 255 };
            pixels[y * width + x] = new as u8;
            let error = old - new;
            for &(dx, dy, weight) in taps {
                let nx = x.wrapping_add_signed(dx);
                if nx < width && y + dy < height && coverage[(y + dy) * width + nx] != 0 {
                    work[(y + dy) * width + nx] += error * weight / divisor;
                }
            }
        }
    }
}

/// Round dots on a turned square grid, each as large as its share of black.
/// The grid starts at the buffer's corner; `scale` is dots per pixel.
fn halftone(pixels: &mut [u8], width: usize, scale: f64, degrees: f64, to_upright: kurbo::Affine) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    for (i, v) in pixels.iter_mut().enumerate() {
        let at = to_upright * kurbo::Point::new((i % width) as f64 + 0.5, (i / width) as f64 + 0.5);
        let (x, y) = (at.x * scale, at.y * scale);
        let (across, down) = (x * cos + y * sin, y * cos - x * sin);
        let from_dot = (across - across.round()).hypot(down - down.round());
        let ink = 1.0 - f64::from(*v) / 255.0;
        *v = if ink >= 1.0 || ink > disc_share(from_dot) {
            0
        } else {
            255
        };
    }
}

/// The share of a unit square that a disc of this radius at its centre covers.
fn disc_share(radius: f64) -> f64 {
    let square = radius * radius;
    let disc = std::f64::consts::PI * square;
    if radius <= 0.5 {
        return disc;
    }
    // Less the four parts of the disc beyond the square's sides.
    let half_chord = (square - 0.25).sqrt();
    (disc - 4.0 * (square * (0.5 / radius).acos() - 0.5 * half_chord)).min(1.0)
}

/// Ordered dither with the 8 × 8 Bayer matrix.
fn bayer(pixels: &mut [u8], width: usize) {
    for (i, v) in pixels.iter_mut().enumerate() {
        let (mut xy, mut y, mut rank) = ((i % width) ^ (i / width), i / width, 0u32);
        for _ in 0..3 {
            rank = (rank << 2) | ((xy as u32 & 1) << 1) | (y as u32 & 1);
            xy >>= 1;
            y >>= 1;
        }
        *v = if u32::from(*v) * 64 >= (2 * rank + 1) * 128 {
            255
        } else {
            0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ties_even_and_retained_vertical_border_fraction() {
        let horizontal = axis_table(2, 4096, true).unwrap();
        assert_eq!(horizontal[1024].coefficient, 0); // exactly 0.5, even0
        assert_eq!(horizontal[1025].coefficient, 2); // exactly 1.5, even2
        assert_eq!(horizontal[0].coefficient, 0);
        let vertical = axis_table(2, 60, false).unwrap();
        assert_eq!((vertical[0].a, vertical[0].b), (0, 0));
        assert_eq!(vertical[0].coefficient, 1058);
        assert_eq!((vertical[59].a, vertical[59].b), (1, 1));
        assert_eq!(vertical[59].coefficient, 990);
    }
}

#[cfg(test)]
mod processing_tests {
    use super::*;
    fn gradient() -> Vec<u8> {
        (0..16 * 64).map(|i| ((i % 64) * 255 / 63) as u8).collect()
    }
    /// Every mode but Pass-through, which neither adjusts nor turns a picture.
    fn resampled() -> impl Iterator<Item = BitmapMode> {
        BitmapMode::ALL
            .into_iter()
            .filter(|mode| *mode != BitmapMode::PassThrough)
    }
    fn mean(pixels: &[u8]) -> f64 {
        pixels.iter().map(|&v| f64::from(v)).sum::<f64>() / pixels.len() as f64
    }
    #[test]
    fn every_dither_is_deterministic_black_and_white_and_keeps_tone() {
        let source = gradient();
        for mode in BitmapMode::ALL {
            let mut once = source.clone();
            let settings = EngraveSettings {
                mode,
                ..Default::default()
            };
            dither(
                &mut once,
                64,
                &settings,
                &[255; 16 * 64],
                kurbo::Affine::IDENTITY,
            );
            let mut twice = source.clone();
            dither(
                &mut twice,
                64,
                &settings,
                &[255; 16 * 64],
                kurbo::Affine::IDENTITY,
            );
            assert_eq!(once, twice, "{mode:?}");
            if matches!(mode, BitmapMode::Grayscale | BitmapMode::PassThrough) {
                assert_eq!(once, source);
                continue;
            }
            assert!(once.iter().all(|&v| v == 0 || v == 255), "{mode:?}");
            // Atkinson spreads only 6/8 of the error, so it drifts more.
            let tolerance = if mode == BitmapMode::Atkinson {
                20.0
            } else {
                8.0
            };
            assert!(
                (mean(&once) - mean(&source)).abs() < tolerance,
                "{mode:?}: {} vs {}",
                mean(&once),
                mean(&source)
            );
            // Dark columns burn more than light ones.
            let column = |x: usize| (0..16).filter(|y| once[y * 64 + x] == 0).count();
            assert!(column(2) > column(61), "{mode:?}");
        }
        let mut uniform = vec![128; 64];
        let bayer = EngraveSettings {
            mode: BitmapMode::Bayer,
            ..Default::default()
        };
        dither(&mut uniform, 8, &bayer, &[255; 64], kurbo::Affine::IDENTITY);
        assert_eq!(uniform.iter().filter(|&&v| v == 0).count(), 32);
    }
    #[test]
    fn adjustments_map_tones_and_sharpen_edges() {
        let source: Vec<u8> = vec![0, 64, 128, 192, 255];
        let run = |a: ImageAdjustments| {
            let mut p = source.clone();
            adjust(&mut p, 5, a, 0.1);
            p
        };
        let base = ImageAdjustments::default();
        assert_eq!(run(base), source);
        assert_eq!(
            run(ImageAdjustments {
                invert: true,
                ..base
            }),
            [255, 191, 127, 63, 0]
        );
        let brighter = run(ImageAdjustments {
            brightness: 20.0,
            ..base
        });
        assert!(brighter.iter().zip(&source).all(|(b, s)| b >= s));
        assert_eq!(brighter[0], 51);
        let flat = run(ImageAdjustments {
            contrast: -100.0,
            ..base
        });
        assert!(flat.iter().all(|&v| v == 128));
        let steep = run(ImageAdjustments {
            contrast: 100.0,
            ..base
        });
        assert_eq!(steep, [0, 0, 129, 255, 255]);
        let light = run(ImageAdjustments { gamma: 2.0, ..base });
        assert!(light[2] > 128 && light[0] == 0 && light[4] == 255);
        let mut edge = vec![100, 100, 100, 200, 200, 200];
        adjust(
            &mut edge,
            6,
            ImageAdjustments {
                sharpen: 50.0,
                ..base
            },
            0.1,
        );
        assert!(edge[2] < 100 && edge[3] > 200 && edge[0] == 100 && edge[5] == 200);
        for bad in [
            ImageAdjustments {
                brightness: 101.0,
                ..base
            },
            ImageAdjustments { gamma: 0.0, ..base },
            ImageAdjustments {
                sharpen: f64::NAN,
                ..base
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }
    #[test]
    fn black_and_white_points_stretch_the_tones_between_them() {
        let run = |black_point, white_point, invert| {
            let mut p = vec![0, 40, 90, 140, 200, 255];
            let a = ImageAdjustments {
                black_point,
                white_point,
                invert,
                ..Default::default()
            };
            a.validate().unwrap();
            adjust(&mut p, 6, a, 0.1);
            p
        };
        assert_eq!(run(40., 140., false), [0, 0, 128, 255, 255, 255]);
        assert_eq!(run(40., 140., true), [255, 255, 128, 0, 0, 0]);
        assert_eq!(run(0., 255., false), [0, 40, 90, 140, 200, 255]);
        for (black_point, white_point) in [(140., 140.), (200., 100.), (-1., 255.), (0., 256.)] {
            let a = ImageAdjustments {
                black_point,
                white_point,
                ..Default::default()
            };
            assert!(a.validate().is_err(), "{black_point} {white_point}");
        }
    }
    /// A black square on white, 40 by 40 pixels of 0.1 mm.
    fn square() -> Vec<u8> {
        let inside = |i: usize| (10..30).contains(&(i % 40)) && (10..30).contains(&(i / 40));
        (0..1600)
            .map(|i| if inside(i) { 60 } else { 255 })
            .collect()
    }
    fn adjusted(a: ImageAdjustments) -> impl Fn(usize, usize) -> u8 {
        let mut p = square();
        a.validate().unwrap();
        adjust(&mut p, 40, a, 0.1);
        move |x, y| p[y * 40 + x]
    }
    #[test]
    fn blur_and_sharpening_reach_as_far_as_the_detail_size() {
        let soft = |detail_mm| {
            adjusted(ImageAdjustments {
                sharpen: -100.,
                detail_mm,
                ..Default::default()
            })
        };
        let (fine, wide) = (soft(0.), soft(0.3));
        assert_eq!((fine(8, 20), fine(20, 20)), (255, 60), "neighbours only");
        assert!((fine(9, 20), fine(10, 20)) == (190, 125));
        // Halfway at the edge, and a Gaussian's 16 % one deviation out.
        assert!((i32::from(wide(9, 20)) + i32::from(wide(10, 20)) - 315).abs() <= 1);
        let out = (f64::from(wide(6, 20)) + f64::from(wide(7, 20))) / 2.;
        assert!(((255. - out) / 195. - 0.16).abs() < 0.02, "{out}");
        assert_eq!((wide(0, 0), wide(20, 20)), (255, 60));
        let half = adjusted(ImageAdjustments {
            sharpen: -50.,
            detail_mm: 0.3,
            ..Default::default()
        });
        assert!(half(9, 20) > wide(9, 20) && half(9, 20) < 255);
        let sharp = adjusted(ImageAdjustments {
            sharpen: 25.,
            detail_mm: 0.3,
            ..Default::default()
        });
        assert!(sharp(10, 20) < 30 && sharp(20, 20) == 60);
    }
    #[test]
    fn effects_draw_the_edges_and_leave_flat_areas_plain() {
        let effect = |effect| {
            adjusted(ImageAdjustments {
                effect,
                detail_mm: 0.15,
                ..Default::default()
            })
        };
        let sketch = effect(ImageEffect::Sketch);
        assert_eq!(
            (sketch(2, 2), sketch(20, 20), sketch(8, 20)),
            (255, 255, 255)
        );
        assert!((60..200).contains(&sketch(10, 20)), "{}", sketch(10, 20));
        let outline = effect(ImageEffect::Outline);
        assert_eq!(
            (outline(2, 2), outline(20, 20), outline(9, 20)),
            (255, 255, 255)
        );
        assert_eq!(
            (outline(10, 20), outline(29, 20), outline(20, 10)),
            (0, 0, 0)
        );
        let emboss = effect(ImageEffect::Emboss);
        assert_eq!((emboss(2, 2), emboss(20, 20)), (234, 73), "the tones stay");
        assert!(
            emboss(20, 9) < 20 && emboss(20, 29) == 255,
            "dark above, lit below"
        );
    }
    /// The blur's cost does not grow with its size, nor does it leave the line.
    #[test]
    fn a_blur_wider_than_the_picture_gives_its_mean() {
        let wide = adjusted(ImageAdjustments {
            sharpen: -100.,
            detail_mm: 10.,
            ..Default::default()
        });
        assert!(wide(0, 0) > 200 && wide(20, 20) > 200);
        let mut one = vec![10];
        let a = ImageAdjustments {
            sharpen: -100.,
            detail_mm: 10.,
            effect: ImageEffect::Emboss,
            ..Default::default()
        };
        adjust(&mut one, 1, a, 0.1);
        assert_eq!(one, [31]);
    }
    #[test]
    fn adjustments_at_their_defaults_are_saved_as_before() {
        let saved = serde_json::to_string(&ImageAdjustments::default()).unwrap();
        let before =
            r#"{"brightness":0.0,"contrast":0.0,"gamma":1.0,"invert":false,"sharpen":0.0}"#;
        assert_eq!(saved, before);
        let read: ImageAdjustments = serde_json::from_str(before).unwrap();
        assert_eq!(read, ImageAdjustments::default());
    }
    #[test]
    fn transparency_composites_onto_white_and_colour_uses_luminance() {
        assert_eq!(
            luminance(&[
                0, 0, 0, 0, // transparent black
                0, 0, 0, 255, // opaque black
                0, 0, 0, 128, // half black
                77, 77, 77, 255, // gray is exact
                255, 0, 0, 255, // red
            ]),
            [255, 0, 127, 77, 76]
        );
    }
    fn rgba_asset(width: u32, rgba: &[u8]) -> crate::raster::RasterAssetRef {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, rgba.len() as u32 / 4 / width);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(rgba)
            .unwrap();
        crate::raster::RasterAssetRef::new(crate::raster::decode_png(&bytes).unwrap())
    }
    /// A 20 × 20 px image turned 30°, 0.5 mm per pixel.
    fn rotated() -> crate::curves::CurveTransform {
        let (sin, cos) = 30f64.to_radians().sin_cos();
        crate::curves::CurveTransform {
            scale_x: cos / 2.0,
            skew_y: sin / 2.0,
            skew_x: -sin / 2.0,
            scale_y: cos / 2.0,
            translate_x: 10.0,
            translate_y: 0.0,
        }
    }
    fn prepare(
        rgba: &[u8],
        transform: crate::curves::CurveTransform,
        mode: BitmapMode,
        adjust: ImageAdjustments,
    ) -> ProcessedGrayscale {
        let settings = EngraveSettings {
            density_lines_cm: 20,
            mode,
            adjust,
            ..EngraveSettings::default()
        };
        preprocess_affine(&rgba_asset(20, rgba), transform, settings).unwrap()
    }
    #[test]
    fn padding_around_rotated_image_never_burns_after_adjustments() {
        let black = [0, 0, 0, 255].repeat(400);
        let white = [255, 255, 255, 255].repeat(400);
        let invert = ImageAdjustments {
            invert: true,
            ..ImageAdjustments::default()
        };
        let darker = ImageAdjustments {
            brightness: -100.0,
            ..ImageAdjustments::default()
        };
        for mode in resampled() {
            // Inverted black artwork burns nothing, padding included.
            let inverted = prepare(&black, rotated(), mode, invert);
            assert!(inverted.pixels().iter().all(|&v| v == 255), "{mode:?}");
            // Darkened white artwork burns inside the image only.
            let dark = prepare(&white, rotated(), mode, darker);
            let (w, h) = dark.dimensions();
            let at = |x: u32, y: u32| dark.pixels()[(y * w + x) as usize];
            assert_eq!(at(w / 2, h / 2), 0, "{mode:?}");
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert_eq!(at(x, y), 255, "{mode:?} corner {x},{y}");
            }
        }
    }
    #[test]
    fn adjustments_do_not_apply_transparency_twice() {
        let rgba = [0, 0, 0, 128].repeat(400);
        let sharpen = ImageAdjustments {
            sharpen: 50.0,
            ..ImageAdjustments::default()
        };
        let upright = crate::curves::CurveTransform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..crate::curves::CurveTransform::default()
        };
        for transform in [upright, rotated()] {
            let plain = prepare(
                &rgba,
                transform,
                BitmapMode::Grayscale,
                ImageAdjustments::default(),
            );
            let sharp = prepare(&rgba, transform, BitmapMode::Grayscale, sharpen);
            let (w, h) = plain.dimensions();
            let centre = ((h / 2) * w + w / 2) as usize;
            assert!((126..=128).contains(&plain.pixels()[centre]));
            assert!(
                plain.pixels()[centre].abs_diff(sharp.pixels()[centre]) <= 1,
                "{} vs {}",
                plain.pixels()[centre],
                sharp.pixels()[centre]
            );
            if transform == upright {
                for (a, b) in plain.pixels().iter().zip(sharp.pixels()) {
                    assert!(a.abs_diff(*b) <= 1, "{a} vs {b}");
                }
            }
        }
    }
    #[test]
    fn transparent_pixels_stay_unburned_with_invert() {
        // Left half transparent black, right half opaque white.
        let rgba: Vec<u8> = (0..400)
            .flat_map(|i| if i % 20 < 10 { [0, 0, 0, 0] } else { [255; 4] })
            .collect();
        let invert = ImageAdjustments {
            invert: true,
            ..ImageAdjustments::default()
        };
        let upright = crate::curves::CurveTransform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..crate::curves::CurveTransform::default()
        };
        for mode in resampled() {
            for transform in [upright, rotated()] {
                let processed = prepare(&rgba, transform, mode, invert);
                let burned = processed.pixels().iter().filter(|&&v| v < 255).count();
                // Only the opaque half burns: at most about half the image.
                assert!(burned > 0, "{mode:?}");
                assert!(burned <= 20 * 10 + 20, "{mode:?}: {burned}");
            }
            let processed = prepare(&rgba, upright, mode, invert);
            let row = &processed.pixels()[200..220];
            assert!(row[..9].iter().all(|&v| v == 255), "{mode:?}: {row:?}");
            assert!(row[11..].iter().all(|&v| v == 0), "{mode:?}: {row:?}");
        }
    }
    /// Studio (flip-units-2026-12.md §1): a flipped bitmap is the unflipped
    /// image resampled to the line grid and then mirrored, over the same area.
    #[test]
    fn flipped_bitmap_is_the_mirrored_unflipped_resample() {
        // 400 × 250 px of 10 × 10 px blocks with value 5 × column + row.
        let rgba: Vec<u8> = (0..250u32)
            .flat_map(|y| (0..400u32).map(move |x| (5 * (x / 10) + y / 10) as u8))
            .flat_map(|v| [v, v, v, 255])
            .collect();
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 400, 250);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&rgba)
            .unwrap();
        let asset = crate::raster::RasterAssetRef::new(crate::raster::decode_png(&bytes).unwrap());
        let settings = EngraveSettings {
            density_lines_cm: 10,
            mode: BitmapMode::Grayscale,
            ..EngraveSettings::default()
        };
        for (width_mm, height_mm) in [(40.0, 25.0), (33.3, 20.81)] {
            let (sx, sy) = (width_mm / 400.0, height_mm / 250.0);
            let place = |flip_x: bool, flip_y: bool| crate::curves::CurveTransform {
                scale_x: if flip_x { -sx } else { sx },
                scale_y: if flip_y { -sy } else { sy },
                translate_x: 50.0 + if flip_x { width_mm } else { 0.0 },
                translate_y: 50.0 + if flip_y { height_mm } else { 0.0 },
                ..crate::curves::CurveTransform::default()
            };
            let run = |flip_x, flip_y| {
                let t = place(flip_x, flip_y);
                let bounds = asset.bounds(t).unwrap();
                let p = preprocess_affine(&asset, t, settings).unwrap();
                (bounds, p.dimensions(), p.pixels().to_vec())
            };
            let (bounds, (w, h), plain) = run(false, false);
            if width_mm == 40.0 {
                assert_eq!((w, h), (40, 25));
                for (i, &v) in plain.iter().enumerate() {
                    let (c, r) = (i as u32 % w, i as u32 / w);
                    assert_eq!(u32::from(v), 5 * c + r);
                }
            } else {
                assert_eq!((w, h), (34, 21));
            }
            let rows: Vec<&[u8]> = plain.chunks(w as usize).collect();
            let mirrored = |flip_x: bool, flip_y: bool| -> Vec<u8> {
                let mut rows: Vec<Vec<u8>> = rows.iter().map(|r| r.to_vec()).collect();
                if flip_x {
                    rows.iter_mut().for_each(|r| r.reverse());
                }
                if flip_y {
                    rows.reverse();
                }
                rows.concat()
            };
            for (flip_x, flip_y) in [(true, false), (false, true), (true, true)] {
                let (b, dims, pixels) = run(flip_x, flip_y);
                for (a, e) in [b.0, b.1, b.2, b.3]
                    .into_iter()
                    .zip([bounds.0, bounds.1, bounds.2, bounds.3])
                {
                    assert!((a - e).abs() < 1e-9);
                }
                assert_eq!(dims, (w, h));
                assert_eq!(
                    pixels,
                    mirrored(flip_x, flip_y),
                    "{width_mm} {flip_x} {flip_y}"
                );
            }
            if width_mm == 40.0 {
                let (_, _, h_flipped) = run(true, false);
                assert_eq!(&h_flipped[..3], &[195, 190, 185]);
            }
        }
    }
    #[test]
    fn threshold_burns_what_is_darker_than_its_level() {
        for (threshold, burned) in [(1.0, 1), (100.0, 1), (100.5, 2), (128.0, 2), (255.0, 4)] {
            let settings = EngraveSettings {
                mode: BitmapMode::Threshold,
                threshold,
                ..Default::default()
            };
            settings.validate().unwrap();
            let mut pixels = [0, 100, 128, 200, 255];
            dither(
                &mut pixels,
                5,
                &settings,
                &[255; 5],
                kurbo::Affine::IDENTITY,
            );
            let mut expected = [255; 5];
            expected[..burned].fill(0);
            assert_eq!(pixels, expected, "{threshold}");
        }
    }
    #[test]
    fn halftone_dots_have_the_spacing_the_angle_and_the_tone() {
        // 100 lines per cm and dots 2 mm apart: 20 pixels.
        let run = |gray: u8, angle_degrees: f64| {
            let settings = EngraveSettings {
                mode: BitmapMode::Halftone,
                density_lines_cm: 100,
                halftone: crate::raster::Halftone {
                    spacing_mm: 2.0,
                    angle_degrees,
                },
                ..Default::default()
            };
            let mut pixels = vec![gray; 400 * 400];
            dither(
                &mut pixels,
                400,
                &settings,
                &[255; 400 * 400],
                kurbo::Affine::IDENTITY,
            );
            pixels
        };
        for angle in [0.0, 22.5, 45.0] {
            for gray in [0, 26, 64, 128, 191, 230, 255] {
                let ink = 1.0 - mean(&run(gray, angle)) / 255.0;
                let wanted = 1.0 - f64::from(gray) / 255.0;
                // A dot of 20 × 20 pixels grows by up to eight at a time.
                assert!((ink - wanted).abs() < 0.025, "{gray} at {angle}°: {ink}");
            }
        }
        // Light gray: a dot on every grid point, nothing between them.
        let upright = run(230, 0.0);
        let at = |pixels: &[u8], x: f64, y: f64| pixels[y as usize * 400 + x as usize];
        for (x, y) in [(20.0, 20.0), (200.0, 40.0), (380.0, 380.0)] {
            assert_eq!(at(&upright, x, y), 0);
            assert_eq!(at(&upright, x + 10.0, y), 255);
            assert_eq!(at(&upright, x + 10.0, y + 10.0), 255);
        }
        // Turned 45°, the neighbours are on the diagonals.
        let turned = run(230, 45.0);
        let step = 20.0 * std::f64::consts::FRAC_1_SQRT_2;
        for n in 1..10 {
            let along = f64::from(n) * step;
            assert_eq!(at(&turned, along, along), 0, "{n}");
        }
        assert_eq!(at(&turned, 20.0, 0.0), 255);
    }
    #[test]
    fn halftone_dots_need_two_scan_lines() {
        let mut settings = EngraveSettings {
            mode: BitmapMode::Halftone,
            density_lines_cm: 100,
            ..Default::default()
        };
        settings.halftone.spacing_mm = 0.2;
        settings.validate().unwrap();
        settings.halftone.spacing_mm = 0.1;
        assert_eq!(
            settings.validate(),
            Err(crate::raster::RasterError::HalftoneTooFine)
        );
        // Another mode keeps the value for later without using it.
        settings.mode = BitmapMode::Floyd;
        settings.validate().unwrap();
        for bad in [f64::NAN, 0.0, 11.0] {
            settings.halftone.spacing_mm = bad;
            assert!(settings.validate().is_err());
        }
        for threshold in [0.0, 256.0, f64::NAN] {
            let settings = EngraveSettings {
                threshold,
                ..Default::default()
            };
            assert!(settings.validate().is_err());
        }
    }
    #[test]
    fn pass_through_keeps_every_pixel_however_the_picture_is_flipped_or_turned() {
        use crate::curves::CurveTransform;
        // 5 × 4 px of distinct tones, 0.25 × 0.5 mm each; the density, the
        // adjustments and the threshold are of no concern.
        let gray: Vec<u8> = (0..20).map(|i| i * 12).collect();
        let rgba: Vec<u8> = gray.iter().flat_map(|&v| [v, v, v, 255]).collect();
        let asset = rgba_asset(5, &rgba);
        let settings = EngraveSettings {
            mode: BitmapMode::PassThrough,
            density_lines_cm: 7,
            adjust: ImageAdjustments {
                invert: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let run = |transform: CurveTransform| {
            let processed = preprocess_affine(&asset, transform, settings).unwrap();
            assert_eq!(processed.policy(), RasterPreprocessPolicy::PassThrough);
            let pitch = scan_pitch_mm(&asset, transform, settings).unwrap();
            (processed.dimensions(), pitch, processed.pixels().to_vec())
        };
        let upright = CurveTransform {
            scale_x: 0.25,
            scale_y: 0.5,
            translate_x: 33.3,
            translate_y: 47.1,
            ..Default::default()
        };
        let near = |a: (f64, f64), b: (f64, f64)| {
            assert!(
                (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9,
                "{a:?}"
            );
        };
        let (dimensions, pitch, pixels) = run(upright);
        assert_eq!((dimensions, &pixels), ((5, 4), &gray));
        near(pitch, (0.25, 0.5));
        let (_, _, flipped) = run(CurveTransform {
            scale_x: -0.25,
            translate_x: 40.0,
            ..upright
        });
        let mirrored: Vec<u8> = gray
            .chunks(5)
            .flat_map(|r| r.iter().rev().copied())
            .collect();
        assert_eq!(flipped, mirrored);
        // A quarter turn clockwise, with the rounding dust a rotation leaves:
        // the first row of the result is the first column from the bottom up.
        let (dimensions, pitch, turned) = run(CurveTransform {
            scale_x: 1.5e-17,
            scale_y: -3e-17,
            skew_y: 0.25,
            skew_x: -0.5,
            translate_x: 40.0,
            translate_y: 20.0,
        });
        assert_eq!(dimensions, (4, 5));
        near(pitch, (0.5, 0.25));
        assert_eq!(turned[..4], [15 * 12, 10 * 12, 5 * 12, 0]);
        assert_eq!(turned[16..], [19 * 12, 14 * 12, 9 * 12, 4 * 12]);

        let refusal = |t| preprocess_affine(&asset, t, settings).unwrap_err();
        assert_eq!(refusal(rotated()), RasterPreprocessError::PassThroughTurned);
        for scale in [0.03, 10.5] {
            let resized = CurveTransform {
                scale_x: scale,
                scale_y: scale,
                ..upright
            };
            assert_eq!(refusal(resized), RasterPreprocessError::PassThroughPitch);
        }
    }
    #[test]
    fn target_grid_follows_density() {
        assert_eq!(target_dimensions(40.0, 25.0, 20).unwrap(), (80, 50));
        assert_eq!(target_dimensions(40.0, 25.0, 60).unwrap(), (240, 150));
        assert_eq!(target_dimensions(10.0, 1.0, 300).unwrap(), (300, 30));
        assert_eq!(target_dimensions(10.0, 1.0, 1).unwrap(), (1, 1));
        assert!(target_dimensions(10.0, 1.0, 0).is_err());
    }
}
