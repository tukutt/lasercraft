//! The Preview simulator: a local playback that traces the compiled laser path
//! in order. Presentation only; it never reads the document or the device.
use lasercraft_model::model::Point;
use std::sync::Arc;
use std::time::Instant;

/// Playback speeds offered by the speed button, as multiples of normal speed.
pub const SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];
/// At normal speed a whole path takes this long to trace, whatever its length.
const NORMAL_SECONDS: f64 = 8.0;

/// What a line of the path belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOf {
    Outline,
    /// An engraved picture, by its object.
    TracedPicture(u64),
    /// A picture shown instead of its lines, by its place among those.
    ShownPicture(usize),
}

/// One straight piece of the path. `travel` marks a move between contours
/// with the laser off.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub from: Point,
    pub to: Point,
    pub travel: bool,
    /// Whose line this is, or whose lines this moves between.
    pub of: LineOf,
    /// Path distance at the end of this segment, from the start of the path.
    pub end_mm: f64,
}

impl Segment {
    /// A line to draw with the laser on.
    pub fn is_line(&self) -> bool {
        !self.travel && !matches!(self.of, LineOf::ShownPicture(_))
    }

    /// A move to draw. Those between the lines of one picture are as many as
    /// the lines, and would hide them.
    pub fn is_move(&self) -> bool {
        self.travel && self.of == LineOf::Outline
    }
}

#[derive(Clone, Debug)]
pub struct Playback {
    pub segments: Arc<[Segment]>,
    pub total_mm: f64,
    pub travel_mm: f64,
    pub distance_mm: f64,
    pub playing: bool,
    pub speed_index: usize,
    pub show_travel: bool,
    last_tick: Option<Instant>,
}

