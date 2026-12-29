//! Print jobs of the inkjet module, read independently of the application.
//!
//! A print task is a ZIP archive inside the job's archive: one program and one
//! dot file for each band the program plays. The layout of a dot file was
//! worked out from observed files: one 272-byte column for each 1/25 mm, and in
//! it one bit for each of 684 nozzles in cyan, magenta and yellow.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

pub(crate) const ARCHIVE: &str = "ink_print.zip";
const PROGRAM: &str = "print_gcode.txt";
/// Model limits, not limits of a real machine.
const MAX_PROGRAM_BYTES: u64 = 2 * 1024 * 1024;
const MAX_BAND_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

const HEADER: [u8; 16] = *b"MBrush\0\0\x01\x02\0\0\0\0\0\0";
const COLUMN_BYTES: usize = 272;
/// Every column starts with the number of 16-bit words after it.
const COLUMN_START: [u8; 2] = [0, 135];
const COLUMNS_PER_MM: f64 = 25.;
pub const NOZZLES: usize = 684;
/// 171 nozzles span one 3.615 mm step between bands.
pub const NOZZLE_PITCH_MM: f64 = 3.615 / 171.;

/// How one colour's nozzles are wired: 18 firing groups of 120 bits.
struct Wiring {
    groups: [u8; 36],
    /// First bit of each block of 36 nozzles, for its two rows of nozzles.
    slots: [[u8; 20]; 2],
    /// Column of the page's right edge for nozzle 0, 1, 2 and 3 of every four.
    lead: [i32; 4],
}
const CYAN: Wiring = Wiring {
    groups: [
        6, 15, 13, 8, 1, 10, 17, 3, 5, 14, 12, 7, 0, 9, 16, 2, 4, 13, 11, 6, 8, 17, 15, 1, 3, 12,
        10, 5, 7, 16, 14, 0, 2, 11, 9, 4,
    ],
    slots: [
        [
            42, 48, 41, 63, 40, 62, 55, 61, 54, 60, 110, 116, 109, 115, 108, 114, 107, 113, 106,
            112,
        ],
        [
            47, 53, 46, 52, 45, 51, 44, 50, 43, 49, 99, 105, 98, 104, 97, 119, 96, 118, 111, 117,
        ],
    ],
    lead: [10, 12, 0, 1],
};
const OTHER_GROUPS: [u8; 36] = [
    8, 13, 15, 6, 3, 17, 10, 1, 7, 12, 14, 5, 2, 16, 9, 0, 6, 11, 13, 4, 1, 15, 17, 8, 5, 10, 12,
    3, 0, 14, 16, 7, 4, 9, 11, 2,
];
const MAGENTA: Wiring = Wiring {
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
};
const YELLOW: Wiring = Wiring {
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
};

/// Which colour and nozzle each of the 2160 bits of a column fires.
fn nozzle_of_bit() -> Vec<Option<(u8, u16)>> {
    let mut bits = vec![None; 18 * 120];
    for (ink, wiring) in [CYAN, MAGENTA, YELLOW].iter().enumerate() {
        for nozzle in 0..NOZZLES {
            let group = usize::from(wiring.groups[nozzle % 36]);
            let slot = usize::from(wiring.slots[nozzle % 4 / 2][(nozzle + 16) / 36]);
            bits[group * 120 + slot] = Some((ink as u8, nozzle as u16));
        }
    }
    bits
}

/// One drop on the bed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    /// 0 cyan, 1 magenta, 2 yellow.
    pub ink: u8,
    pub x_mm: f64,
    pub y_mm: f64,
}

/// One pass of the head over a band.
#[derive(Clone, Debug, PartialEq)]
struct Pass {
    file: String,
    /// Where it starts, in the head's own coordinates.
    from: [f64; 2],
    to_x: f64,
}

/// An unpacked print task.
pub struct Print {
    pub program: String,
    bands: BTreeMap<String, Vec<u8>>,
    passes: Vec<Pass>,
    /// From the head's coordinates to the bed's.
    offset: [f64; 2],
}

