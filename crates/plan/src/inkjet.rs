//! Print jobs of the inkjet module: ink amounts, dots, dot files and the
//! program that plays them. The format and the machine's order of work were
//! observed, not guessed; `docs/design/inkjet.md` says what was compared.
use crate::job::{PlanarJobContext, PlanarJobError, PreparedPlanarJob};
use lasercraft_model::ink::InkSettings;
use lasercraft_model::model::{Document, DocumentError};
use lasercraft_model::output::OutputScope;
use lasercraft_model::print_render::PrintPage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter, write::SimpleFileOptions};

/// The density a page is rendered at: 635 by 1212 dpi, with the small
/// corrections the reference makes to each.
pub const PRINT_DPI_X: f64 = 635. * 1.001;
pub const PRINT_DPI_Y: f64 = 1212. * 0.995;
/// The part of the bed the print head reaches: left, top, right, bottom.
pub const PRINT_AREA_MM: [f64; 4] = [4., 13., 300., 299.];
/// From the head at the top of its travel to the material.
pub const MAX_DISTANCE_MM: f64 = 24.;
/// Between two bands the head goes 3 mm above its printing height, itself 1 mm
/// less than the distance. Nearer than this it would have to go above its top.
pub const MIN_DISTANCE_MM: f64 = 4.;
/// Above this distance the program ends by fetching the cover.
pub const COVER_DISTANCE_MM: f64 = 12.;

pub const ARCHIVE_FILENAME: &str = "ink_print.zip";
pub const PROGRAM_FILENAME: &str = "print_gcode.txt";
/// Bounds the memory of one print; a full page is about half of it.
pub const MAX_ARCHIVE_BYTES: usize = 192 * 1024 * 1024;

const COLUMNS_PER_MM: f64 = 25.;
const NOZZLES: usize = 684;
/// Rows between two bands, so four bands cross every row.
const BAND_ROWS: usize = 171;
const BAND_STEP_MM: f64 = 3.615;
/// The colours sit side by side in the head; this many columns follow the page.
const EXTRA_COLUMNS: usize = 70;
const RUN_OUT_MM: f64 = 4.;
const HEADER: [u8; 16] = *b"MBrush\0\0\x01\x02\0\0\0\0\0\0";
/// The number of 16-bit words in a column, then 18 groups of 120 nozzle bits.
const COLUMN_START: [u8; 2] = [0, 135];
const COLUMN_BYTES: usize = 272;

/// How one colour's nozzles are wired.
struct Wiring {
    /// The firing group, by nozzle modulo 36.
    groups: [u8; 36],
    /// The place in its group, by nozzle modulo 4 halved, then block of 36.
    slots: [[u8; 20]; 2],
    /// Columns the nozzle runs behind the page's edge, by nozzle modulo 4.
    lead: [usize; 4],
}
const WIRING: [Wiring; 3] = [
    Wiring {
        groups: [
            6, 15, 13, 8, 1, 10, 17, 3, 5, 14, 12, 7, 0, 9, 16, 2, 4, 13, 11, 6, 8, 17, 15, 1, 3,
            12, 10, 5, 7, 16, 14, 0, 2, 11, 9, 4,
        ],
        slots: [
            [
                42, 48, 41, 63, 40, 62, 55, 61, 54, 60, 110, 116, 109, 115, 108, 114, 107, 113,
                106, 112,
            ],
            [
                47, 53, 46, 52, 45, 51, 44, 50, 43, 49, 99, 105, 98, 104, 97, 119, 96, 118, 111,
                117,
            ],
        ],
        lead: [10, 12, 0, 1],
    },
    Wiring {
        groups: OTHER_GROUPS,
        slots: [
            [
                30, 36, 29, 35, 28, 34, 27, 33, 26, 32, 82, 88, 81, 103, 80, 102, 95, 101, 94, 100,
            ],
            [
                19, 25, 18, 24, 17, 39, 16, 38, 31, 37, 87, 93, 86, 92, 85, 91, 84, 90, 83, 89,
            ],
        ],
        lead: [30, 29, 41, 40],
    },
    Wiring {
        groups: OTHER_GROUPS,
        slots: [
            [
                7, 13, 6, 12, 5, 11, 4, 10, 3, 9, 59, 65, 58, 64, 57, 79, 56, 78, 71, 77,
            ],
            [
                2, 8, 1, 23, 0, 22, 15, 21, 14, 20, 70, 76, 69, 75, 68, 74, 67, 73, 66, 72,
            ],
        ],
        lead: [60, 59, 70, 69],
    },
];
const OTHER_GROUPS: [u8; 36] = [
    8, 13, 15, 6, 3, 17, 10, 1, 7, 12, 14, 5, 2, 16, 9, 0, 6, 11, 13, 4, 1, 15, 17, 8, 5, 10, 12,
    3, 0, 14, 16, 7, 4, 9, 11, 2,
];

/// The byte of a column, the bit in it and the lead of one colour's nozzle.
fn nozzle(ink: usize, nozzle: usize) -> (usize, u8, usize) {
    let wiring = &WIRING[ink];
    let bit = usize::from(wiring.groups[nozzle % 36]) * 120
        + usize::from(wiring.slots[nozzle % 4 / 2][(nozzle + 16) / 36]);
    (
        COLUMN_START.len() + bit / 8,
        0x80 >> (bit % 8),
        wiring.lead[nozzle % 4],
    )
}

