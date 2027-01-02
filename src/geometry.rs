use lasercraft::{
    curves,
    finished_piece::Surface,
    model::{Document, Point, Shape},
    prepared_processing::{PreparedItem, PreparedRasterItem, compile_prepared_document},
    primitives,
    processing::{ProcessingItem, compile_processing_document},
    score::PlanarTranslation,
    shared_edges::cut_lines,
    vector_fill::FillItem,
};
use lasercraft_ui_model::simulator::{LineOf, Playback};

pub(crate) fn render_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<std::sync::Arc<gpui_kit::RenderImage>> {
    let mut pixels = rgba.to_vec();
    // GPUI consumes BGRA; never alter the retained source or row orientation.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::RgbaImage::from_raw(width, height, pixels).map(|pixels| {
        std::sync::Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(pixels)]))
    })
}

pub fn design_path(
    filled: bool,
    contours: &[Vec<Point>],
    viewport: Viewport,
    origin: gpui_kit::Point<gpui_kit::Pixels>,
    selected: bool,
) -> Result<gpui_kit::Path, String> {
    use gpui_kit::{FillOptions, FillRule, PathBuilder, PathStyle, point, px};
    let mut path = if filled {
        PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
            fill_rule: FillRule::NonZero,
        }))
    } else {
        PathBuilder::stroke(px(if selected { 2. } else { 1. }))
    };
    for contour in contours {
        if let Some((first, rest)) = contour.split_first() {
            path.move_to(point(
                origin.x + px(viewport.x(first.x)),
                origin.y + px(viewport.y(first.y)),
            ));
            for point_mm in rest {
                path.line_to(point(
                    origin.x + px(viewport.x(point_mm.x)),
                    origin.y + px(viewport.y(point_mm.y)),
                ));
            }
            if filled {
                path.close();
            }
        }
    }
    path.build().map_err(|error| error.to_string())
}

/// The printed outline of `contours`, `width` pixels wide.
pub fn printed_line(
    contours: &[Vec<Point>],
    width: f32,
    viewport: Viewport,
    origin: gpui_kit::Point<gpui_kit::Pixels>,
) -> Option<gpui_kit::Path> {
    use gpui_kit::{PathBuilder, point, px};
    let mut path = PathBuilder::stroke(px(width.max(0.5)));
    for contour in contours {
        for (at, corner) in contour.iter().enumerate() {
            let corner = point(
                origin.x + px(viewport.x(corner.x)),
                origin.y + px(viewport.y(corner.y)),
            );
            if at == 0 {
                path.move_to(corner);
            } else {
                path.line_to(corner);
            }
        }
    }
    path.build().ok()
}

pub type Picture = std::sync::Arc<gpui_kit::RenderImage>;

#[derive(Clone, Debug)]
pub struct Outline {
    pub image: Option<Picture>,
    pub id: u64,
    pub filled: bool,
    pub contours: Vec<Vec<Point>>,
    pub bounds: (f64, f64, f64, f64),
}

#[derive(Clone, Debug)]
pub struct Geometry {
    pub outlines: Vec<Outline>,
    /// Edges the job leaves out because a neighbour cuts them.
    pub shared_edges: Vec<Vec<Point>>,
    /// Leads that cut into another object.
    pub crossing_leads: Vec<[Point; 2]>,
    /// Leads shortened or left out for lack of room.
    pub shortened_leads: usize,
    /// Objects the job cuts off at the edge of the bed. Only the editor's
    /// own geometry counts them.
    pub past_edge: usize,
    /// The engraved pictures whose real lines are traced. Any other has its
    /// picture in its outline, and a line for each row.
    pub traced_pictures: Vec<u64>,
    pub error: Option<String>,
}

impl Geometry {
    pub fn document(document: &Document) -> Self {
        Self::build(document, |_| None)
    }

    /// The geometry of `document`, given that this is the geometry of
    /// `previous`: a shape keeps its outline when it and its processing
    /// assignments, the only inputs of its outline, are unchanged.
    pub fn updated(&self, previous: &Document, document: &Document) -> Self {
        let shapes: std::collections::HashMap<u64, &Shape> = previous
            .shapes
            .iter()
            .map(|shape| (shape.id(), shape))
            .collect();
        let outlines: std::collections::HashMap<u64, &Outline> = self
            .outlines
            .iter()
            .map(|outline| (outline.id, outline))
            .collect();
        Self::build(document, |shape| {
            let id = shape.id();
            (shapes.get(&id) == Some(&shape)
                && previous.vector_assignment(id).ok() == document.vector_assignment(id).ok()
                && previous.image_print_layer(id).is_some()
                    == document.image_print_layer(id).is_some())
            .then(|| outlines.get(&id).copied().cloned())
            .flatten()
        })
    }

