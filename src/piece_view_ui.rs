//! The 3D side of Preview: the sheet from untouched to finished, turned with
//! the mouse or the keyboard. The pieces come from the paths the job would
//! send; pictures are made away from the window. Nothing here changes the
//! project, and what is typed about the sheet lives with the window only.
use super::*;
use lasercraft::finished_piece::{FinishedPiece, FinishedPieceError, PartKind};
use lasercraft_ui_model::piece_view::{
    CutOut, SIZE_MM, Sheet, Source, THICKNESS_MM, Typed, solids,
};
use lasercraft_ui_model::solid_view::{Camera, Colours, View as SolidView, draw};
use std::sync::atomic::AtomicBool;

/// From the untouched sheet to the finished piece at normal speed.
const PLAY_SECONDS: f64 = 8.0;
/// Pictures are at most this many pixels wide or high.
const MAX_PICTURE: f32 = 2600.0;

/// Everything one picture depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wanted {
    size: (usize, usize),
    camera: Camera,
    progress: f64,
    cut_out: CutOut,
    leftover: bool,
    dark: bool,
    /// Which result of the background work it shows.
    made: u64,
}

enum Made {
    Working,
    Piece(Arc<FinishedPiece>),
    Failed(String),
}

pub(super) struct PieceView {
    /// Preview shows this side rather than the laser path.
    pub shown: bool,
    pub camera: Camera,
    /// 0 is the untouched sheet, 1 the finished piece.
    pub progress: f64,
    pub playing: bool,
    last_tick: Option<Instant>,
    pub cut_out: CutOut,
    pub leftover: bool,
    /// What the person typed, and the sheet of which design it is about.
    typed: Typed,
    typed_for: (String, u64),
    sheet: Option<Sheet>,
    made: Made,
    serial: u64,
    cancel: Arc<AtomicBool>,
    picture: Option<(Wanted, bool, Arc<RenderImage>)>,
    retired: Vec<Arc<RenderImage>>,
    drawing: bool,
    bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    scrub: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    drag: Option<(Point<Pixels>, bool)>,
    /// Width, height and thickness.
    pub fields: Option<[Entity<InputState>; 3]>,
    /// The sheet changed since they were filled.
    fields_stale: bool,
    _enter: Vec<Subscription>,
}

impl Default for PieceView {
    fn default() -> Self {
        Self {
            shown: false,
            camera: Camera::START,
            progress: 1.0,
            playing: false,
            last_tick: None,
            cut_out: CutOut::InPlace,
            leftover: true,
            typed: Typed::default(),
            typed_for: Default::default(),
            sheet: None,
            made: Made::Working,
            serial: 0,
            cancel: Default::default(),
            picture: None,
            retired: Vec::new(),
            drawing: false,
            bounds: Default::default(),
            scrub: Default::default(),
            drag: None,
            fields: None,
            fields_stale: false,
            _enter: Vec::new(),
        }
    }
}

impl PieceView {
    #[cfg(test)]
    pub fn piece(&self) -> Option<&FinishedPiece> {
        match &self.made {
            Made::Piece(piece) => Some(piece),
            _ => None,
        }
    }
    #[cfg(test)]
    pub fn fail(&mut self, reason: String) {
        self.made = Made::Failed(reason);
    }
    #[cfg(test)]
    pub fn failure(&self) -> Option<&str> {
        match &self.made {
            Made::Failed(reason) => Some(reason),
            _ => None,
        }
    }
    #[cfg(test)]
    pub fn sheet(&self) -> Option<&Sheet> {
        self.sheet.as_ref()
    }
    #[cfg(test)]
    pub fn has_picture(&self) -> bool {
        self.picture.is_some()
    }

    /// Stop the work under way and forget its result, not how it is looked at.
    /// The next Preview opens on the finished piece.
    pub fn close(&mut self) {
        self.progress = 1.0;
        self.cancel.store(true, Ordering::Relaxed);
        self.serial += 1;
        self.made = Made::Working;
        self.sheet = None;
        self.playing = false;
        self.last_tick = None;
        self.drag = None;
        self.fields = None;
        self._enter.clear();
        self.retired
            .extend(self.picture.take().map(|(.., image)| image));
    }

    pub fn toggle_play(&mut self) {
        self.playing = !self.playing;
        self.last_tick = None;
        if self.playing && self.progress >= 1.0 {
            self.progress = 0.0;
        }
    }