/// What the module lies over: each has its test papers in another place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrintSupport {
    Baseplate,
    Riser,
}
impl PrintSupport {
    /// Where the head is over the test papers, in its own coordinates.
    pub fn test_papers_mm(self) -> [f64; 2] {
        match self {
            Self::Baseplate => [318., 218.],
            Self::Riser => [318., 236.],
        }
    }
    fn cover_mm(self) -> [f64; 2] {
        match self {
            Self::Baseplate => [319., 280.],
            Self::Riser => [319., 298.],
        }
    }
}

/// The module's two calibration points in the machine: X, Y and Z of each.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct InkCalibration {
    pub points_um: [[i32; 3]; 2],
}
impl InkCalibration {
    /// From the machine's two replies; one that can't be read counts as zero.
    pub fn from_values(one: Option<&str>, two: Option<&str>) -> Self {
        let point = |value: Option<&str>| {
            crate::foil::studio_xyz(value.unwrap_or("")).map(|mm| (mm * 1000.).round() as i32)
        };
        Self {
            points_um: [point(one), point(two)],
        }
    }
    /// From the head's coordinates to the bed's, for material at `distance_mm`.
    /// `None` when the stored points make no sense.
    pub fn offset_mm(&self, distance_mm: f64) -> Option<[f64; 2]> {
        let [low, high] = (self.points_um).map(|point| point.map(|um| f64::from(um) / 1000.));
        let span = high[2] - low[2];
        let mut offset = [0.; 2];
        if span != 0. {
            let part = (distance_mm - low[2]) / span;
            for (axis, value) in offset.iter_mut().enumerate() {
                *value = crate::foil::round3(low[axis] + (high[axis] - low[axis]) * part);
            }
        }
        // A machine whose module was never calibrated works with these.
        for (value, usual) in offset.iter_mut().zip([36., -7.]) {
            if *value == 0. {
                *value = usual;
            }
        }
        // The range the machine's own calibration can store.
        ((33. ..=39.).contains(&offset[0]) && (-10. ..=-4.).contains(&offset[1])).then_some(offset)
    }
}

/// What the module needs to know of the machine for one print.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InkjetSetup {
    pub support: PrintSupport,
    pub calibration: InkCalibration,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrintError {
    #[error("Nothing on this layer leaves ink. White isn't printed: there is no white ink.")]
    Blank,
    #[error(
        "The picture is outside the print area, which goes from 4 to 300 mm across and from 13 to 299 mm down. Move it or make it smaller."
    )]
    OutsideArea,
    #[error("Check the Intensity and Passes of the print layer.")]
    Settings,
    #[error("Measure the Distance to the material first.")]
    NoDistance,
    #[error("The material is too far below the inkjet module: it reaches 24 mm at most.")]
    TooFar,
    #[error(
        "The material is less than 4 mm below the inkjet module, so the head has no room to rise between two lines. Use thinner material or lower the support."
    )]
    TooNear,
    #[error(
        "The inkjet calibration read from the machine makes no sense, so nothing was prepared. Calibrate the inkjet module, then connect again."
    )]
    Calibration,
    #[error("The print is too large to prepare.")]
    TooLarge,
    #[error("The picture could not be drawn: {0}")]
    Artwork(String),
    #[error("The print file could not be written.")]
    Archive,
}
impl From<DocumentError> for PrintError {
    fn from(error: DocumentError) -> Self {
        Self::Artwork(error.to_string())
    }
}
impl From<zip::result::ZipError> for PrintError {
    fn from(_: zip::result::ZipError) -> Self {
        Self::Archive
    }
}

/// A print ready for the machine.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedPrint {
    /// Names its dot files by their content, so it also identifies the picture.
    pub program: String,
    /// The program and its dot files.
    pub archive: Vec<u8>,
    pub bands: usize,
    /// How far the head prints, over every pass.
    pub printed_mm: f64,
}

/// Ink for full tones at each Intensity, in hundredths of the dots there is
/// room for: magenta and yellow of red, cyan and yellow of green, cyan and
/// magenta of blue, then the three of black. Measured on flat squares.
const MIXED: [[u8; 9]; 10] = [
    [10, 5, 10, 13, 11, 10, 12, 12, 5],
    [20, 13, 20, 26, 21, 19, 24, 23, 11],
    [30, 20, 30, 38, 32, 28, 35, 34, 17],
    [40, 28, 40, 52, 44, 39, 47, 44, 24],
    [50, 37, 50, 65, 55, 51, 57, 54, 32],
    [61, 46, 60, 79, 67, 62, 69, 65, 39],
    [71, 52, 70, 92, 79, 74, 74, 68, 75],
    [86, 81, 80, 100, 97, 97, 88, 83, 89],
    [100, 100, 90, 100, 100, 100, 100, 100, 100],
    [100, 100, 100, 100, 100, 100, 100, 100, 100],
];
/// How much further from grey the colours are printed.
const SATURATION: f32 = 1.1;

