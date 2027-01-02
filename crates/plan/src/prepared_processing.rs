//! Shared local prepared document, preserving distinct vector and raster operations.
use crate::{
    ErrorCode,
    model::ProcessingDocumentOrdering,
    model::{Document, MAX_FILE_BYTES, Shape},
    processing::{ProcessingDocumentMode, ProcessingItem, ProcessingRepeatOrder},
    raster::EngraveSettings,
    raster_preprocess::{RasterPreprocessError, preprocess_lines},
    raster_scan::{
        RasterScanError, RasterScanParameters, RasterScanPhase, RasterScanPlan, RasterScanRecord,
        compile_grayscale_scan,
    },
    score::{PlanarTranslation, push_motion_line, quantize},
};

/// Object-local diagnostic body in the order its selected runs execute.
/// The job renderer uses the typed runs directly; this never resamples them.
pub(crate) fn selected_motion_body(
    item: &ProcessingItem,
    runs: &[&crate::vector_planning::VectorRun],
) -> Result<String, crate::vector_planning::VectorPlanPreservation> {
    use crate::vector_planning::VectorPlanPreservation;
    if runs.is_empty() {
        return Err(VectorPlanPreservation::SourceAssociation);
    }
    let mut body = String::new();
    for run in runs {
        for pass in 0..item.settings.passes {
            for (index, point) in run.emitted_points.iter().enumerate() {
                let opcode = if index == 0 { "G0" } else { "G1" };
                let power_feed = (pass == 0 && index == 1)
                    .then_some((item.normalized_power_s, item.normalized_feed_f));
                push_motion_line(&mut body, opcode, *point, power_feed);
                if body.len() > MAX_FILE_BYTES {
                    return Err(VectorPlanPreservation::ResourceLimit);
                }
            }
        }
    }
    Ok(body)
}
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedDocument {
    pub mode: ProcessingDocumentMode,
    pub ordering: ProcessingDocumentOrdering,
    pub repeat_order: ProcessingRepeatOrder,
    pub machine_sequence_verified: bool,
    pub translation: PlanarTranslation,
    pub items: Vec<PreparedItem>,
    pub total_outline_length_mm: f64,
    pub total_processing_length_mm: f64,
    /// Present only when every ordinary vector contour was qualified and routed.
    pub vector_execution_plan: Option<crate::vector_planning::VectorExecutionPlan>,
    pub vector_plan_qualification: crate::vector_planning::VectorPlanQualification,
}
// A vector item carries its source shape, as large as editable text is;
// boxing it would cost more in code than its bytes.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum PreparedItem {
    Vector(ProcessingItem),
    Raster(PreparedRasterItem),
    Fill(crate::vector_fill::FillItem),
}
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedRasterItem {
    pub source_id: u64,
    pub settings: EngraveSettings,
    /// The lines of the first pass, and of them all unless they turn.
    pub scan: RasterScanPlan,
    /// The lines of each later pass, when they turn from one to the next.
    pub turned: Vec<RasterScanPlan>,
    pub processed: PreparedRasterMetadata,
    pub processing_length_mm: f64,
}
impl PreparedRasterItem {
    /// The scan of each pass in turn.
    pub fn passes(&self) -> impl Iterator<Item = &RasterScanPlan> {
        (0..self.settings.passes).map(|pass| self.pass(pass))
    }
    pub fn pass(&self, pass: u8) -> &RasterScanPlan {
        (usize::from(pass).checked_sub(1))
            .and_then(|later| self.turned.get(later))
            .unwrap_or(&self.scan)
    }
    pub fn expanded_record_count(&self) -> usize {
        self.passes().map(|scan| scan.records().len()).sum()
    }
    /// The lines burned with the laser on, in their order: once for all the
    /// passes, or pass by pass when they turn. With `whole_rows`, one from the
    /// first burned point of each row to its last. `None` above `limit` lines.
    pub fn burned_lines(
        &self,
        whole_rows: bool,
        limit: usize,
    ) -> Option<Vec<Vec<crate::model::Point>>> {
        let mut lines: Vec<Vec<crate::model::Point>> = Vec::new();
        for scan in std::iter::once(&self.scan).chain(&self.turned) {
            let (mut at, mut power) = (None, 0);
            // The row of the last line, and whether the laser is still on.
            let mut last = None;
            for record in scan.records() {
                let RasterScanRecord::Move {
                    destination_mm: to,
                    power_s,
                    phase,
                    row_index,
                    ..
                } = record
                else {
                    continue;
                };
                power = power_s.unwrap_or(power);
                let burns = *phase == RasterScanPhase::GrayRun && power > 0;
                if burns && let Some(from) = at {
                    let goes_on = last.is_some_and(|(row, on): (u32, bool)| {
                        row == *row_index && (on || whole_rows)
                    });
                    if goes_on && let Some(line) = lines.last_mut() {
                        line[1] = *to;
                    } else if lines.len() == limit {
                        return None;
                    } else {
                        lines.push(vec![from, *to]);
                    }
                    last = Some((*row_index, true));
                } else if let Some((_, on)) = &mut last {
                    *on = false;
                }
                at = Some(*to);
            }
        }
        Some(lines)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedRasterMetadata {
    pub width: u32,
    pub height: u32,
    pub source_asset_sha256: String,
    pub source_rgba_sha256: String,
    pub pixel_sha256: String,
    pub preprocess_policy: crate::raster_preprocess::RasterPreprocessPolicy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PreparedProcessingError {
    #[error(transparent)]
    Vector(crate::processing::ProcessingError),
    #[error("Raster object #{source_id}: {cause}")]
    Raster {
        source_id: u64,
        cause: RasterPreparationError,
    },
    #[error("Raster object #{source_id}: {cause}")]
    Asset {
        source_id: u64,
        cause: crate::raster::RasterError,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RasterPreparationError {
    #[error("invalid geometry or settings")]
    InvalidGeometry,
    #[error("resource limit exceeded")]
    ResourceLimit,
    #[error("no nonwhite pixels")]
    Empty,
    #[error("coordinate arithmetic failed")]
    Arithmetic,
    #[error(transparent)]
    PassThrough(RasterPreprocessError),
}
impl ErrorCode for PreparedProcessingError {
    fn code(&self) -> &'static str {
        match self {
            Self::Asset { cause, .. } => cause.code(),
            Self::Vector(e) => ErrorCode::code(e),
            Self::Raster { cause, .. } => match cause {
                RasterPreparationError::InvalidGeometry => "raster_invalid_geometry",
                RasterPreparationError::ResourceLimit => "raster_resource_limit",
                RasterPreparationError::Empty => "raster_empty",
                RasterPreparationError::Arithmetic => "raster_arithmetic_error",
                RasterPreparationError::PassThrough(_) => "raster_pass_through",
            },
        }
    }
}
impl PreparedItem {
    pub fn id(&self) -> u64 {
        match self {
            Self::Vector(v) => v.source.id(),
            Self::Raster(r) => r.source_id,
            Self::Fill(f) => f.source_id,
        }
    }
    pub fn object_id(&self) -> u64 {
        self.id()
    }
    pub fn passes(&self) -> u8 {
        match self {
            Self::Vector(v) => v.settings.passes,
            Self::Raster(r) => r.settings.passes,
            Self::Fill(f) => f.settings.passes,
        }
    }
    pub fn max_curve_deviation(&self) -> Option<f64> {
        match self {
            Self::Vector(v) => v
                .curve_approximation
                .iter()
                .chain(
                    v.contours
                        .iter()
                        .flatten()
                        .filter_map(|c| c.curve_approximation.as_ref()),
                )
                .map(|a| a.max_deviation_mm)
                .reduce(f64::max),
            Self::Raster(_) | Self::Fill(_) => None,
        }
    }
    pub fn max_curve_deviation_mm(&self) -> Option<f64> {
        self.max_curve_deviation()
    }
    pub fn processing_length_mm(&self) -> f64 {
        match self {
            Self::Vector(v) => v.processing_length_mm,
            Self::Raster(r) => r.processing_length_mm,
            Self::Fill(f) => f.processing_length_mm,
        }
    }
    pub fn is_raster(&self) -> bool {
        matches!(self, Self::Raster(_))
    }
    pub fn as_vector(&self) -> Option<&ProcessingItem> {
        if let Self::Vector(v) = self {
            Some(v)
        } else {
            None
        }
    }
}

impl From<RasterPreprocessError> for RasterPreparationError {
    fn from(e: RasterPreprocessError) -> Self {
        match e {
            RasterPreprocessError::ResourceLimit => Self::ResourceLimit,
            RasterPreprocessError::Arithmetic => Self::Arithmetic,
            RasterPreprocessError::PassThroughTurned | RasterPreprocessError::PassThroughPitch => {
                Self::PassThrough(e)
            }
            RasterPreprocessError::InvalidDimensions => Self::InvalidGeometry,
        }
    }
}
impl From<RasterScanError> for RasterPreparationError {
    fn from(e: RasterScanError) -> Self {
        match e {
            RasterScanError::EmptyRaster => Self::Empty,
            RasterScanError::ResourceLimit => Self::ResourceLimit,
            RasterScanError::Arithmetic => Self::Arithmetic,
            _ => Self::InvalidGeometry,
        }
    }
}
pub fn compile_prepared_document(
    document: &Document,
    translation: PlanarTranslation,
) -> Result<PreparedDocument, PreparedProcessingError> {
    let masked = document.for_output().map_err(|_| {
        PreparedProcessingError::Vector(crate::processing::ProcessingError::ClipMask)
    })?;
    let document = &*masked;
    if document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby {
        return Err(PreparedProcessingError::Vector(
            crate::processing::ProcessingError::AutomaticRoutingStartRequired,
        ));
    }
    compile_prepared_sources(document, translation)
}

/// Source bodies only. The automatic mapper must qualify and install its route
/// before this result can be returned by a public preparation entrypoint.
pub(crate) fn compile_prepared_sources(
    document: &Document,
    translation: PlanarTranslation,
) -> Result<PreparedDocument, PreparedProcessingError> {
    // Preserve typed missing-asset errors before generic whole-document validation.
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        if let Shape::Bitmap {
            id,
            asset,
            transform,
            engrave,
        } = shape
        {
            if transform.validate().is_err() || engrave.validate().is_err() {
                return Err(PreparedProcessingError::Raster {
                    source_id: *id,
                    cause: RasterPreparationError::InvalidGeometry,
                });
            }
            asset
                .asset()
                .map_err(|cause| PreparedProcessingError::Asset {
                    source_id: *id,
                    cause,
                })?;
        }
    }
    let vector = crate::processing::compile_vectors_for_prepared(document, translation)
        .map_err(PreparedProcessingError::Vector)?;
    let mut vectors: std::collections::HashMap<_, _> = vector
        .items
        .into_iter()
        .map(|item| (item.source.id(), item))
        .collect();
    let mut fills: std::collections::HashMap<_, _> = vector
        .fill_items
        .into_iter()
        .map(|item| (item.source_id, item))
        .collect();
    let off_bed_ids = vector.off_bed_ids;
    let world_bed =
        crate::bed_clip::BedRect::for_document(document, PlanarTranslation::document_coordinates());
    let mut items = Vec::with_capacity(document.shapes.len());
    let mut expanded = 0usize;
    let mut total = 0.0;
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        if off_bed_ids.contains(&shape.id()) {
            continue;
        }
        let item = if let Some(fill) = fills.remove(&shape.id()) {
            PreparedItem::Fill(fill)
        } else if let Shape::Bitmap {
            id,
            asset,
            transform,
            engrave,
        } = shape
        {
            let compile = || -> Result<Option<PreparedRasterItem>, RasterPreparationError> {
                transform
                    .validate()
                    .map_err(|_| RasterPreparationError::InvalidGeometry)?;
                engrave
                    .validate()
                    .map_err(|_| RasterPreparationError::InvalidGeometry)?;
                let turns = engrave.passes_turn();
                let Some((scan, processed)) =
                    raster_pass((asset, *transform, *engrave), translation, world_bed, 0)?
                else {
                    return Ok(None);
                };
                let mut turned = Vec::new();
                for pass in 1..if turns { engrave.passes } else { 1 } {
                    let source = (asset, *transform, *engrave);
                    let lines = match raster_pass(source, translation, world_bed, pass) {
                        Ok(Some((lines, _))) => lines,
                        // So little is left at this angle that no line meets
                        // it: this pass is as the one before.
                        Ok(None) | Err(RasterPreparationError::Empty) => {
                            turned.last().unwrap_or(&scan).clone()
                        }
                        Err(cause) => return Err(cause),
                    };
                    turned.push(lines);
                }
                let length = if turns {
                    turned.iter().chain([&scan]).map(burnt_length_mm).sum()
                } else {
                    burnt_length_mm(&scan) * f64::from(engrave.passes)
                };
                if !length.is_finite() {
                    return Err(RasterPreparationError::Arithmetic);
                }
                Ok(Some(PreparedRasterItem {
                    source_id: *id,
                    settings: *engrave,
                    scan,
                    turned,
                    processed,
                    processing_length_mm: length,
                }))
            };
            let Some(raster) = compile().map_err(|cause| PreparedProcessingError::Raster {
                source_id: *id,
                cause,
            })?
            else {
                continue;
            };
            expanded = expanded
                .checked_add(raster.expanded_record_count())
                .filter(|&n| n <= crate::raster_scan::MAX_RECORDS)
                .ok_or(PreparedProcessingError::Raster {
                    source_id: *id,
                    cause: RasterPreparationError::ResourceLimit,
                })?;
            PreparedItem::Raster(raster)
        } else {
            PreparedItem::Vector(vectors.remove(&shape.id()).ok_or(
                PreparedProcessingError::Vector(
                    crate::processing::ProcessingError::InvalidDocument,
                ),
            )?)
        };
        total += item.processing_length_mm();
        if !total.is_finite() {
            return Err(PreparedProcessingError::Raster {
                source_id: item.id(),
                cause: RasterPreparationError::Arithmetic,
            });
        }
        items.push(item);
    }
    if !vectors.is_empty() || !fills.is_empty() {
        return Err(PreparedProcessingError::Vector(
            crate::processing::ProcessingError::InvalidDocument,
        ));
    }
    if items.is_empty() {
        return Err(PreparedProcessingError::Vector(
            crate::processing::ProcessingError::NothingOnBed,
        ));
    }
    crate::processing::order_processing_items(document, &mut items, PreparedItem::id)
        .map_err(PreparedProcessingError::Vector)?;
    Ok(PreparedDocument {
        mode: vector.mode,
        ordering: vector.ordering,
        repeat_order: vector.repeat_order,
        machine_sequence_verified: false,
        translation,
        items,
        total_outline_length_mm: vector.total_outline_length_mm,
        total_processing_length_mm: total,
        vector_execution_plan: None,
        vector_plan_qualification: crate::vector_planning::VectorPlanQualification::ExplicitLegacy,
    })
}

/// The lines of one pass of a picture, without what is off the bed; `None` when
/// that is all of it.
fn raster_pass(
    (asset, transform, engrave): (
        &crate::raster::RasterAssetRef,
        crate::curves::CurveTransform,
        EngraveSettings,
    ),
    translation: PlanarTranslation,
    world_bed: crate::bed_clip::BedRect,
    pass: u8,
) -> Result<Option<(RasterScanPlan, PreparedRasterMetadata)>, RasterPreparationError> {
    asset
        .bounds(transform)
        .map_err(|_| RasterPreparationError::InvalidGeometry)?;
    let angle_degrees = engrave.line_angle(pass);
    let (processed, corner) = preprocess_lines(asset, transform, engrave, angle_degrees)?;
    let (width, height) = processed.dimensions();
    let (column_mm, pitch_mm) = crate::raster_preprocess::scan_pitch_mm(asset, transform, engrave)?;
    let parameters = RasterScanParameters {
        origin_mm: crate::model::Point {
            x: quantize(corner.x).map_err(|_| RasterPreparationError::Arithmetic)?,
            y: quantize(corner.y).map_err(|_| RasterPreparationError::Arithmetic)?,
        },
        translation,
        column_mm,
        pitch_mm,
        maximum_power_s: engrave.power_percent * 10.0,
        feed_mm_min: engrave.speed_mm_s * 60.0,
        passes: if engrave.passes_turn() {
            1
        } else {
            engrave.passes
        },
        one_way: engrave.scan_mode == crate::material_context::ScanMode::OneWay,
        angle_degrees,
    };
    // Pixels off the bed are not engraved.
    let mut pixels = processed.pixels().to_vec();
    if crate::bed_clip::whiten_off_bed_pixels(
        &mut pixels,
        width,
        parameters.origin_mm,
        (column_mm, pitch_mm),
        world_bed,
        |p| parameters.on_bed(p),
    ) && pixels.iter().all(|&v| v >= 253)
    {
        return Ok(None);
    }
    let scan = compile_grayscale_scan(&pixels, width, height, parameters)?;
    let metadata = PreparedRasterMetadata {
        width,
        height,
        source_asset_sha256: processed.source_asset_sha256().into(),
        source_rgba_sha256: processed.source_rgba_sha256().into(),
        pixel_sha256: crate::raster::sha256(&pixels),
        preprocess_policy: processed.policy(),
    };
    Ok(Some((scan, metadata)))
}

/// What one pass runs over between the ends of its lines.
fn burnt_length_mm(scan: &RasterScanPlan) -> f64 {
    let mut prior: Option<crate::model::Point> = None;
    let mut length = 0.0;
    for record in scan.records() {
        if let RasterScanRecord::Move {
            destination_mm,
            phase,
            ..
        } = record
        {
            if *phase == RasterScanPhase::GrayRun
                && let Some(p) = prior
            {
                length += (destination_mm.x - p.x).hypot(destination_mm.y - p.y);
            }
            prior = Some(*destination_mm);
        }
    }
    length
}

/// Internal ordinary context. An unqualified native ordering retains the
/// complete legacy prepared result with a typed preservation reason.
pub(crate) fn compile_prepared_document_ordinary(
    document: &Document,
    translation: PlanarTranslation,
) -> Result<PreparedDocument, PreparedProcessingError> {
    let mut prepared = compile_prepared_document(document, translation)?;
    match crate::vector_planning::plan_ordinary_vectors(document, &prepared, translation) {
        Ok(mut plan) => {
            crate::bed_clip::clip_vector_plan(
                &mut plan,
                &prepared.items,
                crate::bed_clip::BedRect::for_document(document, translation),
            );
            let diagnostics: Result<Vec<_>, _> = prepared
                .items
                .iter()
                .enumerate()
                .map(|(item_index, prepared_item)| {
                    let PreparedItem::Vector(item) = prepared_item else {
                        return Ok(None);
                    };
                    let selected: Vec<_> = plan
                        .runs
                        .iter()
                        .filter(|run| {
                            plan.records[run.record_index].source_item_index == item_index
                        })
                        .collect();
                    selected_motion_body(item, &selected).map(Some)
                })
                .collect();
            let mut diagnostics = match diagnostics {
                Ok(diagnostics) => diagnostics,
                Err(reason) => {
                    prepared.vector_plan_qualification =
                        crate::vector_planning::VectorPlanQualification::Preserved(reason);
                    return Ok(prepared);
                }
            };
            prepared.total_outline_length_mm = plan.total_outline_length_mm;
            prepared.total_processing_length_mm = plan.total_processing_length_mm;
            for (item_index, prepared_item) in prepared.items.iter_mut().enumerate() {
                let PreparedItem::Vector(item) = prepared_item else {
                    continue;
                };
                let selected: Vec<_> = plan
                    .runs
                    .iter()
                    .filter(|run| plan.records[run.record_index].source_item_index == item_index)
                    .collect();
                item.motion_body = diagnostics[item_index]
                    .take()
                    .expect("validated vector diagnostic");
                item.outline_length_mm = selected.iter().map(|run| run.outline_length_mm).sum();
                item.processing_length_mm =
                    item.outline_length_mm * f64::from(item.settings.passes);
                if item.contours.is_none() {
                    item.emitted_points = selected[0].emitted_points.clone();
                    item.curve_approximation = selected.first().and_then(|run| {
                        let mut approximation =
                            plan.records[run.record_index].curve_approximation?;
                        approximation.max_quantization_error_mm += run.max_mapping_displacement_mm;
                        approximation.max_deviation_mm += run.max_mapping_displacement_mm;
                        Some(approximation)
                    });
                }
                if let Some(contours) = &mut item.contours {
                    for contour in contours {
                        if let Some(run) = selected.iter().find(|run| {
                            plan.records[run.record_index].original_contour_index
                                == Some(contour.contour_index)
                        }) {
                            contour.emitted_points = run.emitted_points.clone();
                            contour.outline_length_mm = run.outline_length_mm;
                            contour.curve_approximation = plan.records[run.record_index]
                                .curve_approximation
                                .map(|mut approximation| {
                                    approximation.max_quantization_error_mm +=
                                        run.max_mapping_displacement_mm;
                                    approximation.max_deviation_mm +=
                                        run.max_mapping_displacement_mm;
                                    approximation
                                });
                        }
                    }
                }
            }
            prepared.vector_plan_qualification = plan.qualification;
            prepared.vector_execution_plan = Some(plan);
        }
        Err(reason) => {
            prepared.vector_plan_qualification =
                crate::vector_planning::VectorPlanQualification::Preserved(reason)
        }
    }
    Ok(prepared)
}