impl std::fmt::Debug for Print {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Print of {} passes", self.passes.len())
    }
}

impl Print {
    /// The print task inside the archive of a whole job.
    pub fn from_job(raw: &[u8]) -> Result<Self, String> {
        let mut job = zip::ZipArchive::new(Cursor::new(raw)).map_err(|e| e.to_string())?;
        let mut inner = Vec::new();
        job.by_name(ARCHIVE)
            .map_err(|_| "missing print archive")?
            .take(MAX_TOTAL_BYTES)
            .read_to_end(&mut inner)
            .map_err(|_| "cannot read print archive")?;
        Self::read(&inner)
    }

    pub fn read(raw: &[u8]) -> Result<Self, String> {
        let mut archive =
            zip::ZipArchive::new(Cursor::new(raw)).map_err(|e| format!("print archive: {e}"))?;
        let mut program = None;
        let mut bands = BTreeMap::new();
        let mut total = 0;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.into_owned();
            let limit = if name == PROGRAM {
                MAX_PROGRAM_BYTES
            } else if name.ends_with(".mbd") && !name.contains(['/', '\\']) {
                MAX_BAND_BYTES
            } else {
                return Err("unknown file in the print archive".into());
            };
            let mut body = Vec::new();
            (&mut entry)
                .take(limit + 1)
                .read_to_end(&mut body)
                .map_err(|e| e.to_string())?;
            total += body.len() as u64;
            if body.len() as u64 > limit || total > MAX_TOTAL_BYTES {
                return Err("print archive exceeds the model limit".into());
            }
            if name == PROGRAM {
                program = Some(String::from_utf8(body).map_err(|_| "print program is not UTF-8")?);
            } else {
                check_band(&body)?;
                bands.insert(name, body);
            }
        }
        let program = program.ok_or("the print archive has no program")?;
        let (passes, offset) = passes(&program)?;
        for pass in &passes {
            let band = (bands.get(&pass.file)).ok_or("the program plays a band that is missing")?;
            // The head must run past the last column, or it is never printed.
            let columns = (band.len() - HEADER.len()) / COLUMN_BYTES;
            if (pass.to_x - pass.from[0]) * COLUMNS_PER_MM + 1e-6 < columns as f64 {
                return Err("a pass ends before its last column".into());
            }
        }
        if bands
            .keys()
            .any(|name| !passes.iter().any(|pass| pass.file == *name))
        {
            return Err("a band is never printed".into());
        }
        Ok(Self {
            program,
            bands,
            passes,
            offset,
        })
    }

    pub fn passes(&self) -> usize {
        self.passes.len()
    }

    /// Every drop, pass after pass, where it lands on the bed.
    pub fn dots(&self) -> Vec<Dot> {
        let wiring = nozzle_of_bit();
        let leads = [CYAN.lead, MAGENTA.lead, YELLOW.lead];
        let widest = 70;
        let mut dots = Vec::new();
        for pass in &self.passes {
            let columns = self.bands[&pass.file][HEADER.len()..]
                .as_chunks::<COLUMN_BYTES>()
                .0;
            let page = columns.len() as i32 - widest;
            for (at, column) in columns.iter().enumerate() {
                for (index, byte) in column[COLUMN_START.len()..].iter().enumerate() {
                    for bit in (0..8).filter(|bit| byte & (0x80 >> bit) != 0) {
                        let Some((ink, nozzle)) = wiring[index * 8 + bit] else {
                            continue;
                        };
                        // Columns run from the right edge of the page.
                        let lead = leads[usize::from(ink)][usize::from(nozzle % 4)];
                        let x = page - 1 - (at as i32 - lead);
                        dots.push(Dot {
                            ink,
                            x_mm: pass.from[0]
                                + self.offset[0]
                                + (f64::from(x) + 0.5) / COLUMNS_PER_MM,
                            y_mm: pass.from[1]
                                + self.offset[1]
                                + (f64::from(nozzle) + 0.5) * NOZZLE_PITCH_MM,
                        });
                    }
                }
            }
        }
        dots
    }
}