/// Turns colours into amounts of cyan, magenta and yellow, 0 to 1.
pub struct Separation {
    single: f32,
    /// By the ink that is missing: red has no cyan, and so on.
    double: [[f32; 3]; 3],
    black: [f32; 3],
}
impl Separation {
    pub fn new(settings: InkSettings) -> Result<Self, PrintError> {
        settings.validate().map_err(|_| PrintError::Settings)?;
        let row = MIXED[usize::from(settings.intensity_percent / 10) - 1];
        let [rm, ry, gc, gy, bc, bm, kc, km, ky] = row.map(|ink| f32::from(ink) / 100.);
        Ok(Self {
            single: f32::from(settings.intensity_percent) / 100.,
            double: [[0., rm, ry], [gc, 0., gy], [bc, bm, 0.]],
            black: [kc, km, ky],
        })
    }
    /// The inks of one pixel with straight alpha, laid on white paper.
    pub fn inks(&self, [r, g, b, a]: [u8; 4]) -> [f32; 3] {
        if a == 0 {
            return [0.; 3];
        }
        let alpha = f32::from(a) / 255.;
        let rgb = [r, g, b].map(|v| 1. - alpha * (1. - f32::from(v) / 255.));
        let grey =
            (rgb.iter().copied().fold(0., f32::max) + rgb.iter().copied().fold(1., f32::min)) / 2.;
        let tones = rgb.map(|v| (1. - grey - (v - grey) * SATURATION).clamp(0., 1.));
        // The colour is that much black, that much of two inks together and
        // that much of one alone.
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| tones[*b].total_cmp(&tones[*a]));
        let [most, middle, least] = order;
        let mut inks = self.black.map(|ink| ink * tones[least]);
        let two = tones[middle] - tones[least];
        for (ink, full) in inks.iter_mut().zip(self.double[least]) {
            *ink += full * two;
        }
        inks[most] += self.single * (tones[most] - tones[middle]);
        inks.map(|ink| ink.min(1.))
    }
}

/// Spreads each colour's dots by error diffusion, row after row. A pixel
/// without ink never gets a dot and passes nothing on.
struct Dots {
    /// What each colour owes this row and the next, with room at both ends.
    owed: [[Vec<f32>; 2]; 3],
    row: u32,
}
impl Dots {
    fn new(width: usize) -> Self {
        Self {
            owed: std::array::from_fn(|_| [vec![0.; width + 2], vec![0.; width + 2]]),
            row: 0,
        }
    }
    /// Sets bit 0, 1 or 2 of each pixel of `out` where that ink falls.
    fn row(&mut self, inks: &[[f32; 3]], out: &mut [u8]) {
        out.fill(0);
        let width = inks.len();
        let back = self.row % 2 == 1;
        for (ink, [now, next]) in self.owed.iter_mut().enumerate() {
            let mut carried = 0.;
            for step in 0..width {
                let x = if back { width - 1 - step } else { step };
                let amount = inks[x][ink];
                if amount <= 0. {
                    carried = 0.;
                    continue;
                }
                if amount >= 1. {
                    out[x] |= 1 << ink;
                    carried = 0.;
                    continue;
                }
                let wanted = amount + now[x + 1] + carried;
                // A little noise keeps even tones free of patterns.
                let limit = 0.5 + (noise(x as u32, self.row, ink as u32) - 0.5) * 0.3;
                let dot = wanted >= limit;
                out[x] |= u8::from(dot) << ink;
                let error = (wanted - f32::from(u8::from(dot))) / 16.;
                let (ahead, behind) = if back { (x, x + 2) } else { (x + 2, x) };
                carried = error * 7.;
                next[behind] += error * 3.;
                next[x + 1] += error * 5.;
                next[ahead] += error;
            }
            std::mem::swap(now, next);
            next.fill(0.);
        }
        self.row += 1;
    }
}
fn noise(x: u32, y: u32, ink: u32) -> f32 {
    let mut n = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(y.wrapping_mul(0x85EB_CA77))
        .wrapping_add(ink.wrapping_mul(0xC2B2_AE3D));
    n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
    n = (n ^ (n >> 12)).wrapping_mul(0x297A_2D39);
    ((n ^ (n >> 15)) >> 8) as f32 / (1 << 24) as f32
}

/// The bands of a page, filled from its top row down. Band 0 is the lowest.
struct Bands {
    width: usize,
    height: usize,
    open: std::collections::BTreeMap<usize, Vec<u8>>,
    /// Each finished band, packed, with the digest of its content.
    done: std::collections::BTreeMap<usize, (Vec<u8>, [u8; 32])>,
    packed: usize,
    /// Byte, bit and lead of every nozzle of the three colours.
    nozzles: Vec<[(usize, u8, usize); 3]>,
    empty: bool,
}
impl Bands {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            open: Default::default(),
            done: Default::default(),
            packed: 0,
            nozzles: (0..NOZZLES)
                .map(|n| std::array::from_fn(|ink| nozzle(ink, n)))
                .collect(),
            empty: true,
        }
    }
    fn count(&self) -> usize {
        (NOZZLES - 1 + self.height) / BAND_ROWS
    }
    fn blank(&self) -> Vec<u8> {
        let mut band = Vec::with_capacity(HEADER.len() + (self.width + EXTRA_COLUMNS) * 272);
        band.extend_from_slice(&HEADER);
        for _ in 0..self.width + EXTRA_COLUMNS {
            band.extend_from_slice(&COLUMN_START);
            band.resize(band.len() + COLUMN_BYTES - COLUMN_START.len(), 0);
        }
        band
    }
    /// Give each dot of a row to one of the four nozzles that cross it. A
    /// nozzle gets every fourth column, so it never fires twice in a row.
    fn row(&mut self, row: usize, dots: &[u8]) -> Result<(), PrintError> {
        for band in 0..self.count() {
            let Some(nozzle) = (row + BAND_ROWS * (band + 1)).checked_sub(self.height) else {
                continue;
            };
            if nozzle >= NOZZLES {
                break;
            }
            if !self.open.contains_key(&band) {
                let blank = self.blank();
                self.open.insert(band, blank);
            }
            let bytes = self.open.get_mut(&band).ok_or(PrintError::Archive)?;
            let shift = (noise((nozzle % BAND_ROWS) as u32, 7, 3) * 4.) as usize;
            let first = (nozzle / BAND_ROWS + shift) % 4;
            for x in (first..self.width).step_by(4) {
                let inks = dots[x];
                if inks == 0 {
                    continue;
                }
                self.empty = false;
                for (ink, (byte, bit, lead)) in self.nozzles[nozzle].into_iter().enumerate() {
                    if inks & (1 << ink) != 0 {
                        // Columns are written from the right edge of the page.
                        let column = self.width - 1 - x + lead;
                        bytes[HEADER.len() + column * COLUMN_BYTES + byte] |= bit;
                    }
                }
            }
            if nozzle == NOZZLES - 1 || row + 1 == self.height {
                self.close(band)?;
            }
        }
        Ok(())
    }
    fn close(&mut self, band: usize) -> Result<(), PrintError> {
        let bytes = self.open.remove(&band).ok_or(PrintError::Archive)?;
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file("band", options()?)?;
        (writer.write_all(&bytes)).map_err(|_| PrintError::Archive)?;
        let packed = writer.finish()?.into_inner();
        self.packed += packed.len();
        if self.packed > MAX_ARCHIVE_BYTES {
            return Err(PrintError::TooLarge);
        }
        self.done
            .insert(band, (packed, Sha256::digest(&bytes).into()));
        Ok(())
    }
}

