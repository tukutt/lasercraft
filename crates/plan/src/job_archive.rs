//! Offline task serialization: one program for each tool a step uses. Packaging
//! does not verify machine setup or device acceptance.
use crate::carriage_blade::CarriageBlade;
use serde::Serialize;
use std::io::{self, Seek, SeekFrom, Write};
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

pub const LASER_TASK_FILENAME: &str = "1-laser_gcode.txt";
/// The tool a task runs, as Studio names it in `describe.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskTool {
    Laser,
    HotPen,
    FineBlade,
    Pen,
    CuttingBlade,
    RotaryBlade,
    Printer,
}
/// What a job needs where the laser usually is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaserPlace {
    #[default]
    Laser,
    Blade(CarriageBlade),
    Inkjet,
}
impl LaserPlace {
    pub fn of(tool: lasercraft_model::tool::Tool) -> Self {
        match CarriageBlade::of(tool) {
            Some(blade) => Self::Blade(blade),
            None if tool.prints() => Self::Inkjet,
            None => Self::Laser,
        }
    }
    /// Of all the tools of one task.
    pub fn for_tools(tools: &[TaskTool]) -> Self {
        if tools.contains(&TaskTool::Printer) {
            return Self::Inkjet;
        }
        (tools.iter().find_map(|tool| tool.carriage_blade())).map_or(Self::Laser, Self::Blade)
    }
}
impl From<CarriageBlade> for TaskTool {
    fn from(blade: CarriageBlade) -> Self {
        match blade {
            CarriageBlade::Cutting => Self::CuttingBlade,
            CarriageBlade::Rotary => Self::RotaryBlade,
        }
    }
}
impl TaskTool {
    /// On the accessory side a job selects tool 7 for both pens, which their
    /// block markers tell apart, and tool 4 for the fine-point blade. A program
    /// uses one tool, so the first selection is enough; tasks can be very large.
    /// Tool 5 is either blade of the carriage: the bytes don't say which, so
    /// that is `None`.
    pub fn of(task: &[u8]) -> Option<Self> {
        let mut previous: &[u8] = b"";
        for line in task.split(|byte| *byte == b'\n') {
            match line {
                b"M4010 S7" if previous == b"# M1 LITE PEN START" => return Some(Self::Pen),
                b"M4010 S7" => return Some(Self::HotPen),
                b"M4010 S4" => return Some(Self::FineBlade),
                b"M4010 S5" => return None,
                b"M313 S1" => return Some(Self::Printer),
                _ if line.starts_with(b"M4010 ") => return Some(Self::Laser),
                _ => {}
            }
            previous = line;
        }
        Some(Self::Laser)
    }
    /// The carriage blade the task needs, if it is one.
    pub fn carriage_blade(self) -> Option<CarriageBlade> {
        match self {
            Self::CuttingBlade => Some(CarriageBlade::Cutting),
            Self::RotaryBlade => Some(CarriageBlade::Rotary),
            _ => None,
        }
    }
    /// Whether it is held beside the carriage rather than in its place.
    fn beside_carriage(self) -> bool {
        matches!(self, Self::HotPen | Self::FineBlade | Self::Pen)
    }
    /// Whether it cuts, and so works on a mat of known height.
    pub fn is_blade(self) -> bool {
        matches!(self, Self::FineBlade) || self.carriage_blade().is_some()
    }
    pub fn tool_type(self) -> &'static str {
        match self {
            Self::Laser => "Laser",
            Self::HotPen => "Hot_Pen",
            Self::FineBlade => "Knife_Drived",
            Self::Pen => "Brush",
            Self::CuttingBlade | Self::RotaryBlade => "Knife_Driving",
            Self::Printer => "Printer",
        }
    }
    /// Studio's entry name: `1-laser_gcode.txt`, or for the pen layer 1 and
    /// the tip's internal name, such as `1-regular-hot_pan_gcode.txt`.
    pub fn file_name(self, task: &[u8]) -> &'static str {
        match self {
            Self::Laser => LASER_TASK_FILENAME,
            Self::FineBlade => "1-passive_knife_gcode.txt",
            Self::Pen => "1-Office brush 1 black-brush_gcode.txt",
            Self::CuttingBlade => "1-active_cut_gcode.txt",
            Self::RotaryBlade => "1-active_disc_gcode.txt",
            Self::Printer => crate::inkjet::ARCHIVE_FILENAME,
            Self::HotPen => {
                let width = |w: &[u8]| {
                    let mut needle = b"\"lineWidth\":".to_vec();
                    needle.extend_from_slice(w);
                    needle.push(b'}');
                    task.windows(needle.len()).any(|window| window == needle)
                };
                if width(b"0.7") {
                    "1-bold-hot_pan_gcode.txt"
                } else if width(b"0.6") {
                    "1-medium-hot_pan_gcode.txt"
                } else {
                    "1-regular-hot_pan_gcode.txt"
                }
            }
        }
    }
}
/// The first line of every program. A step with two tools has two programs,
/// one after the other in its prepared bytes.
const PROGRAM_HEAD: &[u8] = b"# M1 LITE HEAD\n";
/// The programs in `task`, in the order they run.
fn programs(task: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut line = 0;
    while line < task.len() {
        if line > 0 && task[line..].starts_with(PROGRAM_HEAD) {
            starts.push(line);
        }
        line = match task[line..].iter().position(|byte| *byte == b'\n') {
            Some(end) => line + end + 1,
            None => task.len(),
        };
    }
    let mut programs = Vec::with_capacity(starts.len() + 1);
    let mut from = 0;
    for start in starts.into_iter().chain([task.len()]) {
        programs.push(&task[from..start]);
        from = start;
    }
    programs
}
/// The most programs in one task: one for each side of the head.
const MAX_PROGRAMS: usize = 2;
pub const DESCRIPTION_FILENAME: &str = "describe.json";
/// Local resource policy, not a machine storage limit.
pub const MAX_LASER_TASK_BYTES: usize = crate::job::MAX_PLANAR_JOB_BYTES;
/// Includes conservative space for deflate expansion and ZIP records.
pub const MAX_ARCHIVE_BYTES: usize = MAX_LASER_TASK_BYTES + 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaserTaskEntry {
    pub cycle_num: u32,
    pub tool_type: &'static str,
    pub file_name: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaserTaskDescription {
    pub task_total: u32,
    pub task_list: Vec<&'static str>,
    pub t_0: LaserTaskEntry,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_1: Option<LaserTaskEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedTaskArchive {
    pub zip_bytes: Vec<u8>,
    pub description: LaserTaskDescription,
    /// The tools it needs, in the order they work.
    pub tools: Vec<TaskTool>,
    /// Whether a blade's heights were made for the electrostatic mat.
    pub electrostatic_mat: bool,
    /// The support a print was made for.
    pub print_support: Option<crate::inkjet::PrintSupport>,
    pub machine_sequence_verified: bool,
    pub device_acceptance_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskArchiveError {
    #[error("laser task is empty")]
    EmptyTask,
    #[error("the task does not say which blade it needs")]
    UnknownTool,
    #[error("the task needs tools that are not fitted together")]
    ToolChange,
    #[error("the print of the task is missing or not its own")]
    MissingPrint,
    #[error("laser task has {size} bytes; local limit is {maximum}")]
    TaskTooLarge { size: usize, maximum: usize },
    #[error("archive exceeds the local output limit")]
    ArchiveTooLarge,
    #[error("task description serialization failed")]
    Serialization,
    #[error("archive construction failed")]
    ArchiveConstruction,
}

/// Preserve prepared task bytes without generating machine instructions; each
/// program's tool names its entry.
/// The fixed timestamp/permissions are a local deterministic policy, not Studio metadata parity.
pub fn build_single_task_archive(task: &[u8]) -> Result<PreparedTaskArchive, TaskArchiveError> {
    build_task_archive(task, None)
}

/// The archive of a print, which holds its own archive instead of the program.
pub fn build_print_archive(
    print: &crate::inkjet::PreparedPrint,
    support: crate::inkjet::PrintSupport,
) -> Result<PreparedTaskArchive, TaskArchiveError> {
    let mut archive = build_archive(print.program.as_bytes(), None, Some(&print.archive))?;
    archive.print_support = Some(support);
    Ok(archive)
}

/// The same for a job that may use a blade in the carriage: both blades make
/// the same kind of task, so `blade` names it.
pub fn build_task_archive(
    task: &[u8],
    blade: Option<CarriageBlade>,
) -> Result<PreparedTaskArchive, TaskArchiveError> {
    build_archive(task, blade, None)
}

fn build_archive(
    task: &[u8],
    blade: Option<CarriageBlade>,
    print: Option<&[u8]>,
) -> Result<PreparedTaskArchive, TaskArchiveError> {
    if task.is_empty() {
        return Err(TaskArchiveError::EmptyTask);
    }
    if task.len() > MAX_LASER_TASK_BYTES {
        return Err(TaskArchiveError::TaskTooLarge {
            size: task.len(),
            maximum: MAX_LASER_TASK_BYTES,
        });
    }
    let programs = programs(task);
    if programs.len() > MAX_PROGRAMS {
        return Err(TaskArchiveError::ToolChange);
    }
    let mut unused_blade = blade;
    let tools = (programs.iter())
        .map(|program| match TaskTool::of(program) {
            Some(tool) => Ok(tool),
            None => (unused_blade.take())
                .map(TaskTool::from)
                .ok_or(TaskArchiveError::UnknownTool),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if unused_blade.is_some() {
        return Err(TaskArchiveError::UnknownTool);
    }
    if let [first, second] = tools.as_slice()
        && first.beside_carriage() == second.beside_carriage()
    {
        return Err(TaskArchiveError::ToolChange);
    }
    // A print is a job of its own and always comes with its dots.
    if tools.contains(&TaskTool::Printer) != print.is_some() || print.is_some() && tools.len() > 1 {
        return Err(TaskArchiveError::MissingPrint);
    }
    let mut entries = (tools.iter().zip(&programs)).map(|(tool, program)| LaserTaskEntry {
        cycle_num: 1,
        tool_type: tool.tool_type(),
        file_name: tool.file_name(program),
    });
    let description = LaserTaskDescription {
        task_total: tools.len() as u32,
        task_list: ["t_0", "t_1"][..tools.len()].to_vec(),
        t_0: entries.next().ok_or(TaskArchiveError::EmptyTask)?,
        t_1: entries.next(),
    };
    let description_bytes =
        serde_json::to_vec(&description).map_err(|_| TaskArchiveError::Serialization)?;
    let timestamp = DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0)
        .map_err(|_| TaskArchiveError::ArchiveConstruction)?;
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(4))
        .last_modified_time(timestamp)
        .unix_permissions(0o644)
        .system(zip::System::Unix);
    let mut writer = ZipWriter::new(BoundedBuffer::new(MAX_ARCHIVE_BYTES));
    for (tool, program) in tools.iter().zip(&programs) {
        writer
            .start_file(tool.file_name(program), options)
            .map_err(zip_error)?;
        writer
            .write_all(print.unwrap_or(program))
            .map_err(io_error)?;
    }
    writer
        .start_file(DESCRIPTION_FILENAME, options)
        .map_err(zip_error)?;
    writer.write_all(&description_bytes).map_err(io_error)?;
    let zip_bytes = writer.finish().map_err(zip_error)?.bytes;
    Ok(PreparedTaskArchive {
        zip_bytes,
        description,
        tools,
        electrostatic_mat: false,
        print_support: None,
        machine_sequence_verified: false,
        device_acceptance_verified: false,
    })
}

fn io_error(error: io::Error) -> TaskArchiveError {
    if error.kind() == io::ErrorKind::FileTooLarge {
        TaskArchiveError::ArchiveTooLarge
    } else {
        TaskArchiveError::ArchiveConstruction
    }
}
fn zip_error(error: zip::result::ZipError) -> TaskArchiveError {
    match error {
        zip::result::ZipError::Io(error) => io_error(error),
        _ => TaskArchiveError::ArchiveConstruction,
    }
}

/// Prevent writes and seeks from growing the archive beyond the local cap.
struct BoundedBuffer {
    bytes: Vec<u8>,
    position: usize,
    maximum: usize,
}
impl BoundedBuffer {
    fn new(maximum: usize) -> Self {
        Self {
            bytes: Vec::new(),
            position: 0,
            maximum,
        }
    }
    fn limit_error() -> io::Error {
        io::Error::new(io::ErrorKind::FileTooLarge, "archive output limit exceeded")
    }
}
impl Write for BoundedBuffer {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let end = self
            .position
            .checked_add(buffer.len())
            .filter(|end| *end <= self.maximum)
            .ok_or_else(Self::limit_error)?;
        if end > self.bytes.len() {
            self.bytes
                .try_reserve_exact(end - self.bytes.len())
                .map_err(io::Error::other)?;
            self.bytes.resize(end, 0);
        }
        self.bytes[self.position..end].copy_from_slice(buffer);
        self.position = end;
        Ok(buffer.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for BoundedBuffer {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(position) => i128::from(position),
            SeekFrom::End(offset) => self.bytes.len() as i128 + i128::from(offset),
            SeekFrom::Current(offset) => self.position as i128 + i128::from(offset),
        };
        if position < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative archive seek",
            ));
        }
        if position > self.maximum as i128 {
            return Err(Self::limit_error());
        }
        self.position = position as usize;
        Ok(self.position as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One program for the tool that `select` chooses.
    fn program(select: &str) -> String {
        format!("# M1 LITE HEAD\nG90\n{select}\nG1 X1 Y1\nM6\n")
    }

    #[test]
    fn two_tools_fitted_together_are_two_programs_in_the_order_they_run() {
        use std::io::Read;
        let (laser, blade) = (program("M4010 S1"), program("M4010 S4"));
        for order in [[&laser, &blade], [&blade, &laser]] {
            let archive =
                build_single_task_archive(order.map(String::as_str).concat().as_bytes()).unwrap();
            let description = serde_json::to_value(&archive.description).unwrap();
            assert_eq!(description["task_total"], 2);
            assert_eq!(description["task_list"], serde_json::json!(["t_0", "t_1"]));
            let mut zip = zip::ZipArchive::new(io::Cursor::new(&archive.zip_bytes)).unwrap();
            for (entry, program) in ["t_0", "t_1"].into_iter().zip(order) {
                let name = description[entry]["file_name"].as_str().unwrap();
                let mut text = String::new();
                (zip.by_name(name).unwrap().read_to_string(&mut text)).unwrap();
                assert_eq!(&text, program);
            }
        }
        // One tool keeps the single entry it always had.
        let one = build_single_task_archive(laser.as_bytes()).unwrap();
        let description = serde_json::to_value(&one.description).unwrap();
        assert!(description.get("t_1").is_none());
    }

    #[test]
    fn tools_that_share_a_place_are_refused_in_one_task() {
        let [laser, blade, pen, carriage] =
            ["M4010 S1", "M4010 S4", "M4010 S7", "M4010 S5"].map(program);
        let build = |programs: &[&String], carriage| {
            let task: String = programs.iter().map(|p| p.as_str()).collect();
            build_task_archive(task.as_bytes(), carriage).map(|archive| archive.tools)
        };
        let cutting = Some(CarriageBlade::Cutting);
        assert_eq!(
            build(&[&blade, &pen], None),
            Err(TaskArchiveError::ToolChange)
        );
        assert_eq!(
            build(&[&laser, &carriage], cutting),
            Err(TaskArchiveError::ToolChange)
        );
        assert_eq!(
            build(&[&laser, &blade, &laser], None),
            Err(TaskArchiveError::ToolChange)
        );
        assert_eq!(
            build(&[&carriage, &blade], cutting),
            Ok(vec![TaskTool::CuttingBlade, TaskTool::FineBlade])
        );
        assert_eq!(
            build(&[&laser], cutting),
            Err(TaskArchiveError::UnknownTool)
        );
        assert_eq!(
            build(&[&carriage], None),
            Err(TaskArchiveError::UnknownTool)
        );
    }
    #[test]
    fn final_directory_writes_cannot_bypass_output_cap() {
        let mut writer = ZipWriter::new(BoundedBuffer::new(64));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file("x", options).unwrap();
        writer.write_all(b"a").unwrap();
        let error = match writer.finish() {
            Ok(_) => panic!("central directory exceeded the cap"),
            Err(error) => error,
        };
        assert_eq!(zip_error(error), TaskArchiveError::ArchiveTooLarge);
    }

    #[test]
    fn output_cap_covers_writes_and_seeks_before_allocation() {
        let mut buffer = BoundedBuffer::new(4);
        buffer.write_all(b"abcd").unwrap();
        assert_eq!(
            buffer.write_all(b"e").unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        assert_eq!(
            buffer.seek(SeekFrom::Start(u64::MAX)).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        assert_eq!(
            buffer.seek(SeekFrom::End(-5)).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        buffer.seek(SeekFrom::Start(1)).unwrap();
        buffer.write_all(b"X").unwrap();
        assert_eq!(buffer.bytes, b"aXcd");
        assert_eq!(buffer.bytes.len(), 4);
    }
}