    fn build(document: &Document, mut reuse: impl FnMut(&Shape) -> Option<Outline>) -> Self {
        let mut outlines = Vec::new();
        let mut error = None;
        // Draw what clipping masks leave; a mask that can't apply shows the
        // objects whole and says why.
        let masked = document.masked().unwrap_or_else(|reason| {
            error = Some(reason.to_string());
            std::borrow::Cow::Borrowed(document)
        });
        let document = masked.as_ref();
        for shape in &document.shapes {
            // A picture without its preview is tried again, to say why.
            let shown = |outline: &Outline| {
                outline.image.is_some() || !matches!(shape, Shape::Bitmap { .. })
            };
            if let Some(outline) = reuse(shape).filter(shown) {
                outlines.push(outline);
                continue;
            }
            let contours = match shape {
                Shape::Rectangle { corners, .. } if corners.is_sharp() => shape
                    .world_rectangle_corners()
                    .map(|points| vec![points.to_vec()])
                    .map_err(|e| e.to_string()),
                Shape::Line { .. } => shape
                    .world_line_endpoints()
                    .map(|points| vec![points.to_vec()])
                    .map_err(|e| e.to_string()),
                Shape::Path { .. } => shape
                    .world_path_points()
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
                Shape::CurvePath {
                    geometry,
                    transform,
                    ..
                } => curves::world_layout_polyline(geometry, *transform)
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
                Shape::Ellipse { .. } | Shape::Rectangle { .. } => shape
                    .curve_outline()
                    .expect("curve outline")
                    .and_then(|(geometry, transform)| {
                        curves::world_layout_polyline(&geometry, transform)
                    })
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
                Shape::RegularPolygon {
                    nominal_width,
                    nominal_height,
                    count,
                    transform,
                    ..
                } => primitives::world_vertices(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    None,
                    *transform,
                )
                .map(|mut points| {
                    points.push(points[0]);
                    vec![points]
                })
                .map_err(|e| e.to_string()),
                Shape::Star {
                    nominal_width,
                    nominal_height,
                    count,
                    inner_scale,
                    transform,
                    ..
                } => primitives::world_vertices(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    Some(*inner_scale),
                    *transform,
                )
                .map(|mut points| {
                    points.push(points[0]);
                    vec![points]
                })
                .map_err(|e| e.to_string()),
                Shape::Text {
                    layout: lasercraft::text::TextLayout { outline, .. },
                    transform,
                    ..
                }
                | Shape::Outline {
                    outline, transform, ..
                }
                | Shape::Code {
                    outline, transform, ..
                } => outline
                    .world_layout_contours(*transform)
                    .map_err(|e| e.to_string()),
                Shape::Bitmap {
                    asset, transform, ..
                } => asset
                    .corners(*transform)
                    .map(|points| vec![points])
                    .map_err(|e| e.to_string()),
            };
            let contours = if let Some(binding) =
                document.processing_settings.iter().find(|binding| {
                    binding.shape_id == shape.id()
                        && binding.active_operation
                            == lasercraft::material_context::VectorOperation::Fill
                        && binding.fill.settings.engraving_style
                            == lasercraft::material_context::EngravingStyle::Outline
                }) {
                lasercraft::engraving_geometry::engraving_region(
                    shape,
                    binding.fill.settings.engraving_style,
                    binding.fill.settings.outline_width_mm,
                )
                .map(|path| {
                    let mut contours = Vec::new();
                    let mut current = Vec::new();
                    kurbo::flatten(path, 0.01, |el| match el {
                        kurbo::PathEl::MoveTo(p) => {
                            if !current.is_empty() {
                                contours.push(std::mem::take(&mut current));
                            }
                            current.push(Point { x: p.x, y: p.y });
                        }
                        kurbo::PathEl::LineTo(p) => current.push(Point { x: p.x, y: p.y }),
                        kurbo::PathEl::ClosePath => {
                            if let Some(first) = current.first().copied() {
                                current.push(first);
                            }
                            if !current.is_empty() {
                                contours.push(std::mem::take(&mut current));
                            }
                        }
                        _ => {}
                    });
                    if !current.is_empty() {
                        contours.push(current);
                    }
                    contours
                })
                .map_err(|e| e.to_string())
            } else {
                contours
            };
            match contours {
                Ok(contours) => outlines.push(Outline {
                    image: if let Shape::Bitmap {
                        asset,
                        transform,
                        engrave,
                        ..
                    } = shape
                    {
                        // A printed picture keeps its own colours.
                        if document.image_print_layer(shape.id()).is_none()
                            && (engrave.mode != lasercraft::raster::BitmapMode::Grayscale
                                || engrave.adjust != Default::default())
                        {
                            // Show what will be engraved: the processed grid.
                            // A picture that is clear in places stays clear
                            // where it burns nothing, over what lies below.
                            let clear = asset.asset().is_ok_and(|source| {
                                (source.rgba_bytes().iter().skip(3).step_by(4)).any(|&a| a < 255)
                            });
                            lasercraft::raster_preprocess::preprocess_shown(
                                asset, *transform, *engrave,
                            )
                            .map_err(|reason| {
                                error = Some(format!("Object #{}: {reason}", shape.id()));
                            })
                            .ok()
                            .and_then(|processed| {
                                let (width, height) = processed.dimensions();
                                let rgba: Vec<u8> = processed
                                    .pixels()
                                    .iter()
                                    .flat_map(|&v| {
                                        [v, v, v, if clear && v == 255 { 0 } else { 255 }]
                                    })
                                    .collect();
                                render_rgba(width, height, &rgba)
                            })
                        } else if transform.skew_x == 0.0
                            && transform.skew_y == 0.0
                            && transform.scale_x > 0.0
                            && transform.scale_y > 0.0
                        {
                            asset.asset().ok().and_then(|source| {
                                render_rgba(
                                    asset.info.pixel_width,
                                    asset.info.pixel_height,
                                    source.rgba_bytes(),
                                )
                            })
                        } else {
                            asset.bounds(*transform).ok().and_then(|(_, _, w, h)| {
                                let scale = (1024.0 / w.max(h)).min(6.0);
                                let width = (w * scale).ceil().max(1.0) as u32;
                                let height = (h * scale).ceil().max(1.0) as u32;
                                lasercraft::raster::transformed_rgba(
                                    asset, *transform, width, height,
                                )
                                .ok()
                                .and_then(|pixels| render_rgba(width, height, &pixels))
                            })
                        }
                    } else {
                        None
                    },
                    id: shape.id(),
                    filled: shape
                        .compound()
                        .is_some_and(|(outline, _)| outline.is_closed())
                        || document.processing_settings.iter().any(|binding| {
                            binding.shape_id == shape.id()
                                && binding.active_operation
                                    == lasercraft::material_context::VectorOperation::Fill
                        }),
                    bounds: shape.bounds(),
                    contours,
                }),
                Err(reason) => error = Some(format!("Object #{}: {reason}", shape.id())),
            }
        }
        Self {
            outlines,
            shared_edges: Vec::new(),
            crossing_leads: Vec::new(),
            shortened_leads: 0,
            past_edge: document.output_past_edge().len(),
            traced_pictures: Vec::new(),
            error,
        }
    }