/// Fixed, so the same print always makes the same bytes.
fn options() -> Result<SimpleFileOptions, PrintError> {
    let timestamp =
        DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).map_err(|_| PrintError::Archive)?;
    Ok(SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(4))
        .last_modified_time(timestamp)
        .unix_permissions(0o644)
        .system(zip::System::Unix))
}

/// The print of `layers`, which share their settings: one picture.
pub(crate) fn prepare_print_job(
    document: &Document,
    layers: &[u8],
    context: &PlanarJobContext,
) -> Result<PreparedPlanarJob, PlanarJobError> {
    // The page ends at the bed, so what goes past it would be cut off unseen.
    for shape in document.output_shapes(OutputScope::PRIMARY) {
        let masked = (document.clip_masks.iter())
            .any(|clip| clip.mask == shape.id() || clip.members.contains(&shape.id()));
        let (x, y, w, h) = shape.bounds();
        let spare = 0.05;
        if !masked
            && (x < PRINT_AREA_MM[0] - spare
                || y < PRINT_AREA_MM[1] - spare
                || x + w > PRINT_AREA_MM[2] + spare
                || y + h > PRINT_AREA_MM[3] + spare)
        {
            return Err(PrintError::OutsideArea.into());
        }
    }
    let page = (document.print_page(layers, PRINT_DPI_X, PRINT_DPI_Y))
        .map_err(PrintError::from)?
        .ok_or(PrintError::Blank)?;
    let first = layers.first().ok_or(PlanarJobError::EmptyDocument)?;
    // A preview without a machine takes the plain support, uncalibrated.
    let setup = context.profile.inkjet().unwrap_or(InkjetSetup {
        support: PrintSupport::Baseplate,
        calibration: InkCalibration::default(),
    });
    let print = prepare_print(
        &page,
        document.layer_ink(*first),
        setup,
        context.manual_distance_mm,
    )?;
    let mut context = *context;
    context.profile = context.profile.with_inkjet(setup)?;
    let mut job = crate::foil::accessory_job(
        document,
        &context,
        print.program.clone(),
        Vec::new(),
        print.printed_mm,
    );
    job.print = Some(std::sync::Arc::new(print));
    Ok(job)
}

/// What a print is likely to look like, in place on the bed.
#[derive(Clone, Debug, PartialEq)]
pub struct InkPreview {
    pub bounds_mm: [f64; 4],
    pub width: u32,
    pub height: u32,
    /// Straight alpha; clear where no ink falls.
    pub rgba: Vec<u8>,
}

/// The longest side of a preview, in pixels.
const PREVIEW_PIXELS: f64 = 1600.;
/// White paper fully covered by no ink, by each ink and by their mixes, as
/// common dye inks look. The paper and the light change them.
const COVERED: [[f32; 3]; 8] = [
    [1., 1., 1.],
    [0., 0.62, 0.87],
    [0.85, 0.05, 0.50],
    [0.20, 0.20, 0.53],
    [1., 0.92, 0.05],
    [0., 0.60, 0.32],
    [0.86, 0.14, 0.15],
    [0.20, 0.18, 0.18],
];

/// The likely colour of `inks` spread over white paper. A drop wets more than
/// its own pixel, and each pass adds to the one before.
fn paper_colour(inks: [f32; 3], passes: u8) -> [f32; 3] {
    let covered = inks.map(|ink| 1. - (1. - ink).powi(2 * i32::from(passes)));
    let mut colour = [0.; 3];
    for (which, paint) in COVERED.iter().enumerate() {
        let share: f32 = (covered.iter().enumerate())
            .map(|(ink, part)| {
                if which & (1 << ink) != 0 {
                    *part
                } else {
                    1. - part
                }
            })
            .product();
        for (sum, part) in colour.iter_mut().zip(paint) {
            *sum += share * part;
        }
    }
    colour
}