impl Playback {
    /// Trace contours in the order given (the compiled processing order).
    pub fn new<'a>(contours: impl IntoIterator<Item = &'a Vec<Point>>) -> Self {
        Self::with_pictures(
            contours
                .into_iter()
                .map(|contour| (contour, LineOf::Outline)),
        )
    }

    /// The same, where some contours are the lines of pictures.
    pub fn with_pictures<'a>(contours: impl IntoIterator<Item = (&'a Vec<Point>, LineOf)>) -> Self {
        let mut segments = Vec::new();
        let (mut total, mut travel) = (0.0, 0.0);
        let mut last: Option<(Point, LineOf)> = None;
        let mut push = |from: Point, to: Point, is_travel: bool, of: LineOf| {
            let length = (to.x - from.x).hypot(to.y - from.y);
            if !length.is_finite() || length <= 0.0 {
                return;
            }
            total += length;
            if is_travel {
                travel += length;
            }
            segments.push(Segment {
                from,
                to,
                travel: is_travel,
                of,
                end_mm: total,
            });
        };
        for (contour, of) in contours {
            let Some(first) = contour.first().copied() else {
                continue;
            };
            if let Some((previous, from)) = last {
                let between = if from == of { of } else { LineOf::Outline };
                push(previous, first, true, between);
            }
            for pair in contour.windows(2) {
                push(pair[0], pair[1], false, of);
            }
            last = contour.last().map(|&end| (end, of));
        }
        Self {
            segments: segments.into(),
            total_mm: total,
            travel_mm: travel,
            distance_mm: total,
            playing: false,
            speed_index: 1,
            show_travel: true,
            last_tick: None,
        }
    }

    pub fn ratio(&self) -> f64 {
        if self.total_mm > 0.0 {
            (self.distance_mm / self.total_mm).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn speed(&self) -> f64 {
        SPEEDS[self.speed_index.min(SPEEDS.len() - 1)]
    }

    pub fn cycle_speed(&mut self) {
        self.speed_index = (self.speed_index + 1) % SPEEDS.len();
    }

    pub fn toggle_play(&mut self, now: Instant) {
        if self.playing {
            self.playing = false;
            self.last_tick = None;
            return;
        }
        if self.total_mm <= 0.0 {
            return;
        }
        if self.distance_mm >= self.total_mm {
            self.distance_mm = 0.0;
        }
        self.playing = true;
        self.last_tick = Some(now);
    }

    /// Move to a fraction of the path. Playback continues from there if playing.
    pub fn seek(&mut self, ratio: f64) {
        if !ratio.is_finite() {
            return;
        }
        self.distance_mm = ratio.clamp(0.0, 1.0) * self.total_mm;
        self.last_tick = None;
    }

    /// How much of the work is done, from 0 to 1, leaving out the moves between
    /// contours; nothing without a path.
    pub fn work_share(&self) -> Option<f64> {
        let work = self.total_mm - self.travel_mm;
        if work <= 0.0 {
            return None;
        }
        let (mut done, mut start) = (0.0, 0.0);
        for segment in self.segments.iter() {
            if start >= self.distance_mm {
                break;
            }
            if !segment.travel {
                done += segment.end_mm.min(self.distance_mm) - start;
            }
            start = segment.end_mm;
        }
        Some((done / work).clamp(0.0, 1.0))
    }

    /// How much of each of `count` pictures shown instead of their lines is
    /// done, from 0 to 1.
    pub fn picture_shares(&self, count: usize) -> Vec<f64> {
        let mut spans = vec![None; count];
        let mut start = 0.0;
        for segment in self.segments.iter() {
            if let LineOf::ShownPicture(picture) = segment.of
                && let Some(span) = spans.get_mut(picture)
            {
                let (_, end) = span.get_or_insert((start, start));
                *end = segment.end_mm;
            }
            start = segment.end_mm;
        }
        (spans.into_iter())
            .map(|span| match span {
                Some((start, end)) if end > start => {
                    ((self.distance_mm - start) / (end - start)).clamp(0.0, 1.0)
                }
                _ => 1.0,
            })
            .collect()
    }

    /// Move to where `share` of the work is done. Nothing moves when that is
    /// already so, even in the middle of a move between contours.
    pub fn seek_work(&mut self, share: f64) {
        if self
            .work_share()
            .is_none_or(|now| !share.is_finite() || (now - share).abs() < 1e-9)
        {
            return;
        }
        let mut left = share.clamp(0.0, 1.0) * (self.total_mm - self.travel_mm);
        let (mut start, mut at) = (0.0, self.total_mm);
        for segment in self.segments.iter().filter(|_| share < 1.0) {
            let length = segment.end_mm - start;
            if !segment.travel {
                if left <= length {
                    at = start + left;
                    break;
                }
                left -= length;
            }
            start = segment.end_mm;
        }
        self.distance_mm = at;
        self.last_tick = None;
    }

    /// Advance the playback clock. Returns true while another frame is needed.
    pub fn advance(&mut self, now: Instant) -> bool {
        if !self.playing {
            return false;
        }
        let Some(last) = self.last_tick.replace(now) else {
            return true;
        };
        let elapsed = now.saturating_duration_since(last).as_secs_f64();
        self.distance_mm += self.total_mm / NORMAL_SECONDS * self.speed() * elapsed;
        if self.distance_mm >= self.total_mm {
            self.distance_mm = self.total_mm;
            self.playing = false;
            self.last_tick = None;
            return false;
        }
        true
    }

    /// Number of fully traced segments and the head position inside the next one.
    pub fn progress(&self) -> (usize, Option<Point>) {
        let done = self
            .segments
            .partition_point(|segment| segment.end_mm <= self.distance_mm);
        let Some(segment) = self.segments.get(done) else {
            return (done, self.segments.last().map(|segment| segment.to));
        };
        let start =
            segment.end_mm - (segment.to.x - segment.from.x).hypot(segment.to.y - segment.from.y);
        let length = segment.end_mm - start;
        let t = if length > 0.0 {
            ((self.distance_mm - start) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (
            done,
            Some(Point {
                x: segment.from.x + (segment.to.x - segment.from.x) * t,
                y: segment.from.y + (segment.to.y - segment.from.y) * t,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn outline(contours: Vec<Vec<(f64, f64)>>) -> Vec<Vec<Point>> {
        contours
            .into_iter()
            .map(|c| c.into_iter().map(|(x, y)| Point { x, y }).collect())
            .collect()
    }

    #[test]
    fn path_follows_contour_order_with_moves_between_them() {
        let playback = Playback::new(
            &[
                outline(vec![vec![(0.0, 0.0), (10.0, 0.0)]]),
                outline(vec![
                    vec![(10.0, 5.0), (10.0, 15.0)],
                    vec![(10.0, 15.0), (13.0, 19.0)],
                ]),
            ]
            .concat(),
        );
        let kinds: Vec<_> = playback
            .segments
            .iter()
            .map(|s| (s.travel, s.end_mm))
            .collect();
        // The second contour starts where the first ended: no zero-length move.
        assert_eq!(
            kinds,
            vec![(false, 10.0), (true, 15.0), (false, 25.0), (false, 30.0)]
        );
        assert_eq!(playback.total_mm, 30.0);
        assert_eq!(playback.travel_mm, 5.0);
        // Opens showing the whole path.
        assert_eq!(playback.ratio(), 1.0);
        assert!(!playback.playing);
    }

    #[test]
    fn playback_traces_from_start_and_stops_at_end() {
        let mut playback = Playback::new(&outline(vec![vec![(0.0, 0.0), (80.0, 0.0)]]));
        let start = Instant::now();
        playback.toggle_play(start);
        assert!(playback.playing);
        assert_eq!(playback.distance_mm, 0.0);
        assert!(playback.advance(start + Duration::from_secs(2)));
        // 80 mm over eight seconds at 1×.
        assert!((playback.distance_mm - 20.0).abs() < 1e-9);
        let (done, head) = playback.progress();
        assert_eq!(done, 0);
        assert_eq!(head, Some(Point { x: 20.0, y: 0.0 }));
        playback.cycle_speed();
        assert_eq!(playback.speed(), 2.0);
        assert!(!playback.advance(start + Duration::from_secs(10)));
        assert!(!playback.playing);
        assert_eq!(playback.distance_mm, 80.0);
        // Playing again restarts from the beginning.
        playback.toggle_play(start);
        assert_eq!(playback.distance_mm, 0.0);
        playback.toggle_play(start);
        assert!(!playback.playing);
    }

    #[test]
    fn seek_clamps_and_reports_head_inside_a_segment() {
        let mut playback = Playback::new(&outline(vec![
            vec![(0.0, 0.0), (10.0, 0.0)],
            vec![(10.0, 10.0), (0.0, 10.0)],
        ]));
        assert_eq!(playback.total_mm, 30.0);
        playback.seek(0.5);
        let (done, head) = playback.progress();
        assert_eq!(done, 1);
        assert_eq!(head, Some(Point { x: 10.0, y: 5.0 }));
        playback.seek(-3.0);
        assert_eq!(playback.distance_mm, 0.0);
        playback.seek(f64::NAN);
        assert_eq!(playback.distance_mm, 0.0);
        playback.seek(7.0);
        assert_eq!(playback.ratio(), 1.0);
    }

    #[test]
    fn the_share_of_the_work_leaves_out_the_moves() {
        let mut playback = Playback::new(&outline(vec![
            vec![(0.0, 0.0), (10.0, 0.0)],
            vec![(10.0, 10.0), (0.0, 10.0)],
        ]));
        assert_eq!(playback.work_share(), Some(1.0));
        playback.seek_work(0.75);
        assert_eq!(playback.distance_mm, 25.0);
        assert_eq!(playback.work_share(), Some(0.75));
        // Between two contours half is done: asking for half stays there.
        playback.seek(0.5);
        assert_eq!(playback.work_share(), Some(0.5));
        playback.seek_work(0.5);
        assert_eq!(playback.distance_mm, 15.0);
        for (share, at) in [(0.0, 0.0), (1.0, 30.0), (-1.0, 0.0), (2.0, 30.0)] {
            playback.seek_work(share);
            assert_eq!(playback.distance_mm, at);
        }
        playback.seek_work(f64::NAN);
        assert_eq!(playback.distance_mm, 30.0);
        assert_eq!(Playback::new(&Vec::new()).work_share(), None);
    }

    #[test]
    fn a_picture_shows_as_its_lines_are_done() {
        let points = |x: [f64; 2]| x.map(|x| Point { x, y: 0.0 }).to_vec();
        let (line, row) = (points([0.0, 10.0]), points([10.0, 20.0]));
        for share in 0..=4 {
            let share = f64::from(share) / 4.0;
            let mut playback = Playback::with_pictures([
                (&line, LineOf::Outline),
                (&row, LineOf::ShownPicture(0)),
            ]);
            playback.seek_work(share);
            // Half of the work is the line; the picture is the other half.
            assert_eq!(playback.picture_shares(1), [(share * 2.0 - 1.0).max(0.0)]);
        }
        // A print has no lines: it is there from the start.
        let mut playback = Playback::with_pictures([(&line, LineOf::Outline)]);
        playback.seek(0.0);
        assert_eq!(playback.picture_shares(1), [1.0]);
    }

    #[test]
    fn empty_path_cannot_play() {
        let mut playback = Playback::new(&Vec::new());
        playback.toggle_play(Instant::now());
        assert!(!playback.playing);
        assert_eq!(playback.ratio(), 0.0);
        assert_eq!(playback.progress(), (0, None));
    }
}