    /// What an accessory-side tool will follow, once per object.
    fn tool_paths(document: &Document) -> Self {
        match lasercraft::foil::accessory_paths(document) {
            Ok(paths) => Self {
                outlines: paths
                    .into_iter()
                    .map(|(id, contours)| Outline {
                        image: None,
                        id,
                        filled: false,
                        contours,
                        bounds: document
                            .shapes
                            .iter()
                            .find(|shape| shape.id() == id)
                            .map_or((0., 0., 0., 0.), Shape::bounds),
                    })
                    .collect(),
                shared_edges: Vec::new(),
                crossing_leads: Vec::new(),
                shortened_leads: 0,
                past_edge: 0,
                traced_pictures: Vec::new(),
                error: None,
            },
            Err(error) => Self {
                outlines: Vec::new(),
                shared_edges: Vec::new(),
                crossing_leads: Vec::new(),
                shortened_leads: 0,
                past_edge: 0,
                traced_pictures: Vec::new(),
                error: Some(preview_error(&error)),
            },
        }
    }

    /// The compiled path to play; its shown pictures are numbered as in
    /// [`Self::shown_pictures`].
    pub fn playback(&self) -> Playback {
        let mut shown = 0..;
        let contours = self.outlines.iter().flat_map(|outline| {
            let of = if outline.image.is_some() {
                LineOf::ShownPicture(shown.next().unwrap_or_default())
            } else if self.traced_pictures.contains(&outline.id) {
                LineOf::TracedPicture(outline.id)
            } else {
                LineOf::Outline
            };
            (outline.contours.iter()).map(move |contour| (contour, of))
        });
        Playback::with_pictures(contours)
    }

    /// Whether the pictures the job engraves are traced with their real
    /// lines; `None` without any.
    pub fn pictures_traced(&self) -> Option<bool> {
        let shown = (self.outlines.iter())
            .any(|outline| outline.image.is_some() && !outline.contours.is_empty());
        (shown || !self.traced_pictures.is_empty()).then_some(!shown)
    }

    /// The pictures of a compiled path, printed or engraved.
    pub fn shown_pictures(&self) -> impl Iterator<Item = (&Picture, (f64, f64, f64, f64))> {
        (self.outlines.iter()).filter_map(|outline| Some((outline.image.as_ref()?, outline.bounds)))
    }

    /// What the job will burn: outlines with their Cut options applied, and
    /// the powered rows of engravings.
    pub fn compiled(document: &Document) -> Self {
        let mut runs = document.tool_runs().into_iter().map(|run| {
            let only = document.for_runs(std::slice::from_ref(&run));
            if run.tool.is_laser() {
                Self::laser_paths(&only)
            } else if run.tool.prints() {
                Self::print_picture(document, &run.layers)
            } else {
                Self::tool_paths(&only)
            }
        });
        let Some(mut all) = runs.next() else {
            return Self::laser_paths(document);
        };
        for next in runs {
            all.outlines.extend(next.outlines);
            all.shared_edges.extend(next.shared_edges);
            all.crossing_leads.extend(next.crossing_leads);
            all.shortened_leads += next.shortened_leads;
            all.traced_pictures.extend(next.traced_pictures);
            all.error = all.error.or(next.error);
        }
        all
    }

    /// A print has no path worth tracing: its likely look instead.
    fn print_picture(document: &Document, layers: &[u8]) -> Self {
        let (picture, error) = match lasercraft::inkjet::preview(document, layers) {
            Ok(picture) => (picture, None),
            Err(error) => (None, Some(error.to_string())),
        };
        let outlines = (picture.into_iter())
            .filter_map(|picture| {
                let [x, y, width, height] = picture.bounds_mm;
                Some(Outline {
                    image: Some(render_rgba(picture.width, picture.height, &picture.rgba)?),
                    id: 0,
                    filled: false,
                    contours: Vec::new(),
                    bounds: (x, y, width, height),
                })
            })
            .collect();
        Self {
            outlines,
            shared_edges: Vec::new(),
            crossing_leads: Vec::new(),
            shortened_leads: 0,
            past_edge: 0,
            traced_pictures: Vec::new(),
            error,
        }
    }

    fn laser_paths(document: &Document) -> Self {
        let pictures_go_out = document
            .output_shapes(lasercraft::output::OutputScope::PRIMARY)
            .any(|shape| matches!(shape, Shape::Bitmap { .. }));
        let compiled = if pictures_go_out {
            LaserWork::with_pictures(document)
        } else {
            compile_processing_document(document, PlanarTranslation::document_coordinates())
                .map(|compiled| LaserWork {
                    items: compiled.items,
                    fills: compiled.fill_items,
                    pictures: Vec::new(),
                })
                .map_err(|error| error.to_string())
        };
        let compiled = compiled.and_then(|work| {
            let cuts = cut_lines(&work.items, &work.fills).map_err(|error| error.to_string())?;
            Ok((work, cuts))
        });
        match compiled {
            Ok((work, cuts)) => {
                // By the operation each comes from, and whether it is a vector.
                let mut outlines = Vec::with_capacity(cuts.len());
                let mut shared_edges = Vec::new();
                let mut crossing_leads = Vec::new();
                let mut shortened_leads = 0;
                for cut in cuts {
                    let operation = cut.object_id;
                    let id = lasercraft::layer_operations::source_id(operation);
                    shared_edges.extend(cut.shared);
                    crossing_leads.extend(cut.crossing_leads);
                    shortened_leads += cut.shortened_leads;
                    let outline = Outline {
                        image: None,
                        id,
                        filled: false,
                        contours: cut.cut,
                        bounds: document
                            .shapes
                            .iter()
                            .find(|shape| shape.id() == id)
                            .map_or((0., 0., 0., 0.), Shape::bounds),
                    };
                    outlines.push((operation, true, outline));
                }
                for fill in work.fills {
                    // This editor Preview shows powered rows as separate paths;
                    // ordinary Process playback includes the full emitted motion.
                    let contours: Vec<Vec<Point>> = fill
                        .moves
                        .windows(2)
                        .filter(|pair| pair[1].phase == lasercraft::vector_fill::FillPhase::Powered)
                        .map(|pair| vec![pair[0].destination_mm, pair[1].destination_mm])
                        .collect();
                    if !contours.is_empty() {
                        let outline = Outline {
                            image: None,
                            id: lasercraft::layer_operations::source_id(fill.source_id),
                            filled: false,
                            bounds: lines_bounds(&contours),
                            contours,
                        };
                        outlines.push((fill.source_id, false, outline));
                    }
                }
                let traced = traced_pictures(&work.pictures);
                let traced_ids = (traced.iter().flatten())
                    .map(|outline| outline.id)
                    .collect();
                let pictures = traced.unwrap_or_else(|| shown_pictures(&work.pictures));
                outlines.extend(
                    pictures
                        .into_iter()
                        .map(|outline| (outline.id, false, outline)),
                );
                if pictures_go_out {
                    // In the order of the job, as it mixes pictures and lines.
                    let rank = document.output_rank();
                    let mixes = document.several_operations || document.follows_run_order();
                    outlines.sort_by_key(|(operation, vector, _)| {
                        let rank = rank(*operation);
                        if mixes {
                            (rank, usize::from(*vector))
                        } else {
                            (usize::from(*vector), rank)
                        }
                    });
                }
                Self {
                    outlines: (outlines.into_iter())
                        .map(|(_, _, outline)| outline)
                        .collect(),
                    traced_pictures: traced_ids,
                    shared_edges,
                    crossing_leads,
                    shortened_leads,
                    past_edge: 0,
                    error: None,
                }
            }
            Err(error) => Self {
                outlines: Vec::new(),
                shared_edges: Vec::new(),
                crossing_leads: Vec::new(),
                shortened_leads: 0,
                past_edge: 0,
                traced_pictures: Vec::new(),
                error: Some(preview_error(&error)),
            },
        }
    }
}