/// The print of `layers` as it should look, or `None` when it is blank.
pub fn preview(document: &Document, layers: &[u8]) -> Result<Option<InkPreview>, PrintError> {
    let coarse = 25.4;
    let Some(page) = document.print_page(layers, coarse, coarse)? else {
        return Ok(None);
    };
    let longest = page.width_mm().max(page.height_mm()).max(1.);
    let dpi = (PREVIEW_PIXELS / longest * 25.4).clamp(10., 600.);
    let Some(page) = document.print_page(layers, dpi, dpi)? else {
        return Ok(None);
    };
    let settings =
        (layers.first()).map_or_else(InkSettings::default, |layer| document.layer_ink(*layer));
    let separation = Separation::new(settings)?;
    let mut rgba = page.rgba()?;
    let mut last = ([0u8; 4], [0u8; 4]);
    let mut blank = true;
    for pixel in rgba.as_chunks_mut::<4>().0 {
        if *pixel != last.0 {
            let inks = separation.inks(*pixel);
            let seen = if inks.iter().all(|ink| *ink <= 0.) {
                [255, 255, 255, 0]
            } else {
                let [r, g, b] =
                    paper_colour(inks, settings.passes).map(|v| (v * 255.).round() as u8);
                [r, g, b, 255]
            };
            last = (*pixel, seen);
        }
        *pixel = last.1;
        blank &= pixel[3] == 0;
    }
    Ok((!blank).then_some(InkPreview {
        bounds_mm: [page.x_mm, page.y_mm, page.width_mm(), page.height_mm()],
        width: page.width,
        height: page.height,
        rgba,
    }))
}

/// The middle of what these layers print, where the Distance is measured.
pub fn picture_centre(document: &Document, layers: &[u8]) -> Result<[f64; 2], PrintError> {
    let page = (document.print_page(layers, 25.4, 25.4))?.ok_or(PrintError::Blank)?;
    Ok([
        page.x_mm + page.width_mm() / 2.,
        page.y_mm + page.height_mm() / 2.,
    ])
}

/// Print one page: a single program, and one dot file for each band.
pub fn prepare_print(
    page: &PrintPage,
    settings: InkSettings,
    setup: InkjetSetup,
    distance_mm: Option<f64>,
) -> Result<PreparedPrint, PrintError> {
    let separation = Separation::new(settings)?;
    let distance = distance_mm.ok_or(PrintError::NoDistance)?;
    if !distance.is_finite() || distance > MAX_DISTANCE_MM {
        return Err(PrintError::TooFar);
    }
    if distance < MIN_DISTANCE_MM {
        return Err(PrintError::TooNear);
    }
    let offset = (setup.calibration.offset_mm(distance)).ok_or(PrintError::Calibration)?;
    let (right, bottom) = (page.x_mm + page.width_mm(), page.y_mm + page.height_mm());
    // A page starts and ends on whole dots, so allow for less than one.
    let spare = 0.05;
    if page.x_mm < PRINT_AREA_MM[0] - spare
        || page.y_mm < PRINT_AREA_MM[1] - spare
        || right > PRINT_AREA_MM[2] + spare
        || bottom > PRINT_AREA_MM[3] + spare
    {
        return Err(PrintError::OutsideArea);
    }
    let (width, height) = (page.width as usize, page.height as usize);
    let mut bands = Bands::new(width, height);
    let mut spread = Dots::new(width);
    let (mut inks, mut dots) = (vec![[0.; 3]; width], vec![0u8; width]);
    // Neighbours are often the same colour.
    let mut last = ([0u8; 4], [0f32; 3]);
    for band in page.bands() {
        let band = band?;
        let rows = band.rgba.chunks_exact(width * 4);
        for (row, pixels) in (band.top as usize..).zip(rows) {
            for (ink, pixel) in inks.iter_mut().zip(pixels.as_chunks::<4>().0) {
                if *pixel != last.0 {
                    last = (*pixel, separation.inks(*pixel));
                }
                *ink = last.1;
            }
            spread.row(&inks, &mut dots);
            bands.row(row, &dots)?;
        }
    }
    if bands.empty {
        return Err(PrintError::Blank);
    }
    let mut digest = Sha256::new();
    for (_, content) in bands.done.values() {
        digest.update(content);
    }
    let name = uuid(&digest.finalize().into());
    let route = Route {
        from: [page.x_mm - offset[0], bottom - BAND_STEP_MM - offset[1]],
        across: f64::from(page.width) / COLUMNS_PER_MM + RUN_OUT_MM,
        offset,
        distance,
    };
    let count = bands.done.len();
    let program = program(&name, count, &route, settings.passes, setup.support);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (band, (packed, _)) in &bands.done {
        let mut one = ZipArchive::new(Cursor::new(packed.as_slice()))?;
        writer.raw_copy_file_rename(one.by_index_raw(0)?, format!("{name}_{band}.mbd"))?;
    }
    writer.start_file(PROGRAM_FILENAME, options()?)?;
    (writer.write_all(program.as_bytes())).map_err(|_| PrintError::Archive)?;
    Ok(PreparedPrint {
        archive: writer.finish()?.into_inner(),
        bands: count,
        printed_mm: route.across * (count * usize::from(settings.passes)) as f64,
        program,
    })
}

fn uuid(digest: &[u8; 32]) -> String {
    let hex = digest[..16].iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    parts.join("-")
}

/// Where the head goes for each band.
struct Route {
    /// The left end of the lowest band, in the head's own coordinates.
    from: [f64; 2],
    across: f64,
    offset: [f64; 2],
    distance: f64,
}