fn check_band(band: &[u8]) -> Result<(), String> {
    let columns = band
        .strip_prefix(&HEADER)
        .ok_or("a band does not start like a dot file")?;
    if columns.is_empty() || columns.len() % COLUMN_BYTES != 0 {
        return Err("a band has a broken column".into());
    }
    let wiring = nozzle_of_bit();
    for column in columns.as_chunks::<COLUMN_BYTES>().0 {
        let bits = column
            .strip_prefix(&COLUMN_START)
            .ok_or("a band has a column of another length")?;
        let unwired = bits.iter().enumerate().any(|(index, byte)| {
            (0..8).any(|bit| byte & (0x80 >> bit) != 0 && wiring[index * 8 + bit].is_none())
        });
        if unwired {
            return Err("a band fires a nozzle that does not exist".into());
        }
    }
    Ok(())
}

/// The words of one motion line, such as `G0X95.000Y162.385F14400`.
fn axis(line: &str, name: char) -> Option<f64> {
    let rest = &line[line.find(name)? + 1..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-')))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn passes(program: &str) -> Result<(Vec<Pass>, [f64; 2]), String> {
    let mut offset = None;
    let (mut xy, mut file, mut playing) = ([0.; 2], None, false);
    let mut passes: Vec<Pass> = Vec::new();
    for line in program.lines().map(str::trim) {
        if let Some(config) = line.strip_prefix("# blockConfig=") {
            let value: serde_json::Value =
                serde_json::from_str(config).map_err(|_| "invalid print blockConfig")?;
            offset = Some([
                value["offset"]["x"].as_f64().ok_or("missing print X")?,
                value["offset"]["y"].as_f64().ok_or("missing print Y")?,
            ]);
        } else if let Some(name) = line.strip_prefix("M450 S3 D") {
            file = Some(name.to_owned());
        } else if line == "M450 S5" {
            playing = true;
        } else if line.starts_with("G0") {
            let next = [
                axis(line, 'X').unwrap_or(xy[0]),
                axis(line, 'Y').unwrap_or(xy[1]),
            ];
            if playing {
                playing = false;
                if next[0] <= xy[0] || next[1] != xy[1] {
                    return Err("a print pass must run to the right along one line".into());
                }
                passes.push(Pass {
                    file: file.clone().ok_or("a pass has no band")?,
                    from: xy,
                    to_x: next[0],
                });
            }
            xy = next;
        }
    }
    if playing || passes.is_empty() {
        return Err("the program prints nothing".into());
    }
    Ok((passes, offset.ok_or("the program has no offset")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive(program: &str, bands: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(PROGRAM, options).unwrap();
        writer.write_all(program.as_bytes()).unwrap();
        for (name, band) in bands {
            writer.start_file(*name, options).unwrap();
            writer.write_all(band).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }
    fn band(columns: usize) -> Vec<u8> {
        let mut band = HEADER.to_vec();
        for _ in 0..columns {
            band.extend_from_slice(&COLUMN_START);
            band.extend_from_slice(&[0; COLUMN_BYTES - 2]);
        }
        band
    }
    const PROGRAM_TEXT: &str = "# blockConfig={\"offset\":{\"x\":36,\"y\":-7},\"useOffset\":true}\n\
        M450 S3 Da.mbd\nG0X64.000Y107.000F14400\nG0Z9.000F8400\nM450 S5\n\
        G0X72.000Y107.000F14400\nG0Z6.000F8400\n";

    /// The whole program of a job, with the way to the test papers and back.
    fn job(program: &str) -> Vec<u8> {
        let print = archive(program, &[("a.mbd", band(170))]);
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(ARCHIVE, options).unwrap();
        writer.write_all(&print).unwrap();
        writer.start_file("describe.json", options).unwrap();
        writer
            .write_all(br#"{"task_total":1,"task_list":["t_0"],"t_0":{"cycle_num":1,"tool_type":"Printer","file_name":"ink_print.zip"}}"#)
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn the_preview_prints_the_passes_and_only_travels_elsewhere() {
        let program = |far: &str| {
            format!(
                "# M1 LITE HEAD\nG90\nG0 Z0\n# M1 LITE INK_JET START\n{}M450 S6\n\
                 # motion_end\n# M1 LITE INK_JET END\nM313 S0\n# M1 LITE TAIL\nG90\nG0 Z0\n\
                 G0 X{far}Y280\nG0 Z15\nG0 F10000\nG0 X0 Y0\nM6\n",
                PROGRAM_TEXT.replacen(
                    "M450 S3",
                    "M313 S1\nM204 V0\nM450 S7\nG0 F24000\nG0X318.000Y218.000F14400\nG0Z22.000F8400\n\
                     M450 S1\nM450 S9T2\nG0Z0.000F8400\nM450 S7\nM450 S3",
                    1,
                )
            )
        };
        let preview = crate::toolpath::Preview::from_transfer(&job(&program("319"))).unwrap();
        let printed: Vec<_> = preview.segments.iter().filter(|s| s.laser).collect();
        assert_eq!(printed.len(), 1);
        assert_eq!(
            (printed[0].from, printed[0].to),
            ([100., 100.], [108., 100.])
        );
        let error = crate::toolpath::Preview::from_transfer(&job(&program("330"))).unwrap_err();
        assert!(error.contains("outside"), "{error}");
    }

    #[test]
    fn every_nozzle_has_its_own_bit() {
        let bits = nozzle_of_bit();
        assert_eq!(bits.iter().flatten().count(), 3 * NOZZLES);
    }

    #[test]
    fn a_dot_lands_where_its_nozzle_and_column_are() {
        // Nozzle 0 of cyan sits in group 6, slot 42; its page column 99, the
        // last one of a 4 mm page, is file column 10.
        let mut one = band(170);
        let bit = 6 * 120 + 42;
        one[16 + 10 * COLUMN_BYTES + 2 + bit / 8] |= 0x80 >> (bit % 8);
        let print = Print::read(&archive(PROGRAM_TEXT, &[("a.mbd", one)])).unwrap();
        let [dot] = print.dots()[..] else {
            panic!("one dot")
        };
        assert_eq!(dot.ink, 0);
        assert!((dot.x_mm - 103.98).abs() < 1e-9, "{dot:?}");
        assert!((dot.y_mm - 100.0106).abs() < 1e-3, "{dot:?}");
    }

    #[test]
    fn broken_print_archives_are_refused() {
        let read = |program: &str, bands: &[(&str, Vec<u8>)]| {
            Print::read(&archive(program, bands)).unwrap_err()
        };
        assert!(read(PROGRAM_TEXT, &[]).contains("missing"));
        assert!(read(PROGRAM_TEXT, &[("a.mbd", b"MBrush".to_vec())]).contains("start like"));
        let mut short = band(100);
        short.pop();
        assert!(read(PROGRAM_TEXT, &[("a.mbd", short)]).contains("broken column"));
        assert!(read(PROGRAM_TEXT, &[("a.mbd", band(300))]).contains("before its last"));
        let mut unwired = band(100);
        let bit = nozzle_of_bit().iter().position(Option::is_none).unwrap();
        unwired[18 + bit / 8] = 0x80 >> (bit % 8);
        assert!(read(PROGRAM_TEXT, &[("a.mbd", unwired)]).contains("does not exist"));
        let two = [("a.mbd", band(100)), ("b.mbd", band(100))];
        assert!(read(PROGRAM_TEXT, &two).contains("never printed"));
        assert!(read("G90\n", &[("a.mbd", band(100))]).contains("prints nothing"));
    }
}