/// Above this many lines the pictures of a job are shown, not traced.
const MAX_TRACED_LINES: usize = 20_000;
/// The pictures shown together have about as many pixels as one of this width
/// and height.
const SHOWN_PIXELS: f64 = 1536.0;

/// What the laser does in a job.
struct LaserWork {
    items: Vec<ProcessingItem>,
    fills: Vec<FillItem>,
    pictures: Vec<PreparedRasterItem>,
}

impl LaserWork {
    fn with_pictures(document: &Document) -> Result<Self, String> {
        let prepared =
            compile_prepared_document(document, PlanarTranslation::document_coordinates())
                .map_err(|error| error.to_string())?;
        let mut work = Self {
            items: Vec::new(),
            fills: Vec::new(),
            pictures: Vec::new(),
        };
        for item in prepared.items {
            match item {
                PreparedItem::Vector(item) => work.items.push(item),
                PreparedItem::Fill(fill) => work.fills.push(fill),
                PreparedItem::Raster(picture) => work.pictures.push(picture),
            }
        }
        Ok(work)
    }
}

fn lines_bounds(lines: &[Vec<Point>]) -> (f64, f64, f64, f64) {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for point in lines.iter().flatten() {
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    (min_x, min_y, max_x - min_x, max_y - min_y)
}

/// The lines the laser burns for the pictures, unless they are too many.
fn traced_pictures(pictures: &[PreparedRasterItem]) -> Option<Vec<Outline>> {
    let mut left = MAX_TRACED_LINES;
    let mut outlines = Vec::with_capacity(pictures.len());
    for picture in pictures {
        let contours = picture.burned_lines(false, left)?;
        left -= contours.len();
        if !contours.is_empty() {
            outlines.push(Outline {
                image: None,
                id: picture.source_id,
                filled: false,
                bounds: lines_bounds(&contours),
                contours,
            });
        }
    }
    Some(outlines)
}

/// The pictures as all their passes leave them, each with one line per row for
/// the time it takes and the place of the head.
fn shown_pictures(pictures: &[PreparedRasterItem]) -> Vec<Outline> {
    let pixels = SHOWN_PIXELS / (pictures.len().max(1) as f64).sqrt();
    (pictures.iter())
        .filter_map(|picture| {
            let surface = Surface::of_picture(picture, pixels);
            let rgba: Vec<u8> = (surface.ink.iter())
                .flat_map(|&ink| [0, 0, 0, ink])
                .collect();
            let (width, height) = (surface.width as u32, surface.height as u32);
            let size = |pixels: u32| f64::from(pixels) / surface.pixels_per_mm;
            let [x, y] = surface.origin;
            Some(Outline {
                image: Some(render_rgba(width, height, &rgba).filter(|_| width > 0)?),
                id: picture.source_id,
                filled: false,
                contours: picture.burned_lines(true, usize::MAX)?,
                bounds: (x, y, size(width), size(height)),
            })
        })
        .collect()
}

/// Why the outline preview is missing, without its bare codes.
fn preview_error(error: &impl std::fmt::Display) -> String {
    format!("Processing preview unavailable: {error}")
}

#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub scale: f32,
    pub width: f32,
    pub height: f32,
}

impl Viewport {
    pub fn new(document: &Document, extent: f32, zoom: u16) -> Self {
        let scale =
            extent / document.width_mm.max(document.height_mm) as f32 * f32::from(zoom) / 100.;
        Self {
            scale,
            width: document.width_mm as f32 * scale,
            height: document.height_mm as f32 * scale,
        }
    }

    pub fn x(self, mm: f64) -> f32 {
        mm as f32 * self.scale
    }
    pub fn y(self, mm: f64) -> f32 {
        mm as f32 * self.scale
    }
}

#[cfg(test)]
mod fill_tests {
    use super::*;