fn program(name: &str, bands: usize, route: &Route, passes: u8, support: PrintSupport) -> String {
    let Route {
        from: [x, y],
        across,
        offset,
        distance,
    } = *route;
    let [papers_x, papers_y] = support.test_papers_mm();
    let decimal = lasercraft_model::score::plain_decimal;
    let mut text = format!(
        "{}\n# M1 LITE INK_JET START\n# blockConfig={{\"offset\":{{\"x\":{},\"y\":{}}},\"useOffset\":true}}\n\
         M313 S1\nM204 V0\n\n\
         M450 S7\nG0 F24000\nG0X{papers_x:.3}Y{papers_y:.3}F14400\nG0Z22.000F8400\n\
         M450 S1\nM450 S9T2\nG0Z0.000F8400\n\n#start\n",
        crate::job::GENERAL_HEAD,
        decimal(offset[0]),
        decimal(offset[1]),
    );
    let (down, up) = (distance - 1., distance - 4.);
    let end = x + across;
    for band in 0..bands {
        let y = y - BAND_STEP_MM * band as f64;
        let _ = write!(text, "\n#num:{band}\nM450 S7\nM450 S3 D{name}_{band}.mbd\n");
        for pass in 1..=passes {
            let _ = write!(
                text,
                "G0X{x:.3}Y{y:.3}F14400\nG0Z{down:.3}F8400\nM450 S5\n\
                 G0X{end:.3}Y{y:.3}F14400\nG0Z{up:.3}F8400\n#---------{pass}---------\n"
            );
        }
    }
    text.push_str("\n#end\nM450 S6\n\n# motion_end\n# M1 LITE INK_JET END\nM313 S0\n\n");
    if distance > COVER_DISTANCE_MM {
        let [cover_x, cover_y] = support.cover_mm();
        let fetch = format!("G90\nG0 Z0\nG0 X{cover_x}Y{cover_y}\nG0 Z15\n");
        text.push_str(&crate::job::GENERAL_TAIL.replacen("G90\n", &fetch, 1));
    } else {
        text.push_str(crate::job::GENERAL_TAIL);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft_model::material_context::VectorAssignment;
    use lasercraft_model::model::Document;
    use lasercraft_model::print_style::{PrintColour, PrintPaint, PrintStyle};
    use std::io::Read;

    const SETUP: InkjetSetup = InkjetSetup {
        support: PrintSupport::Baseplate,
        calibration: InkCalibration {
            points_um: [[35_500, -6_500, 2_000], [36_500, -7_500, 22_000]],
        },
    };

    /// Squares of these colours side by side, from `x`, `y`.
    fn page_at(x: f64, y: f64, side: f64, colours: &[u32]) -> PrintPage {
        let mut document = Document::default();
        for (at, colour) in colours.iter().enumerate() {
            let id = at as u64 + 1;
            document.shapes.push(
                serde_json::from_value(serde_json::json!({
                    "kind":"rectangle","id":id,"x":x + side * at as f64,"y":y,"width":side,"height":side
                }))
                .unwrap(),
            );
            document
                .processing_settings
                .push(VectorAssignment::defaults(id));
            let style = PrintStyle {
                shape_id: id,
                layer: None,
                paint: Some(PrintPaint {
                    fill: Some(PrintColour::new(*colour)),
                    line: None,
                    line_width_mm: 0.3,
                }),
            };
            document.set_print_style(&[id], Some(style));
        }
        (document.print_page(&[1], PRINT_DPI_X, PRINT_DPI_Y))
            .unwrap()
            .unwrap()
    }
    fn page(colours: &[u32]) -> PrintPage {
        page_at(100., 100., 10., colours)
    }
    fn settings(intensity_percent: u8, passes: u8) -> InkSettings {
        InkSettings {
            intensity_percent,
            passes,
        }
    }
    fn print(page: &PrintPage, settings: InkSettings) -> PreparedPrint {
        prepare_print(page, settings, SETUP, Some(10.)).unwrap()
    }
    /// How often each pixel of the page gets each ink, from the dot files.
    fn dots(page: &PrintPage, print: &PreparedPrint) -> Vec<[u8; 3]> {
        let (width, height) = (page.width as usize, page.height as usize);
        let mut found = vec![[0; 3]; width * height];
        let mut zip = ZipArchive::new(Cursor::new(&print.archive)).unwrap();
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            let Some(band) = name.strip_suffix(".mbd") else {
                continue;
            };
            let band: usize = band.rsplit('_').next().unwrap().parse().unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            let columns = bytes.strip_prefix(&HEADER).unwrap();
            assert_eq!(columns.len(), (width + EXTRA_COLUMNS) * COLUMN_BYTES);
            for n in 0..NOZZLES {
                for (ink, wired) in [0, 1, 2].map(|ink| nozzle(ink, n)).into_iter().enumerate() {
                    let (byte, bit, lead) = wired;
                    let mut before = None;
                    for (at, column) in columns.chunks(COLUMN_BYTES).enumerate() {
                        if column[byte] & bit == 0 {
                            continue;
                        }
                        assert!(before.is_none_or(|before| at - before >= 4));
                        before = Some(at);
                        let x = width - 1 - (at - lead);
                        let row = n + height - BAND_ROWS * (band + 1);
                        found[row * width + x][ink] += 1;
                    }
                }
            }
        }
        found
    }
    /// The share of pixels with each ink over the middle of square `at`.
    fn share(page: &PrintPage, dots: &[[u8; 3]], at: usize) -> [f64; 3] {
        let (left, side) = (at as f64 * 10., PRINT_DPI_X / 25.4);
        let columns = ((left + 1.) * side) as usize..((left + 9.) * side) as usize;
        let rows = 40..page.height as usize - 40;
        let count = (columns.len() * rows.len()) as f64;
        let mut sum = [0.; 3];
        for row in rows {
            for x in columns.clone() {
                for (sum, dot) in sum.iter_mut().zip(dots[row * page.width as usize + x]) {
                    *sum += f64::from(dot);
                }
            }
        }
        sum.map(|sum| sum / count)
    }

    #[test]
    fn a_preview_shows_the_printed_colours_and_leaves_white_clear() {
        let white = paper_colour([0.; 3], 1);
        assert_eq!(white, [1.; 3]);
        // More ink is never lighter.
        let grey = |ink: f32, passes| paper_colour([ink; 3], passes).iter().sum::<f32>();
        assert!(grey(0.6, 1) < grey(0.3, 1) && grey(0.3, 2) < grey(0.3, 1));
        let separation = Separation::new(settings(100, 1)).unwrap();
        let seen = |rgb: [u8; 3]| paper_colour(separation.inks([rgb[0], rgb[1], rgb[2], 255]), 1);
        let [r, g, b] = seen([255, 0, 0]);
        assert!(r > 0.7 && g < 0.3 && b < 0.3);
        let [r, g, b] = seen([0, 255, 255]);
        assert!(r < 0.1 && g > 0.5 && b > 0.7);
        // Black is a dark mix, not black ink.
        assert!(seen([0, 0, 0]).iter().all(|v| (0.1..0.3).contains(v)));
    }

    #[test]
    fn every_nozzle_has_a_bit_of_its_own() {
        let bits: std::collections::HashSet<_> = (0..3)
            .flat_map(|ink| (0..NOZZLES).map(move |n| nozzle(ink, n)))
            .map(|(byte, bit, _)| (byte, bit))
            .collect();
        assert_eq!(bits.len(), 3 * NOZZLES);
        assert!(bits.iter().all(|(byte, _)| *byte < COLUMN_BYTES));
    }

    #[test]
    fn flat_colours_get_the_ink_measured_on_the_reference() {
        // Cyan, magenta, yellow, black, red, green, blue.
        let page = page(&[
            0x00ffff, 0xff00ff, 0xffff00, 0, 0xff0000, 0x00ff00, 0x0000ff,
        ]);
        let print = print(&page, settings(60, 1));
        let dots = dots(&page, &print);
        for (at, wanted) in [
            [0.6, 0., 0.],
            [0., 0.6, 0.],
            [0., 0., 0.6],
            [0.69, 0.65, 0.39],
            [0., 0.61, 0.46],
            [0.6, 0., 0.79],
            [0.67, 0.62, 0.],
        ]
        .into_iter()
        .enumerate()
        {
            let found = share(&page, &dots, at);
            for (found, wanted) in found.into_iter().zip(wanted) {
                assert!((found - wanted).abs() < 0.01, "{at}: {found} for {wanted}");
            }
        }
        assert!(dots.iter().flatten().all(|times| *times <= 1));
    }

    #[test]
    fn a_ramp_takes_ink_in_step_with_its_tone() {
        let tones = [0xe0, 0xc0, 0xa0, 0x80, 0x60, 0x40, 0x20, 0];
        let page = page(&tones.map(|v| v << 16 | 0xffff));
        let print = print(&page, settings(100, 1));
        let dots = dots(&page, &print);
        let mut before = 0.;
        for (at, tone) in tones.into_iter().enumerate() {
            let [cyan, magenta, yellow] = share(&page, &dots, at);
            // Colours are printed a tenth further from grey than they are.
            let grey = f64::from(255 + tone) / 510.;
            let full = 1. - (grey + (f64::from(tone) / 255. - grey) * 1.1).max(0.);
            assert!((cyan - full).abs() < 0.01, "{tone}: {cyan} for {full}");
            assert!(cyan > before && magenta == 0. && yellow == 0.);
            before = cyan;
        }
        // Full ink covers every pixel once, with no gap between the bands. The
        // page's own edge is soft, so look inside it.
        let width = page.width as usize;
        let (rows, columns) = (2..page.height as usize - 2, width - 200..width - 5);
        for row in rows {
            assert!(
                columns.clone().all(|x| dots[row * width + x][0] == 1),
                "{row}"
            );
        }
    }

    #[test]
    fn white_and_transparent_places_stay_free_of_ink() {
        let separation = Separation::new(InkSettings::default()).unwrap();
        for clear in [[0, 0, 0, 0], [255, 255, 255, 255], [255, 255, 255, 90]] {
            assert_eq!(separation.inks(clear), [0.; 3]);
        }
        let half = separation.inks([0, 0, 0, 128]);
        let grey = separation.inks([127, 127, 127, 255]);
        assert!(half.iter().zip(grey).all(|(a, b)| (a - b).abs() < 1e-3));
        // Black beside white, so error diffusion has something to leak.
        let page = page(&[0x101010, 0xffffff, 0x101010]);
        let print = print(&page, settings(60, 1));
        let dots = dots(&page, &print);
        assert_eq!(share(&page, &dots, 1), [0.; 3]);
        let blank = page_at(100., 100., 10., &[0xffffff]);
        assert_eq!(
            prepare_print(&blank, settings(60, 1), SETUP, Some(10.)),
            Err(PrintError::Blank)
        );
    }

    fn body(print: &PreparedPrint) -> Vec<&str> {
        (print.program.lines())
            .filter(|line| !line.is_empty())
            .collect()
    }

    #[test]
    fn the_program_prints_line_by_line_from_the_bottom_up() {
        // 2 mm of black at 100, 100: five bands of 51 columns.
        let page = page_at(100., 100., 2., &[0]);
        let print = print(&page, settings(60, 2));
        let lines = body(&print);
        assert_eq!(
            lines[..20],
            [
                "# M1 LITE HEAD",
                "G0 F9600",
                "M4 S0",
                "M19 S1",
                "M18 S0",
                "G90",
                "G0 Z0",
                "# M1 LITE INK_JET START",
                "# blockConfig={\"offset\":{\"x\":35.9,\"y\":-6.9},\"useOffset\":true}",
                "M313 S1",
                "M204 V0",
                "M450 S7",
                "G0 F24000",
                "G0X318.000Y218.000F14400",
                "G0Z22.000F8400",
                "M450 S1",
                "M450 S9T2",
                "G0Z0.000F8400",
                "#start",
                "#num:0",
            ]
        );
        let bottom = page.y_mm + page.height_mm();
        let from = format!("G0X{:.3}Y{:.3}F14400", page.x_mm - 35.9, bottom + 3.285);
        let to = format!(
            "G0X{:.3}Y{:.3}F14400",
            page.x_mm - 35.9 + f64::from(page.width) / 25. + 4.,
            bottom + 3.285
        );
        let pass = [&*from, "G0Z9.000F8400", "M450 S5", &*to, "G0Z6.000F8400"];
        assert_eq!(lines[20], "M450 S7");
        assert!(lines[21].starts_with("M450 S3 D") && lines[21].ends_with("_0.mbd"));
        assert_eq!(lines[22..27], pass);
        assert_eq!(lines[27], "#---------1---------");
        assert_eq!(lines[28..33], pass);
        assert_eq!(lines[33], "#---------2---------");
        assert_eq!(lines[34], "#num:1");
        let next = format!("Y{:.3}F14400", bottom + 3.285 - 3.615);
        assert!(lines[37].ends_with(&next), "{}", lines[37]);
        assert_eq!(print.bands, (683 + page.height as usize) / 171);
        let end = lines.iter().position(|line| *line == "#end").unwrap();
        assert_eq!(
            lines[end..end + 7],
            [
                "#end",
                "M450 S6",
                "# motion_end",
                "# M1 LITE INK_JET END",
                "M313 S0",
                "# M1 LITE TAIL",
                "G90",
            ]
        );
    }

    #[test]
    fn a_far_material_ends_at_the_cover_of_its_support() {
        let page = page_at(100., 100., 2., &[0]);
        let tail = |support, distance| {
            let setup = InkjetSetup { support, ..SETUP };
            let print = prepare_print(&page, settings(60, 1), setup, Some(distance)).unwrap();
            let lines = body(&print).join("|");
            lines[lines.find("# M1 LITE TAIL").unwrap()..].to_owned()
        };
        let near = tail(PrintSupport::Baseplate, 12.);
        assert!(near.starts_with("# M1 LITE TAIL|G90|G0 S0|"), "{near}");
        let far = tail(PrintSupport::Baseplate, 12.1);
        assert!(
            far.starts_with("# M1 LITE TAIL|G90|G0 Z0|G0 X319Y280|G0 Z15|G0 S0|"),
            "{far}"
        );
        assert!(tail(PrintSupport::Riser, 20.).contains("|G0 X319Y298|G0 Z15|"));
    }

    #[test]
    fn the_same_picture_makes_the_same_print_and_another_one_another_name() {
        let page = page_at(100., 100., 2., &[0]);
        let first = print(&page, settings(60, 1));
        assert_eq!(first, print(&page, settings(60, 1)));
        let other = print(&page_at(100., 100., 2., &[1 << 20]), settings(60, 1));
        assert_ne!(first.program, other.program);
    }

    #[test]
    fn a_print_the_head_cannot_reach_is_refused() {
        let page = page_at(100., 100., 2., &[0]);
        let refused =
            |setup, distance| prepare_print(&page, settings(60, 1), setup, distance).unwrap_err();
        assert_eq!(refused(SETUP, None), PrintError::NoDistance);
        for far in [24.1, f64::NAN, f64::INFINITY] {
            assert_eq!(refused(SETUP, Some(far)), PrintError::TooFar);
        }
        assert_eq!(refused(SETUP, Some(3.9)), PrintError::TooNear);
        // The page itself never goes past the bed, which ends at 300.
        for (x, y) in [(3., 100.), (100., 12.), (100., 298.)] {
            let outside = page_at(x, y, 2., &[0]);
            assert_eq!(
                prepare_print(&outside, settings(60, 1), SETUP, Some(10.)),
                Err(PrintError::OutsideArea),
                "{x} {y}"
            );
        }
        for (x, y) in [(4., 13.), (298., 297.)] {
            print(&page_at(x, y, 2., &[0]), settings(60, 1));
        }
        assert_eq!(
            prepare_print(&page, settings(65, 1), SETUP, Some(10.)),
            Err(PrintError::Settings)
        );
        let odd = InkjetSetup {
            calibration: InkCalibration {
                points_um: [[36_000, -7_000, 2_000], [20_000, -7_000, 22_000]],
            },
            ..SETUP
        };
        assert_eq!(refused(odd, Some(10.)), PrintError::Calibration);
    }

    #[test]
    fn the_offset_follows_the_height_and_falls_back_without_calibration() {
        assert_eq!(InkCalibration::default().offset_mm(10.), Some([36., -7.]));
        let [x, y] = SETUP.calibration.offset_mm(12.).unwrap();
        assert!((x - 36.).abs() < 1e-9 && (y + 7.).abs() < 1e-9);
    }
}