    fn seek(&mut self, progress: f64) {
        self.progress = progress.clamp(0.0, 1.0);
        self.last_tick = None;
    }

    /// Whether the key did something.
    pub fn key(&mut self, keystroke: &Keystroke) -> bool {
        let shift = keystroke.modifiers.shift;
        if keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform {
            return false;
        }
        let camera = self.camera;
        self.camera = match keystroke.key.as_str() {
            "left" if shift => camera.moved(-0.05, 0.0),
            "right" if shift => camera.moved(0.05, 0.0),
            "up" if shift => camera.moved(0.0, -0.05),
            "down" if shift => camera.moved(0.0, 0.05),
            "left" => camera.turned(10.0, 0.0),
            "right" => camera.turned(-10.0, 0.0),
            "up" => camera.turned(0.0, 10.0),
            "down" => camera.turned(0.0, -10.0),
            "+" | "=" => camera.zoomed(1.25, [0.0; 2]),
            "-" => camera.zoomed(0.8, [0.0; 2]),
            "0" => Camera::START,
            "home" => {
                self.seek(0.0);
                return true;
            }
            "end" => {
                self.seek(1.0);
                return true;
            }
            "pagedown" => {
                self.seek(self.progress + 0.05);
                return true;
            }
            "pageup" => {
                self.seek(self.progress - 0.05);
                return true;
            }
            "p" => {
                self.cut_out = self.cut_out.next();
                return true;
            }
            "l" => {
                self.leftover = !self.leftover;
                return true;
            }
            _ => return false,
        };
        true
    }

    /// `position` as a share of the smaller side, from the middle.
    fn share(&self, position: Point<Pixels>) -> Option<[f32; 2]> {
        let bounds = self.bounds.get()?;
        let small = f32::from(bounds.size.width.min(bounds.size.height)).max(1.0);
        let from = position - bounds.center();
        Some([f32::from(from.x) / small, f32::from(from.y) / small])
    }

    fn drag_to(&mut self, position: Point<Pixels>) {
        let Some((last, moves)) = self.drag else {
            return;
        };
        let (Some(from), Some(to)) = (self.share(last), self.share(position)) else {
            return;
        };
        let (x, y) = (to[0] - from[0], to[1] - from[1]);
        self.camera = if moves {
            self.camera.moved(x, y)
        } else {
            self.camera.turned(-x * 180.0, y * 180.0)
        };
        self.drag = Some((position, moves));
    }
}

fn colour(hex: u32) -> [f32; 3] {
    [hex >> 16, hex >> 8, hex].map(|c| (c & 0xff) as f32 / 255.0)
}

/// A plain sheet, the same in light and dark; only what is round it changes.
fn colours(background: u32) -> Colours {
    Colours {
        background: colour(background),
        face: colour(0xd9b98a),
        edge: colour(0x8a6238),
        marks: [0x5a3314, 0x2f5f9e, 0x1d140c, 0x4a4038].map(colour),
    }
}

impl Studio {
    /// The largest area marked on the machine that has a surface.
    fn marked_sheet(&self) -> Option<Vec<lasercraft::model::Point>> {
        let at = |x: f64, y: f64| lasercraft::model::Point { x, y };
        let outlines = self.marking.areas.iter().filter_map(|area| {
            let outline: Vec<_> = match area.shape {
                MarkingShape::Line => return None,
                MarkingShape::Rectangle => {
                    let (x, y, w, h) =
                        marking_ui::rectangle_mm(area.points.as_slice().try_into().ok()?);
                    vec![at(x, y), at(x + w, y), at(x + w, y + h), at(x, y + h)]
                }
                MarkingShape::Circle => {
                    let circle = area.circle.as_ref()?;
                    let point = |step: u32| {
                        let (sin, cos) = (f64::from(step) * std::f64::consts::TAU / 128.).sin_cos();
                        at(
                            circle.center.x + circle.radius_mm * cos,
                            circle.center.y + circle.radius_mm * sin,
                        )
                    };
                    (0..128).map(point).collect()
                }
                MarkingShape::Polygon => {
                    let mut points: Vec<_> = area.points.iter().map(|p| at(p.x, p.y)).collect();
                    if points.first() == points.last() {
                        points.pop();
                    }
                    points
                }
            };
            let [left, top, right, bottom] = lasercraft::engraving_geometry::point_bounds(&outline);
            let area = (right - left) * (bottom - top);
            (outline.len() > 2 && area > 1.0).then_some((area, outline))
        });
        let largest = outlines.max_by(|a, b| a.0.total_cmp(&b.0));
        largest.map(|(_, outline)| outline)
    }