    /// Preview draws what the job burns, not the artwork: kerf, perforation
    /// gaps, tabs without power, and one line for a shared edge.
    #[test]
    fn the_preview_applies_the_cut_options() {
        use lasercraft::model::{CutOptions, ProcessingMode};
        let compiled = |options: CutOptions| {
            let mut c = lasercraft::Controller::new();
            for x in [10., 20.] {
                let id = c.add_rectangle(x, 10., 10., 10.).unwrap();
                c.set_processing_mode(id, ProcessingMode::Cut).unwrap();
                let mut settings = c.document().processing_settings(id).unwrap().cut;
                settings.cut_options = options;
                c.set_process_settings(id, ProcessingMode::Cut, settings)
                    .unwrap();
            }
            Geometry::compiled(c.document())
        };
        let lines = |geometry: &Geometry| -> Vec<Vec<(f64, f64)>> {
            let contours = &geometry.outlines[1].contours;
            contours
                .iter()
                .map(|c| c.iter().map(|p| (p.x, p.y)).collect())
                .collect()
        };
        let shared = compiled(CutOptions {
            shared_edges_enabled: true,
            ..CutOptions::OFF
        });
        assert_eq!(
            lines(&shared),
            [[(20., 10.), (30., 10.), (30., 20.), (20., 20.)]]
        );
        assert_eq!(
            shared.shared_edges,
            [[Point { x: 20., y: 20. }, Point { x: 20., y: 10. }]]
        );
        let kerf = compiled(CutOptions {
            kerf_enabled: true,
            kerf_distance_mm: 0.5,
            ..CutOptions::OFF
        });
        assert_eq!(lines(&kerf)[0][1], (30.5, 9.5));
        assert!(kerf.shared_edges.is_empty());
        let perforated = compiled(CutOptions {
            perforation_enabled: true,
            perforation_cut_mm: 6.,
            perforation_skip_mm: 4.,
            ..CutOptions::OFF
        });
        assert_eq!(
            lines(&perforated),
            [
                [(20., 10.), (26., 10.)],
                [(30., 10.), (30., 16.)],
                [(30., 20.), (24., 20.)],
                [(20., 20.), (20., 14.)],
            ]
        );
        for (power, pieces) in [(0., 3), (5., 1)] {
            let tabs = compiled(CutOptions {
                tabs_enabled: true,
                tab_power_percent: power,
                ..CutOptions::OFF
            });
            assert_eq!(lines(&tabs).len(), pieces);
        }
        // An offset the job refuses shows the reason instead of a path.
        let mut c = lasercraft::Controller::new();
        let id = c.add_rectangle(10., 10., 1.5, 1.5).unwrap();
        c.set_processing_mode(id, ProcessingMode::Cut).unwrap();
        let mut settings = c.document().processing_settings(id).unwrap().cut;
        settings.cut_options.kerf_enabled = true;
        settings.cut_options.kerf_distance_mm = -1.;
        c.set_process_settings(id, ProcessingMode::Cut, settings)
            .unwrap();
        let refused = Geometry::compiled(c.document());
        assert!(refused.outlines.is_empty());
        let error = refused.error.unwrap();
        assert!(error.contains("Kerf offset is too large"), "{error}");
    }

    /// Pictures are traced with every pass of their lines, or shown when those
    /// are too many, in their place in the job.
    #[test]
    fn the_preview_traces_pictures_or_shows_them() {
        use lasercraft::raster::{BitmapMode, EngraveSettings, RasterAssetRef, decode_png};
        let compiled = |side: u32, gray: fn(u32) -> u8, passes: u8, pixel_mm: f64| {
            let mut png = Vec::new();
            image::GrayImage::from_fn(side, side, |x, y| image::Luma([gray(x + y)]))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            let mut c = lasercraft::Controller::new();
            c.add_rectangle(10., 10., 10., 10.).unwrap();
            let mut document = c.document().clone();
            document.shapes.push(Shape::Bitmap {
                id: 9,
                asset: RasterAssetRef::new(decode_png(&png).unwrap()),
                transform: curves::CurveTransform {
                    scale_x: pixel_mm,
                    scale_y: pixel_mm,
                    translate_x: 40.,
                    translate_y: 50.,
                    ..Default::default()
                },
                engrave: EngraveSettings {
                    mode: BitmapMode::Threshold,
                    density_lines_cm: 50,
                    passes,
                    pass_turn_degrees: 90.,
                    ..Default::default()
                },
            });
            let compiled = Geometry::compiled(&document);
            assert_eq!(compiled.error, None);
            compiled
        };
        let length = |outline: &Outline| -> f64 {
            (outline.contours.iter())
                .map(|line| (line[1].x - line[0].x).hypot(line[1].y - line[0].y))
                .sum()
        };
        // 10 mm of black: 50 rows of 10 mm, twice.
        let once = compiled(10, |_| 0, 1, 1.);
        assert_eq!(once.pictures_traced(), Some(true));
        let picture = once.outlines.iter().find(|o| o.id == 9).unwrap();
        assert!(picture.image.is_none());
        assert_eq!(picture.contours.len(), 50);
        assert!((length(picture) - 500.).abs() < 1.);
        let twice = compiled(10, |_| 0, 2, 1.);
        let picture = twice.outlines.iter().find(|o| o.id == 9).unwrap();
        assert_eq!(picture.contours.len(), 100);
        let upright = |line: &Vec<Point>| (line[1].x - line[0].x).abs() < 1e-6;
        assert!(!picture.contours[..50].iter().any(upright));
        assert!(picture.contours[50..].iter().all(upright));
        assert_eq!(twice.outlines.len(), 2);

        // Chequered: each row has hundreds of lines.
        let many = compiled(500, |at| if at % 2 == 0 { 0 } else { 255 }, 1, 0.2);
        assert_eq!(many.pictures_traced(), Some(false));
        let (image, bounds) = many.shown_pictures().next().unwrap();
        let size = image.size(0);
        assert!(size.width.0 <= 1540 && size.height.0 <= 1540);
        assert!((bounds.0 - 40.).abs() < 0.5 && (bounds.2 - 100.).abs() < 1.);
        let picture = many.outlines.iter().find(|o| o.id == 9).unwrap();
        assert_eq!(picture.contours.len(), 500);
        let playback = many.playback();
        assert_eq!(playback.picture_shares(1), [1.]);
        assert!(playback.total_mm > 40_000.);
    }

    #[test]
    fn the_preview_follows_the_tool_of_the_sheet() {
        use lasercraft::{material_context::FoilStyle, tool::Tool};
        let mut document = Document::default();
        document.shapes.push(
            serde_json::from_str(
                r#"{"kind":"rectangle","id":1,"x":20.0,"y":30.0,"width":10.0,"height":6.0}"#,
            )
            .unwrap(),
        );
        document.initialize_vector_bindings();
        document.processing_settings[0].foil.settings.style = FoilStyle::Fill;
        document.tool = Tool::FineBlade;
        let blade = Geometry::compiled(&document);
        assert_eq!(blade.error, None);
        assert_eq!(blade.outlines[0].contours.len(), 1);
        assert_eq!(blade.outlines[0].contours[0].len(), 5);
        // The pen's Fill adds its hatch to the outline.
        document.tool = Tool::HotFoilPen;
        let pen = Geometry::compiled(&document);
        assert_eq!(pen.error, None);
        assert_eq!(pen.outlines[0].contours.len(), 2);
    }

    #[test]
    fn compiled_fill_preview_preserves_powered_rows_without_joining_transits() {
        use lasercraft::material_context::{FillSettings, VectorOperation};
        let mut document = Document::default();
        document.shapes.push(Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 20.,
            y: 30.,
            width: 10.,
            height: 6.,
        });
        document.initialize_vector_bindings();
        document.processing_settings[0].active_operation = VectorOperation::Fill;
        document.processing_settings[0].fill.settings = FillSettings {
            power_percent: 40.,
            speed_mm_s: 200.,
            density_lines_per_cm: 60,
            ..FillSettings::default()
        };
        let geometry = Geometry::compiled(&document);
        assert!(geometry.error.is_none());
        assert_eq!(geometry.outlines.len(), 1);
        let rows = &geometry.outlines[0].contours;
        assert_eq!(rows.len(), 36);
        assert!(
            rows.iter()
                .all(|row| row.len() == 2 && row[0].y == row[1].y)
        );
        assert_eq!(
            rows[0],
            vec![Point { x: 20., y: 30. }, Point { x: 30., y: 30. }]
        );
        assert_eq!(
            rows[1],
            vec![Point { x: 30., y: 30.167 }, Point { x: 20., y: 30.167 }]
        );
        assert_eq!(geometry.outlines[0].bounds, (20., 30., 10., 35.833 - 30.));
    }

    #[test]
    fn directed_line_is_one_open_unfilled_contour() {
        let mut document = Document::default();
        document.shapes.push(Shape::Line {
            id: 1,
            start: Point { x: 120.0, y: 90.0 },
            end_point: Point { x: -25.0, y: 10.0 },
            transform: Default::default(),
        });
        let geometry = Geometry::document(&document);
        assert!(geometry.error.is_none());
        assert_eq!(geometry.outlines.len(), 1);
        assert!(!geometry.outlines[0].filled);
        assert_eq!(
            geometry.outlines[0].contours,
            vec![vec![
                Point { x: 120.0, y: 90.0 },
                Point { x: 95.0, y: 100.0 },
            ]]
        );
        assert_eq!(geometry.outlines[0].bounds, (95.0, 90.0, 25.0, 10.0));
    }
    #[test]
    fn selected_primitives_render_closed_contours_and_derived_bounds() {
        let mut document = Document::default();
        let transform = curves::CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            translate_x: 100.0,
            translate_y: 110.0,
        };
        document.shapes.push(Shape::RegularPolygon {
            id: 2,
            nominal_width: 30.0,
            nominal_height: 20.0,
            count: 3,
            transform,
        });
        document.shapes.push(Shape::Star {
            id: 3,
            nominal_width: 30.0,
            nominal_height: 20.0,
            count: 5,
            inner_scale: 0.382,
            transform,
        });
        let geometry = Geometry::document(&document);
        assert!(geometry.error.is_none());
        assert_eq!(geometry.outlines.len(), 2);
        assert_eq!(geometry.outlines[0].contours[0].len(), 4);
        assert_eq!(geometry.outlines[1].contours[0].len(), 11);
        for outline in geometry.outlines {
            assert!(!outline.filled);
            assert_eq!(outline.contours[0].first(), outline.contours[0].last());
            assert_eq!(
                outline.bounds,
                document
                    .shapes
                    .iter()
                    .find(|shape| shape.id() == outline.id)
                    .unwrap()
                    .bounds()
            );
        }
    }
    #[test]
    fn bitmap_texture_preserves_rows_channels_and_transformed_bounds() {
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 17, 31, 47, 255,
        ];
        let image = super::render_rgba(2, 2, &rgba).unwrap();
        assert_eq!(
            image.as_bytes(0).unwrap(),
            &[
                0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 47, 31, 17, 255
            ]
        );
        assert_eq!(rgba[0], 255);
        let asset = lasercraft::raster::decode_png(include_bytes!(
            "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
        ))
        .unwrap();
        let mut document = Document::default();
        document.shapes.push(Shape::Bitmap {
            id: 99,
            asset: lasercraft::raster::RasterAssetRef::new(asset.clone()),
            transform: lasercraft::curves::CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                translate_x: 20.,
                translate_y: 30.,
                scale_x: 0.625,
                scale_y: 0.5,
            },
            engrave: Default::default(),
        });
        let geometry = Geometry::document(&document);
        let outline = geometry
            .outlines
            .iter()
            .find(|outline| outline.id == 99)
            .unwrap();
        assert_eq!(outline.bounds, (20., 30., 10., 6.));
        assert_eq!(outline.contours[0][2], Point { x: 30., y: 36. });
        assert_eq!(
            outline.image.as_ref().unwrap().as_bytes(0).unwrap(),
            asset.rgba_bytes()
        );
        assert_eq!(asset.info().pixel_width, 16);
        assert_eq!(asset.info().pixel_height, 12);
        // A dithered bitmap previews its processed black-and-white grid.
        if let Some(Shape::Bitmap { engrave, .. }) = document.shapes.last_mut() {
            engrave.mode = lasercraft::raster::BitmapMode::Floyd;
            engrave.density_lines_cm = 20;
        }
        let geometry = Geometry::document(&document);
        let image = geometry
            .outlines
            .iter()
            .find(|outline| outline.id == 99)
            .unwrap()
            .image
            .clone()
            .unwrap();
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (20, 12));
        assert!(
            image
                .as_bytes(0)
                .unwrap()
                .iter()
                .all(|&v| v == 0 || v == 255)
        );
    }
    fn compound_fill(inner_reversed: bool) -> String {
        let outer = vec![
            Point { x: 0., y: 0. },
            Point { x: 10., y: 0. },
            Point { x: 10., y: 10. },
            Point { x: 0., y: 10. },
        ];
        let mut inner = vec![
            Point { x: 3., y: 3. },
            Point { x: 7., y: 3. },
            Point { x: 7., y: 7. },
            Point { x: 3., y: 7. },
        ];
        if inner_reversed {
            inner.reverse();
        }
        let outline = Outline {
            image: None,
            id: 1,
            filled: true,
            contours: vec![outer, inner],
            bounds: (0., 0., 10., 10.),
        };
        let path = design_path(
            outline.filled,
            &outline.contours,
            Viewport {
                scale: 1.,
                width: 10.,
                height: 10.,
            },
            gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(0.)),
            false,
        )
        .unwrap();
        format!("{path:?}")
    }
    /// Official gpui paths are opaque, so check through their Debug form: a
    /// compound text fill keeps both contours as drawn and paints with the
    /// non-zero rule, which leaves counters drawn the opposite way open and
    /// fills same-winding overlaps.
    #[test]
    fn compound_text_fill_preserves_opposite_counters_and_nonzero_same_winding() {
        let (opposite, same) = (compound_fill(true), compound_fill(false));
        assert!(opposite.contains("even_odd: false"), "{opposite}");
        assert!(same.contains("even_odd: false"), "{same}");
        assert_ne!(opposite, same);
    }

    #[test]
    fn shaped_corners_are_drawn_and_hit_on_their_outline() {
        use lasercraft::corners::{CornerStyle, RectangleCorners};
        for style in [
            CornerStyle::Round,
            CornerStyle::InvertedRound,
            CornerStyle::Chamfer,
        ] {
            let document = Document {
                shapes: vec![Shape::Rectangle {
                    reflection: Default::default(),
                    corners: RectangleCorners {
                        radius: 3.,
                        style,
                        ..Default::default()
                    },
                    transform: Default::default(),
                    id: 1,
                    x: 20.,
                    y: 30.,
                    width: 10.,
                    height: 8.,
                }],
                ..Document::default()
            };
            let geometry = Geometry::document(&document);
            assert!(geometry.error.is_none(), "{:?}", geometry.error);
            let outline = &geometry.outlines[0];
            assert!(outline.contours[0].len() > 5, "{style:?}");
            assert_eq!(outline.bounds, (20., 30., 10., 8.));
            // The cut-away corner is empty; the middle is inside.
            assert!(!outline_hit(outline, (20.3, 30.3), 0.1), "{style:?}");
            assert!(outline_hit(outline, (25., 34.), 0.1), "{style:?}");
        }
    }
}