    pub(super) fn show_piece_view(&mut self, shown: bool, cx: &mut Context<Self>) {
        let changed = self.piece_view.shown != shown;
        self.piece_view.shown = shown;
        self.piece_view.playing = false;
        if let Some(playback) = self.preview_playback.as_mut() {
            if playback.playing {
                playback.toggle_play(Instant::now());
            }
            // Both sides show the same place in the work.
            if changed && !shown {
                playback.seek_work(self.piece_view.progress);
            } else if let Some(share) = playback.work_share().filter(|_| changed) {
                self.piece_view.seek(share);
            }
        }
        if shown && self.piece_view.sheet.is_none() {
            self.make_piece(cx);
        }
    }

    /// Work the finished piece out again, away from the window.
    fn make_piece(&mut self, cx: &mut Context<Self>) {
        let about = (
            self.metadata.document_id.clone(),
            self.metadata.active_sheet_id,
        );
        let marked = self.marked_sheet();
        let view = &mut self.piece_view;
        if view.typed_for != about {
            view.typed = Typed::default();
            view.typed_for = about;
        }
        let sheet = Sheet::new(&self.document, marked, view.typed);
        view.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        view.cancel = cancel.clone();
        view.serial += 1;
        let serial = view.serial;
        let outline = sheet.outline.clone();
        view.sheet = Some(sheet);
        view.made = Made::Working;
        // Preview closes when the design changes, so this is the design shown.
        let document = self.document.clone();
        let task = cx
            .background_executor()
            .spawn(async move { FinishedPiece::new(&document, &outline, &cancel) });
        cx.spawn(async move |studio, cx| {
            let made = task.await;
            let _ = studio.update(cx, |studio, cx| {
                let view = &mut studio.piece_view;
                if view.serial != serial {
                    return;
                }
                view.made = match made {
                    Ok(piece) => Made::Piece(Arc::new(piece)),
                    Err(FinishedPieceError::Cancelled) => return,
                    Err(error) => Made::Failed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Take the size and thickness typed; an empty field goes back to what is
    /// known.
    pub(super) fn apply_piece_sheet(&mut self, cx: &mut Context<Self>) {
        let units = self.display_units;
        let view = &mut self.piece_view;
        let (Some(fields), Some(sheet)) = (view.fields.as_ref(), view.sheet.as_ref()) else {
            return;
        };
        let texts = [0, 1, 2].map(|at| fields[at].read(cx).value().trim().to_string());
        let shown = piece_fields(sheet, units);
        let mut typed = view.typed;
        if texts[0].is_empty() && texts[1].is_empty() {
            typed.size = None;
        } else if texts[..2] != shown[..2] {
            let side = |text: &str| units.parse_length(text).filter(|mm| SIZE_MM.contains(mm));
            let (Some(width), Some(height)) = (side(&texts[0]), side(&texts[1])) else {
                self.message = Notice::error("Enter a sheet width and height from 1 mm to 3 m");
                return;
            };
            typed.size = Some((width, height));
        }
        if texts[2].is_empty() {
            typed.thickness = None;
        } else if texts[2] != shown[2] {
            let thickness = units.parse_length(&texts[2]);
            let Some(thickness) = thickness.filter(|mm| THICKNESS_MM.contains(mm)) else {
                self.message = Notice::error("Enter a sheet thickness from 0.05 to 100 mm");
                return;
            };
            typed.thickness = Some(thickness);
        }
        self.message.clear();
        if typed == view.typed {
            return;
        }
        view.typed = typed;
        view.fields_stale = true;
        self.make_piece(cx);
    }

    pub(super) fn typing_piece_sheet(&self, window: &Window, cx: &App) -> bool {
        self.piece_view.fields.as_ref().is_some_and(|fields| {
            let mut fields = fields.iter();
            fields.any(|field| field.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    /// Once per frame: move the playback, and ask for the picture the window
    /// needs if it is not the one shown.
    pub(super) fn advance_piece_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for image in self.piece_view.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        if self.scene != Scene::Preview || !self.piece_view.shown {
            return;
        }
        if self.piece_view.sheet.is_none() {
            self.make_piece(cx);
        }
        if self.piece_view.fields.is_none() || self.piece_view.fields_stale {
            self.fill_piece_fields(window, cx);
        }
        let view = &mut self.piece_view;
        if view.playing && matches!(view.made, Made::Piece(_)) {
            let now = Instant::now();
            if let Some(last) = view.last_tick.replace(now) {
                view.progress += now.duration_since(last).as_secs_f64() / PLAY_SECONDS;
            }
            if view.progress >= 1.0 {
                view.progress = 1.0;
                view.playing = false;
                view.last_tick = None;
            } else {
                window.request_animation_frame();
            }
        }
        let (Made::Piece(piece), Some(bounds), Some(sheet)) =
            (&view.made, view.bounds.get(), &view.sheet)
        else {
            return;
        };
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if view.drawing || width < 1.0 || height < 1.0 {
            return;
        }
        let scale = window
            .scale_factor()
            .min(MAX_PICTURE / width.max(height))
            .max(0.1);
        let background = palette().raised;
        let wanted = Wanted {
            size: ((width * scale) as usize, (height * scale) as usize),
            camera: view.camera,
            progress: view.progress,
            cut_out: view.cut_out,
            leftover: view.leftover,
            dark: background != crate::theme::LIGHT.raised,
            made: view.serial,
        };
        // A quick picture while something moves, then a smooth one.
        let smooth = match &view.picture {
            Some((shown, true, _)) if *shown == wanted => return,
            Some((shown, false, _)) => *shown == wanted,
            _ => false,
        };
        view.drawing = true;
        let piece = piece.clone();
        let (ends, thickness) = (sheet.ends().map(|mm| mm as f32), sheet.thickness_mm as f32);
        let task = cx.background_executor().spawn(async move {
            let solids = solids(&piece, wanted.progress, wanted.cut_out, wanted.leftover);
            let view = SolidView {
                solids: &solids,
                surface: &piece.surface,
                sheet: ends,
                thickness,
                camera: wanted.camera,
                progress: wanted.progress as f32,
                colours: colours(background),
            };
            let (width, height) = wanted.size;
            let pixels = draw(&view, width, height, smooth);
            image::RgbaImage::from_raw(width as u32, height as u32, pixels)
                .map(|pixels| Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
        });
        cx.spawn(async move |studio, cx| {
            let image = task.await;
            let _ = studio.update(cx, |studio, cx| {
                let view = &mut studio.piece_view;
                view.drawing = false;
                if let Some(image) = image.filter(|_| view.serial == wanted.made) {
                    let old = view.picture.replace((wanted, smooth, image));
                    view.retired.extend(old.map(|(.., image)| image));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fill_piece_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.piece_view.sheet.as_ref() else {
            return;
        };
        let texts = piece_fields(sheet, self.display_units);
        self.piece_view.fields_stale = false;
        if let Some(fields) = &self.piece_view.fields {
            // Not the one being typed in.
            for (field, text) in fields.iter().zip(texts) {
                if !field.read(cx).focus_handle(cx).is_focused(window) {
                    field.update(cx, |state, cx| state.set_value(text, window, cx));
                }
            }
            return;
        }
        let fields = texts.map(|text| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(text, window, cx);
                state
            })
        });
        let enter = fields.iter().map(|field| {
            cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.apply_piece_sheet(cx);
                    cx.notify();
                }
            })
        });
        self.piece_view._enter = enter.collect();
        self.piece_view.fields = Some(fields);
    }

    /// "Laser path" or "3D", for the header.
    pub(super) fn preview_sides(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.piece_view.shown;
        let side = |id: &'static str, label: &'static str, on: bool, three: bool| {
            choice(id, label, on).on_click(cx.listener(move |this, _, _, cx| {
                this.show_piece_view(three, cx);
                cx.notify();
            }))
        };
        choices()
            .child(side("preview-path", "Laser path", !shown, false))
            .child(side("preview-3d", "3D", shown, true))
    }

    pub(super) fn piece_page(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.piece_view;
        let muted = rgb(palette().text_muted);
        let notes = self.piece_notes();
        let cut_outs = CutOut::ALL.map(|cut_out| {
            let (id, label) = match cut_out {
                CutOut::InPlace => ("piece-in-place", "In place"),
                CutOut::Apart => ("piece-apart", "Moved apart"),
                CutOut::Hidden => ("piece-hidden", "Hidden"),
            };
            choice(id, label, view.cut_out == cut_out).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.piece_view.cut_out = cut_out;
                    cx.notify();
                },
            ))
        });
        let fields = view.fields.iter().flatten().zip([
            ("piece-width", "Width"),
            ("piece-height", "Height"),
            ("piece-thickness", "Thickness"),
        ]);
        let fields = fields.map(|(field, (id, label))| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().text_color(muted).child(tr(label)))
                .child(
                    div()
                        .debug_selector(move || id.into())
                        .w(px(64.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .rounded(px(4.))
                        .child(Input::new(field)),
                )
        });
        let tools = div()
            .flex_shrink_0()
            .px(px(20.))
            .py(px(8.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.))
            .gap_y(px(6.))
            .text_size(px(12.))
            .border_b_1()
            .border_color(rgb(palette().divider))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_color(muted).child(tr("Cut-out parts")))
                    .child(choices().children(cut_outs)),
            )
            .child(
                div()
                    .id("piece-leftover")
                    .debug_selector(|| "piece-leftover".into())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(if view.leftover { "☑" } else { "☐" })
                    .child(tr("Leftover sheet"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.piece_view.leftover = !this.piece_view.leftover;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(tr("Sheet"))
                    .children(fields)
                    .child(div().text_color(muted).child(self.display_units.label())),
            )
            .child(
                choice("piece-reset", "Starting view", false)
                    .border_1()
                    .border_color(rgb(palette().border))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.piece_view.camera = Camera::START;
                        cx.notify();
                    })),
            );
        let bounds = view.bounds.clone();
        let picture = view.picture.as_ref().map(|(.., image)| image.clone());
        let status = match &view.made {
            Made::Working => Some(("Working out the finished piece…".to_string(), false)),
            Made::Failed(reason) => Some((reason.clone(), true)),
            Made::Piece(_) => None,
        };
        let picture = picture.filter(|_| status.is_none());
        let press = |moves: bool| {
            cx.listener(move |this: &mut Self, e: &MouseDownEvent, window, cx| {
                // Leaves a number field, so the arrow keys turn the sheet.
                if let Some(focus) = this.drawing_focus.as_ref() {
                    focus.focus(window, cx);
                }
                this.piece_view.drag = Some((e.position, moves || e.modifiers.shift));
                cx.stop_propagation();
                cx.notify();
            })
        };
        let body = div()
            .id("piece-picture")
            .debug_selector(|| "piece-picture".into())
            .flex_1()
            .min_h(px(0.))
            .relative()
            .bg(rgb(palette().raised))
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(MouseButton::Left, press(false))
            .on_mouse_down(MouseButton::Right, press(true))
            .on_mouse_down(MouseButton::Middle, press(true))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let lines = match e.delta {
                    ScrollDelta::Lines(lines) => lines.y,
                    ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / 40.0,
                };
                if let Some(at) = this.piece_view.share(e.position) {
                    let factor = 1.15_f32.powf(lines.clamp(-8.0, 8.0));
                    this.piece_view.camera = this.piece_view.camera.zoomed(factor, at);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                canvas(
                    move |b, window, _| {
                        if bounds.replace(Some(b)) != Some(b) {
                            // The first layout, or a new size: draw for it.
                            window.refresh();
                        }
                    },
                    move |b, _, window, _| {
                        if let Some(image) = picture {
                            let _ = window.paint_image(b, b, Corners::default(), image, 0, false);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(status.map(|(text, failed)| {
                div()
                    .debug_selector(|| "piece-status".into())
                    .absolute()
                    .inset_0()
                    .p(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(if failed { rgb(palette().danger) } else { muted })
                    .child(tr(text))
            }));
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            // A drag goes on outside the picture.
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.piece_view.drag.is_none() {
                    return;
                }
                if e.pressed_button.is_none() {
                    this.piece_view.drag = None;
                    return;
                }
                this.piece_view.drag_to(e.position);
                cx.notify();
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, _| this.piece_view.drag = None))
            .child(tools)
            .child(body)
            .child(
                div()
                    .debug_selector(|| "piece-notes".into())
                    .flex_shrink_0()
                    .px(px(20.))
                    .pt(px(6.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .children(notes.into_iter().map(|note| div().child(note))),
            )
            .child(self.piece_controls(cx))
    }

    /// What the picture shows, where its sheet comes from and what it cannot
    /// tell.
    fn piece_notes(&self) -> Vec<String> {
        let view = &self.piece_view;
        let mut notes = Vec::new();
        if let Some(sheet) = &view.sheet {
            let size = match sheet.size_from {
                Source::Typed => "Sheet size as typed, centred on the design.",
                Source::Known => "Sheet size from the marked area.",
                Source::Assumed => "Sheet size not known: the whole bed is shown.",
            };
            let thickness = match sheet.thickness_from {
                Source::Typed => "Thickness as typed.",
                Source::Known => "Thickness from the material.",
                Source::Assumed => "Thickness not known: 3 mm is shown.",
            };
            notes.push(format!("{} {}", tr(size), tr(thickness)));
        }
        if let Made::Piece(piece) = &view.made {
            let free = piece.count(PartKind::Part);
            let held = piece.held.len();
            let mut counts = vec![match free {
                0 => tr("No part comes free").to_string(),
                1 => tr("1 part comes free").to_string(),
                n => t!("{n} parts come free", n = n),
            }];
            if held > 0 {
                counts.push(if held == 1 {
                    tr("1 part is still held by tabs or perforation").to_string()
                } else {
                    t!("{n} parts are still held by tabs or perforation", n = held)
                });
            }
            if piece.beside_sheet {
                counts.push(tr("Some of the work is beside this sheet").to_string());
            }
            if piece.order_unknown {
                counts.push(
                    tr("The order is chosen when the job is made; document order is shown")
                        .to_string(),
                );
            }
            let counts = format!("{}.", counts.join(" · "));
            match notes.last_mut() {
                Some(line) => *line = format!("{line} {counts}"),
                None => notes.push(counts),
            }
        }
        notes.push(
            tr("Illustration only: it can't tell whether a cut goes through, and shades of engraving are a rough guide.")
                .to_string(),
        );
        notes
    }

    fn piece_controls(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.piece_view;
        let ratio = view.progress as f32;
        let bounds = view.scrub.clone();
        let seek = |this: &mut Self, position: Point<Pixels>| {
            if let Some(bounds) = this.piece_view.scrub.get() {
                let width = f32::from(bounds.size.width).max(1.0);
                let at = f32::from(position.x - bounds.left()) / width;
                this.piece_view.seek(f64::from(at));
            }
        };
        let muted = rgb(palette().text_muted);
        let end = |id: &'static str, label: &'static str, progress: f64| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_shrink_0()
                .cursor_pointer()
                .text_color(muted)
                .child(tr(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.piece_view.seek(progress);
                    this.piece_view.playing = false;
                    cx.notify();
                }))
        };
        div()
            .h(px(52.))
            .flex_shrink_0()
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(16.))
            .text_size(px(12.))
            .child(
                icon_button(
                    if view.playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    palette().text,
                )
                .id("piece-play")
                .debug_selector(|| "piece-play".into())
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.piece_view.toggle_play();
                    cx.notify();
                })),
            )
            .child(end("piece-start", "Original sheet", 0.0))
            .child(
                div()
                    .id("piece-scrub")
                    .debug_selector(|| "piece-scrub".into())
                    .flex_1()
                    .min_w(px(64.))
                    .h(px(32.))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            seek(this, e.position);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(MouseButton::Left)
                            && this.piece_view.drag.is_none()
                        {
                            seek(this, e.position);
                            cx.notify();
                        }
                    }))
                    .child(super::preview_ui::scrub_bar(ratio, bounds)),
            )
            .child(end("piece-end", "Finished piece", 1.0))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(muted)
                    .child(tr("Drag to turn · Shift+drag to move · Wheel to zoom")),
            )
    }
}

fn piece_fields(sheet: &Sheet, units: DisplayUnits) -> [String; 3] {
    let (width, height) = sheet.size();
    [width, height, sheet.thickness_mm].map(|mm| units.format_length((mm * 1000.).round() / 1000.))
}

fn choices() -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .border_1()
        .border_color(rgb(palette().border))
        .rounded(px(5.))
        .overflow_hidden()
}

fn choice(id: &'static str, label: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(px(26.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .text_size(px(12.))
        .cursor_pointer()
        .when(on, |choice| {
            choice
                .bg(rgb(palette().accent_soft))
                .text_color(rgb(palette().accent_text))
        })
        .child(tr(label))
}