/// Test the actual retained contours, not the empty corners of a rotated AABB.
/// Coordinates and tolerance are document millimetres.
pub fn outline_hit(outline: &Outline, point: (f64, f64), tolerance: f64) -> bool {
    outline_hit_kind(outline, point, tolerance, true)
}

/// Text is picked anywhere on its box, not only on the glyphs, so the gaps
/// between letters and words select it too.
pub fn text_box_hit(document: &Document, id: u64, point: (f64, f64)) -> bool {
    document.shapes.iter().any(|shape| match shape {
        Shape::Text {
            id: text,
            layout,
            transform,
            ..
        } => *text == id && layout_box_hit(layout, *transform, point),
        _ => false,
    })
}

/// Whether a bed point is inside a text layout's box.
pub fn layout_box_hit(
    layout: &lasercraft::text::TextLayout,
    transform: curves::CurveTransform,
    point: (f64, f64),
) -> bool {
    let Ok(corners) = layout.box_corners(transform) else {
        return false;
    };
    // Inside a convex quad: on the same side of every edge, whichever way
    // the transform turns it.
    let sides: Vec<f64> = (0..4)
        .map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            (b.x - a.x) * (point.1 - a.y) - (b.y - a.y) * (point.0 - a.x)
        })
        .collect();
    sides.iter().all(|s| *s >= 0.) || sides.iter().all(|s| *s <= 0.)
}

/// The caret offset nearest a bed point in placed text.
pub fn text_offset_at(
    layout: &lasercraft::text::TextLayout,
    t: curves::CurveTransform,
    point: (f64, f64),
) -> Option<usize> {
    let det = t.scale_x * t.scale_y - t.skew_x * t.skew_y;
    let (dx, dy) = (point.0 - t.translate_x, point.1 - t.translate_y);
    let local = Point {
        x: (t.scale_y * dx - t.skew_x * dy) / det,
        y: (t.scale_x * dy - t.skew_y * dx) / det,
    };
    (det != 0. && local.x.is_finite() && local.y.is_finite())
        .then(|| layout.offset_at(local))
        .flatten()
}

/// Prefer actual strokes over another object's enclosing interior on dense drawings.
pub fn outline_stroke_hit(outline: &Outline, point: (f64, f64), tolerance: f64) -> bool {
    outline_hit_kind(outline, point, tolerance, false)
}
fn outline_hit_kind(outline: &Outline, point: (f64, f64), tolerance: f64, interior: bool) -> bool {
    use kurbo::{ParamCurveNearest, Shape as _};
    let query = kurbo::Point::new(point.0, point.1);
    if !point.0.is_finite() || !point.1.is_finite() || !tolerance.is_finite() || tolerance < 0.0 {
        return false;
    }
    // Most outlines are nowhere near the pointer: rule them out on their
    // extent before building a path.
    let near = |min: f64, max: f64, at: f64| min - tolerance <= at && at <= max + tolerance;
    let points = || outline.contours.iter().flatten();
    let (x0, x1) = points().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
        (lo.min(p.x), hi.max(p.x))
    });
    let (y0, y1) = points().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
        (lo.min(p.y), hi.max(p.y))
    });
    if !near(x0, x1, point.0) || !near(y0, y1, point.1) {
        return false;
    }
    let mut path = kurbo::BezPath::new();
    for contour in &outline.contours {
        let Some((first, rest)) = contour.split_first() else {
            continue;
        };
        path.move_to((first.x, first.y));
        for p in rest {
            path.line_to((p.x, p.y));
        }
        for edge in contour.windows(2) {
            if kurbo::Line::new((edge[0].x, edge[0].y), (edge[1].x, edge[1].y))
                .nearest(query, 1e-6)
                .distance_sq
                <= tolerance * tolerance
            {
                return true;
            }
        }
        if outline.filled || contour.last() == Some(first) {
            path.close_path();
        }
    }
    // Open contours have no interior; keep them out of winding accumulation.
    let closed = outline.filled
        || outline
            .contours
            .iter()
            .all(|c| c.len() > 2 && c.first() == c.last());
    interior && closed && path.winding(query) != 0
}

#[cfg(test)]
mod rotation_hit_tests {
    use super::*;
    #[test]
    fn empty_rotated_bounds_corner_is_not_artwork() {
        let outline = Outline {
            id: 1,
            image: None,
            filled: false,
            bounds: (0., 0., 20., 20.),
            contours: vec![vec![
                Point { x: 10., y: 0. },
                Point { x: 20., y: 10. },
                Point { x: 10., y: 20. },
                Point { x: 0., y: 10. },
                Point { x: 10., y: 0. },
            ]],
        };
        assert!(!outline_hit(&outline, (1., 1.), 0.1));
        assert!(outline_hit(&outline, (10., 10.), 0.1));
        assert!(outline_hit(&outline, (5., 5.), 0.1));
    }
}

#[cfg(test)]
mod rectangle_reflection_tests {
    use super::*;
    #[test]
    fn outlines_preserve_literal_rectangle_start_and_winding() {
        use lasercraft::model::RectangleReflection as R;
        for (reflection, expected) in [
            (
                R { x: false, y: false },
                [(20., 30.), (30., 30.), (30., 36.), (20., 36.), (20., 30.)],
            ),
            (
                R { x: true, y: false },
                [(30., 30.), (20., 30.), (20., 36.), (30., 36.), (30., 30.)],
            ),
            (
                R { x: false, y: true },
                [(20., 36.), (30., 36.), (30., 30.), (20., 30.), (20., 36.)],
            ),
            (
                R { x: true, y: true },
                [(30., 36.), (20., 36.), (20., 30.), (30., 30.), (30., 36.)],
            ),
        ] {
            let mut document = Document {
                shapes: vec![Shape::Rectangle {
                    transform: Default::default(),
                    id: 1,
                    x: 20.,
                    y: 30.,
                    width: 10.,
                    height: 6.,
                    reflection,
                    corners: Default::default(),
                }],
                ..Document::default()
            };
            document.initialize_vector_bindings();
            let geometry = Geometry::document(&document);
            assert!(geometry.error.is_none());
            assert_eq!(
                geometry.outlines[0].contours[0]
                    .iter()
                    .map(|p| (p.x, p.y))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
}

#[cfg(test)]
mod retained_line_path_frame_tests {
    use super::*;
    #[test]
    fn render_contours_use_literal_world_points_and_preserve_directed_order() {
        let transform = curves::CurveTransform {
            scale_x: -1.,
            scale_y: 2.,
            skew_x: 0.5,
            translate_x: 60.,
            translate_y: 30.,
            ..Default::default()
        };
        let mut document = Document {
            shapes: vec![
                Shape::Line {
                    id: 1,
                    start: Point { x: 10., y: 20. },
                    end_point: Point { x: -4., y: 3. },
                    transform,
                },
                Shape::Path {
                    id: 2,
                    points: vec![
                        Point { x: 10., y: 20. },
                        Point { x: 6., y: 23. },
                        Point { x: 12., y: 25. },
                    ],
                    transform,
                },
            ],
            ..Document::default()
        };
        document.initialize_vector_bindings();
        document.validate().unwrap();
        let geometry = Geometry::document(&document);
        assert!(geometry.error.is_none());
        assert_eq!(
            geometry.outlines[0].contours,
            vec![vec![Point { x: 60., y: 70. }, Point { x: 65.5, y: 76. }]]
        );
        assert_eq!(
            geometry.outlines[1].contours,
            vec![vec![
                Point { x: 60., y: 70. },
                Point { x: 65.5, y: 76. },
                Point { x: 60.5, y: 80. }
            ]]
        );
        assert_eq!(geometry.outlines[0].bounds, (60., 70., 5.5, 6.));
        assert_eq!(geometry.outlines[1].bounds, (60., 70., 5.5, 10.));
    }

    /// What lies under the clear parts of an adjusted picture stays visible.
    #[test]
    fn a_picture_clear_in_places_does_not_hide_what_is_below() {
        let alphas = |clear: u8| {
            let rgba = [[0, 0, 0, 255], [0, 0, 0, clear]].concat();
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_raw(2, 1, rgba)
                .unwrap()
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            let asset = lasercraft::raster::RasterAssetRef::new(
                lasercraft::raster::decode_png(png.get_ref()).unwrap(),
            );
            let engrave = lasercraft::raster::EngraveSettings {
                mode: lasercraft::raster::BitmapMode::Floyd,
                ..Default::default()
            };
            let mut document = Document::default();
            document.shapes.push(Shape::Bitmap {
                id: 1,
                asset,
                transform: curves::CurveTransform::from_affine(kurbo::Affine::scale(5.)).unwrap(),
                engrave,
            });
            let geometry = Geometry::document(&document);
            assert!(geometry.error.is_none(), "{:?}", geometry.error);
            let image = geometry.outlines[0].image.clone().unwrap();
            let bytes = image.as_bytes(0).unwrap();
            (bytes[3], bytes[bytes.len() - 1])
        };
        assert_eq!(alphas(0), (255, 0));
        assert_eq!(alphas(255), (255, 255));
    }
}
