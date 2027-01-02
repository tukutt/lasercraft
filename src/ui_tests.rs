//! In-process UI tests: the real `Studio` view in a GPUI test window, driven by
//! simulated pointer, keyboard and resize input. Elements are found by their
//! `debug_selector`; engine state is read back through the view's handle.
#[path = "../tests/support/peer.rs"]
mod peer;
use super::{Scene, Studio, Tool, drawing_ui, init_app, theme};
// `#[gpui::test]` expands to `gpui::` paths; GPUI comes in through gpui-kit.
use gpui_kit::{
    self as gpui, Bounds, Entity, KeyUpEvent, Keystroke, Modifiers, MouseButton, Pixels, Point,
    ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, point, px, size,
};
use lasercraft::{
    device::{ConnectionState, DeviceOwner, SyntheticLoopbackCapability},
    model::Shape,
    playback::PlaybackMode,
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use lasercraft_ui_model::text::TextDrawer;
use lasercraft_verification::engine_harness::{Harness, HarnessOptions};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const CERT: &[u8] = include_bytes!("../simulator/certs/localhost-cert.der");

/// Opens `studio` in a 1100×740 test window with the app's key bindings,
/// editor subscription and poll loop, as `main` does.
fn open(cx: &mut TestAppContext, studio: Studio) -> (Entity<Studio>, &mut VisualTestContext) {
    // Engine threads publish editor snapshots and wake the view's subscription
    // from outside the test scheduler, as they do in the app.
    cx.executor().allow_parking();
    cx.update(init_app);
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        studio.start_polling(cx);
        studio
    });
    cx.simulate_resize(size(px(1100.), px(740.)));
    cx.run_until_parked();
    (view, cx)
}

/// Lets the poll loop and engine workers run until `ready` holds. Engine work
/// runs on real threads, so this advances GPUI's clock and real time together.
fn settle(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
    what: &str,
    ready: impl Fn(&Studio) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if view.read_with(cx, |studio, _| ready(studio)) {
            return;
        }
        let state = view.read_with(cx, |studio, _| {
            format!(
                "{:?}; messages {:?} / {:?}",
                studio.scene, studio.message, studio.upload.message
            )
        });
        assert!(Instant::now() < deadline, "{what}: {state}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const INSPECTORS: [&str; 3] = ["object-panel", "layer-panel", "machine-panel"];

/// Whichever of Object, Layer and Machine is in front.
fn inspector(cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    cx.run_until_parked();
    INSPECTORS.into_iter().find_map(|id| cx.debug_bounds(id))
}

/// Where `selector` is, opening the panel of the right row that holds it
/// if needed and scrolling the panel to it.
fn bounds(cx: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
    cx.run_until_parked();
    // GPUI looks selectors up by `&'static str`; leaking a test's few is fine.
    let selector: &'static str = Box::leak(selector.into());
    if cx.debug_bounds(selector).is_some() {
        return scrolled_bounds(cx, selector);
    }
    for tab in ["panel-tab-layer", "panel-tab-object", "panel-tab-machine"] {
        if let Some(at) = cx.debug_bounds(tab) {
            cx.simulate_click(at.center(), Modifiers::none());
            cx.run_until_parked();
            if cx.debug_bounds(selector).is_some() {
                return scrolled_bounds(cx, selector);
            }
        }
    }
    panic!("{selector} is not on screen")
}

/// Where `selector` is, after scrolling its panel until it shows.
/// Anything outside those panels stays where it is.
fn scrolled_bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    for _ in 0..40 {
        let found = cx.debug_bounds(selector).expect("still on screen");
        let Some(panel) = INSPECTORS
            .into_iter()
            .filter_map(|id| cx.debug_bounds(id))
            .filter(|panel| (panel.left()..=panel.right()).contains(&found.center().x))
            // Of two stacked panels, the lowest that starts above it.
            .reduce(|a, b| {
                let (high, low) = if a.top() <= b.top() { (a, b) } else { (b, a) };
                if low.top() <= found.center().y {
                    low
                } else {
                    high
                }
            })
        else {
            return found;
        };
        let (at, below) = (found.center(), found.center().y >= panel.bottom());
        if at.x < panel.left() || at.x > panel.right() || !(below || at.y < panel.top()) {
            return found;
        }
        cx.simulate_event(gpui::ScrollEvent {
            position: panel.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(if below { -60. } else { 60. }))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
        if cx.debug_bounds(selector) == Some(found) {
            return found;
        }
    }
    panic!("{selector} can't be scrolled to")
}

fn center(cx: &mut VisualTestContext, selector: &str) -> Point<Pixels> {
    bounds(cx, selector).center()
}

/// Scrolls the list `list` until `item` is inside it.
fn scroll_into_view(cx: &mut VisualTestContext, list: &str, item: &str) {
    for _ in 0..40 {
        let (outer, inner) = (bounds(cx, list), bounds(cx, item));
        if inner.bottom() <= outer.bottom() {
            return;
        }
        cx.simulate_event(gpui::ScrollEvent {
            position: outer.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-60.))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
    }
    panic!("{item} never scrolled into {list}");
}
fn hover(cx: &mut VisualTestContext, selector: &str) {
    let at = center(cx, selector);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.run_until_parked();
}
fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = center(cx, selector);
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// Window position of a bed point in millimetres.
fn bed_point(cx: &mut VisualTestContext, view: &Entity<Studio>, mm: (f32, f32)) -> Point<Pixels> {
    let layout = view
        .read_with(cx, |studio, _| {
            drawing_ui::current_layout(&studio.drawing_layout)
        })
        .expect("bed laid out");
    point(
        px(layout.origin.0 + mm.0 * layout.scale),
        px(layout.origin.1 + mm.1 * layout.scale),
    )
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    press_and_move(cx, from, to, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// Like `drag`, with one more move once the drag has drawn its drop zones.
fn panel_drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    press_and_move(cx, from, to, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// Presses at `from` and moves to `to` with `modifiers` held, without releasing.
fn press_and_move(
    cx: &mut VisualTestContext,
    from: Point<Pixels>,
    to: Point<Pixels>,
    modifiers: Modifiers,
) {
    cx.simulate_mouse_move(from, None, modifiers);
    cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
    let mid = point((from.x + to.x) / 2., (from.y + to.y) / 2.);
    cx.simulate_mouse_move(mid, MouseButton::Left, modifiers);
    cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
    cx.run_until_parked();
}

fn draw_rectangle(cx: &mut VisualTestContext, view: &Entity<Studio>) {
    click(cx, "rail-6");
    click(cx, "shape-menu-rectangle");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.drawing.tool),
        Tool::Rectangle
    );
    // Below the floating selection toolbar, which may cover the bed's top
    // edge while a text is selected.
    let from = bed_point(cx, view, (20., 130.));
    let to = bed_point(cx, view, (60., 150.));
    drag(cx, from, to);
    settle(cx, view, "rectangle accepted", |studio| {
        !studio.document.shapes.is_empty()
    });
}

#[gpui::test]
fn the_tools_move_by_their_grip_and_selecting_never_moves_the_bed(cx: &mut TestAppContext) {
    use lasercraft::panels::{Toolbar, ToolbarPlace};
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    cx.run_until_parked();
    // No strip over the canvas, whatever is selected.
    assert!(cx.debug_bounds("top-strip").is_none());
    let canvas = bounds(cx, "canvas-area");
    let bed_before = bed_point(cx, &view, (0., 0.));
    draw_rectangle(cx, &view);
    bounds(cx, "object-actions");
    assert_eq!(bed_point(cx, &view, (0., 0.)), bed_before);
    assert_eq!(bounds(cx, "canvas-area"), canvas);
    click(cx, "rail-0");
    let blank = bed_point(cx, &view, (200., 250.));
    cx.simulate_click(blank, Modifiers::none());
    settle(cx, &view, "nothing selected", |studio| {
        studio.selection.observed.targets.is_empty()
    });
    assert!(cx.debug_bounds("object-actions").is_none());
    assert_eq!(bed_point(cx, &view, (0., 0.)), bed_before);

    // Dragging the tools' grip to the right edge docks them there; to the
    // top band, into the top strip.
    let grip = center(cx, "grip-tools");
    let window = bounds(cx, "canvas-area");
    panel_drag(cx, grip, point(px(1590.), window.center().y));
    let place = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| s.panels.toolbars.get(Toolbar::Tools))
    };
    assert_eq!(place(cx), ToolbarPlace::Right);
    assert!(bounds(cx, "tools-toolbar").left() > bounds(cx, "canvas-area").right());
    let grip = center(cx, "grip-tools");
    let top = bounds(cx, "canvas-area").top();
    panel_drag(cx, grip, point(px(800.), top + px(10.)));
    assert_eq!(place(cx), ToolbarPlace::Top);
    assert!(bounds(cx, "tools-toolbar").bottom() <= bounds(cx, "canvas-area").top());
    // The shape menu opens below its button in the strip.
    click(cx, "rail-6");
    assert!(bounds(cx, "shape-menu").top() >= bounds(cx, "rail-6").bottom());
}

/// The Object tab starts with the actions that fit the selection, on one row, and
/// nothing greyed.
#[gpui::test]
fn the_object_tab_starts_with_the_actions_that_fit_the_selection(cx: &mut TestAppContext) {
    use lasercraft::composition::SelectionTarget as T;
    use lasercraft::panels::Preset;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids = [20., 60.].map(|x| handle.add_rectangle(x, 30., 60., 20.).unwrap());
    settle(cx, &view, "two rectangles", |s| {
        s.document.shapes.len() == 2
    });
    let shown = |cx: &mut VisualTestContext| -> Vec<&'static str> {
        cx.run_until_parked();
        let mut found: Vec<_> = [
            "object-Arrange",
            "object-Align",
            "object-Reflect",
            "object-Offset",
            "object-Combine",
            "object-Compound",
            "composition-primary",
        ]
        .into_iter()
        .filter_map(|id| Some((cx.debug_bounds(id)?, id)))
        .collect();
        found.sort_by(|a, b| a.0.left().partial_cmp(&b.0.left()).unwrap());
        let panel = inspector(cx).unwrap();
        for (button, id) in &found {
            assert_eq!(button.top(), found[0].0.top(), "{id} is on the row");
            assert!(button.right() <= panel.right(), "{id}: {button:?}");
        }
        found.into_iter().map(|(_, id)| id).collect()
    };
    click_object(cx, &view, ids[0]);
    assert_eq!(
        shown(cx),
        [
            "object-Arrange",
            "object-Align",
            "object-Reflect",
            "object-Offset"
        ]
    );
    // Under the title, and above the position.
    let row = bounds(cx, "object-actions");
    assert!(row.top() >= bounds(cx, "object-tab-title").bottom() - px(1.));
    assert!(row.bottom() <= bounds(cx, "transform-input-0").top());

    // By keyboard, from the first field back to the row.
    let opened = (1..20).any(|steps| {
        click(cx, "transform-input-0");
        cx.update(|window, cx| (0..steps).for_each(|_| window.focus_prev(cx)));
        press(cx, "enter");
        let menu = view.read_with(cx, |s, _| s.editor_menu);
        if menu.is_some_and(|menu| menu != super::EditorMenu::Arrange) {
            press(cx, "escape");
        }
        menu == Some(super::EditorMenu::Arrange)
    });
    assert!(opened);
    press(cx, "escape");
    view.update(cx, |s, cx| {
        s.offset_dialog = None;
        cx.notify();
    });

    // The Offset settings open right there, and go with the selection.
    click(cx, "object-Offset");
    let settings = bounds(cx, "action-settings");
    assert!(settings.top() >= row.bottom());
    assert!(settings.right() <= inspector(cx).unwrap().right());
    action(
        &handle,
        "select_targets",
        json!({"targets": [], "change": "replace"}),
    );
    settle(cx, &view, "nothing selected", |s| {
        s.selection.observed.targets.is_empty()
    });
    cx.run_until_parked();
    view.read_with(cx, |s, _| assert!(s.offset_dialog.is_none()));

    let both = ids.map(|id| T::Shape { id });
    action(
        &handle,
        "select_targets",
        json!({"targets": both, "change": "replace"}),
    );
    settle(cx, &view, "both selected", |s| s.combine_enabled());
    assert_eq!(
        shown(cx),
        [
            "object-Align",
            "object-Arrange",
            "object-Reflect",
            "object-Offset",
            "object-Combine",
            "object-Compound",
            "composition-primary",
        ]
    );
    // The narrowest panel keeps them all inside.
    view.update(cx, |s, cx| {
        s.set_panel_layout(Preset::Compact.layout(), cx);
        cx.notify();
    });
    cx.run_until_parked();
    let panel = inspector(cx).unwrap();
    for id in ["object-Align", "object-Compound", "composition-primary"] {
        assert!(bounds(cx, id).right() <= panel.right(), "{id}");
    }
}

/// The row on the right can't be closed while designing: not by a button, its
/// shortcut or a saved layout. In the Run workspace its panels come and go.
#[gpui::test]
fn the_right_row_stays_open_while_designing(cx: &mut TestAppContext) {
    use lasercraft::panels::{Dock, Panel, RIGHT_ROW, Workspace};
    let (view, cx) = open(cx, Studio::new());
    let visible =
        |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.panels.is_visible(Panel::Object));
    bounds(cx, "panel-close-objects");
    let dock = bounds(cx, "dock-right");
    let mut left = dock.left();
    for panel in RIGHT_ROW {
        let id = panel.id();
        let tab = bounds(cx, &format!("panel-tab-{id}"));
        assert!(tab.left() >= left && tab.right() <= dock.right(), "{id}");
        left = tab.right();
        click(cx, &format!("panel-tab-{id}"));
        let close: &'static str = format!("panel-close-{id}").leak();
        assert!(cx.debug_bounds(close).is_none(), "{id}");
        let rail: &'static str = format!("activity-{id}").leak();
        assert!(cx.debug_bounds(rail).is_none(), "{id}");
        view.update(cx, |s, cx| s.set_panel_open(panel, false, cx));
        view.read_with(cx, |s, _| assert!(s.panels.is_visible(panel), "{id}"));
    }
    cx.simulate_keystrokes("ctrl-alt-b");
    assert!(visible(cx));
    cx.simulate_keystrokes("ctrl-alt-b");
    assert!(visible(cx));
    view.read_with(cx, |s, _| {
        assert_eq!(s.panels.open_tabs(Dock::Right, 0), RIGHT_ROW);
    });

    view.update(cx, |s, cx| {
        s.set_workspace(Workspace::Run, cx);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!visible(cx));
    bounds(cx, "run-panel");
    view.update(cx, |s, cx| s.set_panel_open(Panel::Object, true, cx));
    assert!(visible(cx));
    view.update(cx, |s, cx| s.set_panel_open(Panel::Object, false, cx));
    assert!(!visible(cx));

    // A path's nodes edited from there open their controls.
    let handle = view.read_with(cx, |s, _| s.handle.clone());
    let path = handle
        .add_path(vec![
            lasercraft::model::Point { x: 100., y: 100. },
            lasercraft::model::Point { x: 120., y: 100. },
            lasercraft::model::Point { x: 120., y: 130. },
        ])
        .unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets": [{"kind": "shape", "id": path}], "change": "replace"}),
    );
    settle(cx, &view, "path selected", |s| s.node_editable().is_some());
    view.update_in(cx, |s, window, cx| s.open_node_edit(window, cx));
    settle(cx, &view, "the panel opens", |s| {
        s.panels.is_visible(Panel::Object)
    });
    bounds(cx, "node-toolbar");
}

/// A text typed on the canvas: its field, Done and its messages stay above Object,
/// Layer and Machine, and typing goes on with these in windows of their own. The
/// menus of Object open in its window.
#[gpui::test]
fn a_text_is_typed_whatever_the_right_row_shows(cx: &mut TestAppContext) {
    use lasercraft::panels::Panel;
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    show_tab(cx, "machine");
    let start = |cx: &mut VisualTestContext| {
        click(cx, "rail-5");
        let at = bed_point(cx, &view, (150., 150.));
        cx.simulate_click(at, Modifiers::none());
        settle(cx, &view, "a text draft", |s| s.text_creation.active);
        cx.run_until_parked();
    };
    let typed = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, cx| {
            let input = s.text_content_input.as_ref().unwrap();
            input.read(cx).value().to_string()
        })
    };
    start(cx);
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("one");
    assert_eq!(typed(cx), "one");
    bounds(cx, "text-options");
    for tab in ["layer", "machine", "object"] {
        show_tab(cx, tab);
        bounds(cx, "text-create-accept");
        bounds(cx, "text-draft-0");
    }
    click(cx, "text-create-cancel");
    settle(cx, &view, "cancelled", |s| !s.text_creation.active);

    // Run order in front: the text is typed all the same.
    click(cx, "panel-tab-run_order");
    assert!(inspector(cx).is_none());
    for panel in ["layer", "machine", "object"] {
        click(cx, &format!("panel-tab-{panel}"));
        click(cx, &format!("panel-window-{panel}"));
    }
    settle(cx, &view, "its own window", |s| {
        (s.panel_windows.get(&Panel::Object)).is_some_and(Option::is_some)
    });
    assert!(inspector(cx).is_none());
    start(cx);
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("two");
    assert_eq!(typed(cx), "two");
    let handle = view.read_with(cx, |s, _| s.panel_windows[&Panel::Object].unwrap());
    let mut own = VisualTestContext::from_window(handle, cx);
    own.run_until_parked();
    click(&mut own, "text-create-cancel");
    settle(cx, &view, "cancelled from the window", |s| {
        !s.text_creation.active
    });
    cx.simulate_keystrokes("secondary-a");
    settle(cx, &view, "selected", |s| {
        s.selection.observed.targets.len() == 1
    });
    own.run_until_parked();
    click(&mut own, "object-Align");
    bounds(&mut own, "editor-menu-align-top");
    cx.run_until_parked();
    assert!(cx.debug_bounds("editor-menu-align-top").is_none());
}

#[gpui::test]
fn open_recent_entries_are_removed_by_their_button_delete_and_clear(cx: &mut TestAppContext) {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("target/ui-recents-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("library.sqlite3");
    let mut paths = Vec::new();
    for name in ["c", "b", "a"] {
        let file = dir.join(format!("{name}.lcraft"));
        std::fs::write(&file, b"test").unwrap();
        paths =
            lasercraft::application_storage::remember_project(&db, file.to_str().unwrap()).unwrap();
    }
    let mut studio = Studio::new();
    studio.recent_projects = paths.clone();
    studio.recent_database = Some(db.clone());
    let (view, cx) = open(cx, studio);
    let stored = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        lasercraft::application_storage::recent_projects(&db).unwrap()
    };

    // The × on the hovered entry removes it and leaves the menu open.
    click(cx, "menubar-file");
    hover(cx, "editor-menu-submenu-recents");
    hover(cx, "editor-menu-recent-1");
    click(cx, "recent-remove-1");
    let left = vec![paths[0].clone(), paths[2].clone()];
    assert_eq!(view.read_with(cx, |s, _| s.recent_projects.clone()), left);
    assert!(view.read_with(cx, |s, _| s.editor_menu.is_some()));
    settle(cx, &view, "removal saved", |_| {
        lasercraft::application_storage::recent_projects(&db).unwrap() == left
    });

    // Delete removes the highlighted entry.
    hover(cx, "editor-menu-recent-0");
    cx.simulate_keystrokes("delete");
    assert_eq!(
        view.read_with(cx, |s, _| s.recent_projects.clone()),
        [paths[2].clone()]
    );
    assert_eq!(stored(cx), [paths[2].clone()]);

    // Clear recent empties the list and closes the menu.
    click(cx, "editor-menu-recent-clear");
    assert!(view.read_with(cx, |s, _| s.recent_projects.is_empty()));
    assert!(view.read_with(cx, |s, _| s.editor_menu.is_none()));
    assert!(stored(cx).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn project_tabs_get_their_own_row_or_share_the_menu_bar(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let strip = bounds(cx, "canvas-area").top();
    let menus = bounds(cx, "menubar-file");
    let tabs = bounds(cx, "project-tabs");
    assert!(tabs.top() >= menus.bottom(), "{tabs:?} {menus:?}");
    assert!(tabs.bottom() <= strip);

    view.update_in(cx, |s, window, cx| {
        s.perform_action(lasercraft::keymap::Action::TabsBesideMenus, window, cx);
    });
    settle(cx, &view, "tabs beside the menus", |s| {
        s.panels.toolbars.tabs_beside_menus
    });
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let menus = bounds(cx, "menubar-file");
    let tabs = bounds(cx, "project-tabs");
    assert_eq!(tabs.top(), menus.top());
    assert!(tabs.left() >= menus.right());
    // The workspace moves up into the row the tabs gave back.
    assert!(bounds(cx, "canvas-area").top() < strip);
}

#[gpui::test]
fn objects_rows_switch_output_without_changing_the_selection(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    click(cx, "rail-0");
    let blank = bed_point(cx, &view, (200., 250.));
    cx.simulate_click(blank, Modifiers::none());
    settle(cx, &view, "nothing selected", |studio| {
        studio.selection.observed.targets.is_empty()
    });
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let output = |studio: &Studio| {
        studio
            .document
            .output_enabled(lasercraft::output::OutputScope::PRIMARY, id)
    };
    assert!(view.read_with(cx, |studio, _| output(studio)));
    let toggle = format!("object-output-Shape {{ id: {id} }}");
    click(cx, &toggle);
    settle(cx, &view, "output off", |studio| !output(studio));
    assert!(view.read_with(cx, |studio, _| studio.selection.observed.targets.is_empty()));
    click(cx, &toggle);
    settle(cx, &view, "output on", output);
}

/// Every way to Move head leads to its section in the machine's settings,
/// whichever panel holds them, and scrolls it into view.
#[gpui::test]
fn move_head_openers_lead_to_its_section(cx: &mut TestAppContext) {
    use lasercraft::panels::{Panel, Workspace};
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let shown = |cx: &mut VisualTestContext, panel: &'static str| {
        cx.run_until_parked();
        let panel = cx.debug_bounds(panel).expect("the panel is open");
        for id in ["jog-up", "jog-left", "home-device", "jog-down", "jog-note"] {
            let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id}"));
            assert!(
                at.top() >= panel.top() && at.bottom() <= panel.bottom(),
                "{id}: {at:?} in {panel:?}"
            );
        }
    };
    for height in [740., 560.] {
        cx.simulate_resize(size(px(800.), px(height)));
        // Another tab, the Machine tab scrolled away, then another panel
        // in front.
        click(cx, "panel-tab-object");
        assert!(cx.debug_bounds("jog-left").is_none());
        click(cx, "jog-button");
        shown(cx, "machine-panel");
        view.update(cx, |studio, cx| {
            studio
                .inspector_scroll(Panel::Machine)
                .set_offset(point(px(0.), px(-10_000.)));
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "menubar-device");
        click(cx, "editor-menu-device.move_head");
        shown(cx, "machine-panel");
        view.update(cx, |studio, cx| {
            studio.set_panel_open(Panel::RunOrder, true, cx);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("jog-left").is_none());
        click(cx, "jog-button");
        shown(cx, "machine-panel");
    }
    click(cx, "jog-step-50");
    assert_eq!(view.read_with(cx, |studio, _| studio.jog_step_mm), 50.);

    // In the Run workspace it is in the Run panel, even when that was closed.
    view.update(cx, |studio, cx| studio.set_workspace(Workspace::Run, cx));
    cx.run_until_parked();
    for open in [true, false] {
        view.update(cx, |studio, cx| {
            studio.set_panel_open(Panel::Run, open, cx);
            cx.notify();
        });
        click(cx, "jog-button");
        shown(cx, "run-panel");
        assert!(inspector(cx).is_none());
    }
}

#[gpui::test]
fn editor_follows_published_snapshots_without_the_poll_clock(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    // Exact moves: nothing snaps.
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(&handle, "set_snapping", json!({"objects": false}));
    settle(cx, &view, "snapping off", |studio| {
        !studio.snap_aids.snapping.objects
    });
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    // An attached client edits on another thread; the editor subscription
    // installs the snapshot without any poll tick (the clock never advances).
    let id = std::thread::spawn(move || handle.add_rectangle(10., 10., 20., 20.).unwrap())
        .join()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while view.read_with(cx, |studio, _| studio.document.shapes.len()) != 1 {
        assert!(
            Instant::now() < deadline,
            "editor did not follow the snapshot"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.document.shapes[0].id(), id);
        assert_eq!(studio.metadata, studio.handle.metadata());
    });
}

#[cfg(unix)]
#[gpui::test]
fn undo_queued_behind_a_busy_engine_applies_without_the_poll_clock(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    // Exact moves: nothing snaps.
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(&handle, "set_snapping", json!({"objects": false}));
    settle(cx, &view, "snapping off", |studio| {
        !studio.snap_aids.snapping.objects
    });
    view.update(cx, |studio, _| {
        studio.handle.add_rectangle(10., 10., 20., 20.).unwrap();
        studio.refresh();
    });
    let held = view.read_with(cx, |studio, _| crate::tests::hold_selection_session(studio));
    cx.simulate_keystrokes("secondary-z");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Undo is waiting…");
        assert_eq!(studio.document.shapes.len(), 1);
    });
    crate::tests::release_selection_session(held);
    // The engine applies the queued Undo once the lock is free and its
    // completion wakes the view; the poll clock never advances.
    let deadline = Instant::now() + Duration::from_secs(10);
    while view.read_with(cx, |studio, _| studio.queued_history.is_some()) {
        assert!(Instant::now() < deadline, "queued Undo never applied");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    view.read_with(cx, |studio, _| {
        assert!(studio.document.shapes.is_empty());
        assert!(studio.message.is_empty(), "{}", studio.message);
    });
}

/// Runs the view until `done` holds without advancing the poll clock: only
/// engine publications and command completions wake it.
fn until_published(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
    what: &str,
    done: impl Fn(&Studio) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |studio, _| done(studio)) {
        assert!(Instant::now() < deadline, "{what}");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn preferences_follow_published_snapshots_without_the_poll_clock(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    std::thread::spawn(move || {
        action(&handle, "set_display_units", json!({"display_units": "in"}));
        action(&handle, "set_snapping", json!({"objects": false}));
    })
    .join()
    .unwrap();
    until_published(cx, &view, "preferences never followed", |studio| {
        studio.display_units == lasercraft::app_preferences::DisplayUnits::In
            && !studio.snap_aids.snapping.objects
    });
}

#[cfg(unix)]
#[gpui::test]
fn pen_begun_behind_a_busy_engine_applies_without_the_poll_clock(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-6");
    click(cx, "shape-menu-vector");
    let held = view.read_with(cx, |studio, _| crate::tests::hold_selection_session(studio));
    let first = bed_point(cx, &view, (20., 20.));
    cx.simulate_click(first, Modifiers::none());
    // The path waits for the editor; the press places no point meanwhile.
    view.read_with(cx, |studio, _| {
        assert!(studio.pen.draft.is_none());
        assert_eq!(studio.queued_edits.len(), 1);
        assert_eq!(studio.message, "Waiting for the editor…");
    });
    crate::tests::release_selection_session(held);
    until_published(cx, &view, "queued pen path never began", |studio| {
        studio.queued_edits.is_empty() && studio.pen.draft.is_some()
    });
    cx.simulate_click(first, Modifiers::none());
    until_published(cx, &view, "pen point never placed", |studio| {
        studio
            .pen
            .draft
            .as_ref()
            .is_some_and(|d| d.nodes.len() == 1)
    });
}

#[gpui::test]
fn window_close_finishes_its_workspace_save_without_the_poll_clock(cx: &mut TestAppContext) {
    let database = crate::tests::test_path("sqlite3");
    let mut studio = Studio::new();
    studio.recent_database = Some(database.clone());
    let (view, cx) = open(cx, studio);
    // Closing the window starts the workspace save; the end of its thread,
    // not a poll tick, resumes the close.
    let closed = view.update(cx, |studio, cx| {
        let closed = studio.request_workspace_close(cx);
        cx.notify();
        closed
    });
    assert!(!closed);
    view.read_with(cx, |studio, _| {
        assert!(studio.workspace_save_result.is_some())
    });
    until_published(cx, &view, "close never resumed", |studio| {
        !studio.workspace_close_requested
    });
    view.read_with(cx, |studio, _| {
        assert!(studio.workspace_save_result.is_none());
        assert!(studio.message.is_empty(), "{}", studio.message);
    });
    lasercraft::application_storage::saved_workspace(&database).unwrap();
    let _ = std::fs::remove_file(database);
}

#[cfg(unix)]
#[gpui::test]
fn sheet_add_queued_behind_a_busy_engine_applies_without_the_poll_clock(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let held = view.read_with(cx, |studio, _| crate::tests::hold_selection_session(studio));
    click(cx, "sheet-add");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Waiting to change sheet…");
    });
    crate::tests::release_selection_session(held);
    until_published(cx, &view, "queued sheet Add never applied", |studio| {
        studio.metadata.active_sheet_id != 1
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
        assert!(studio.message.is_empty(), "{}", studio.message);
    });
}

#[cfg(unix)]
#[gpui::test]
fn numeric_apply_queued_behind_a_busy_engine_applies_without_the_poll_clock(
    cx: &mut TestAppContext,
) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let held = view.read_with(cx, |studio, _| crate::tests::hold_selection_session(studio));
    click(cx, "transform-input-0");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("80");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Applying geometry…");
        assert!(studio.queued_transform.is_some());
    });
    crate::tests::release_selection_session(held);
    until_published(cx, &view, "queued numeric Apply never applied", |studio| {
        studio.queued_transform.is_none()
    });
    view.read_with(cx, |studio, _| {
        assert!((studio.document.shapes[0].bounds().0 - 80.).abs() < 1e-6);
        assert_eq!(studio.message, "Geometry updated");
    });
}

#[gpui::test]
fn draws_a_rectangle_with_the_pointer(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let shapes = view.read_with(cx, |studio, _| studio.handle.document().shapes);
    let [Shape::Rectangle { width, height, .. }] = shapes.as_slice() else {
        panic!("expected one rectangle, got {shapes:?}");
    };
    // The pointer lands on whole pixels, so allow a pixel of rounding.
    assert!((width - 40.).abs() < 1.5, "width {width}");
    assert!((height - 20.).abs() < 1.5, "height {height}");

    // A larger window fits the bed larger; the drawn rectangle stays put.
    let scale = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            drawing_ui::current_layout(&studio.drawing_layout).map(|layout| layout.scale)
        })
    };
    let before = scale(cx).unwrap();
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.run_until_parked();
    assert!(scale(cx).unwrap() > before);
    assert_eq!(
        view.read_with(cx, |studio, _| studio.handle.document().shapes),
        shapes
    );
}

#[gpui::test]
fn places_text_and_types_into_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    assert!(view.read_with(cx, |studio, _| studio.text_armed.is_some()));
    let at = bed_point(cx, &view, (50., 50.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "text draft open", |studio| {
        studio.text_creation.active && studio.text_creation.origin.is_some()
    });
    // The draft starts as a sample label; replace it as a user would.
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("Hi there");
    // Escape leaves the field and accepts the label, as in the app.
    cx.simulate_keystrokes("escape");
    settle(cx, &view, "text accepted", |studio| {
        !studio.text_creation.active && !studio.document.shapes.is_empty()
    });
    let shapes = view.read_with(cx, |studio, _| studio.handle.document().shapes);
    let [Shape::Text { spec, .. }] = shapes.as_slice() else {
        panic!("expected one text label, got {shapes:?}");
    };
    assert_eq!(spec.text, "Hi there");
}

#[gpui::test]
fn adds_a_qr_code_and_edits_it_into_a_barcode(cx: &mut TestAppContext) {
    use lasercraft::code::CodeKind;
    let (view, cx) = open(cx, Studio::new());
    let code = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            match studio.handle.document().shapes.as_slice() {
                [Shape::Code { spec, .. }] => Some(spec.clone()),
                _ => None,
            }
        })
    };
    click(cx, "rail-7");
    settle(cx, &view, "code added and selected", |studio| {
        studio.selected_code().is_some()
    });
    assert_eq!(code(cx).unwrap().kind, CodeKind::Qr);
    // Engraved solid so it scans, whatever new artwork defaults to.
    view.read_with(cx, |studio, _| {
        let document = studio.handle.document();
        assert_eq!(
            document.vector_operation(document.shapes[0].id()),
            Some(lasercraft::material_context::VectorOperation::Fill)
        );
    });
    // Type new data and press Enter, in the panel rather than the toolbar.
    let panel = inspector(cx).unwrap();
    for selector in ["code-kind-0", "code-kind-4", "code-data", "code-invert"] {
        let control = bounds(cx, selector);
        assert!(
            control.left() >= panel.left() && control.right() <= panel.right(),
            "{selector}: {control:?} {panel:?}"
        );
    }
    click(cx, "code-data");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("400638133393");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "data applied", |studio| {
        studio
            .selected_code()
            .is_some_and(|(_, spec)| spec.data == "400638133393")
    });
    click(cx, "code-kind-3");
    settle(cx, &view, "kind applied", |studio| {
        studio
            .selected_code()
            .is_some_and(|(_, spec)| spec.kind == CodeKind::Ean13)
    });
    // EAN-8 refuses 12 digits and says why; the code stays as it was.
    click(cx, "code-kind-4");
    settle(cx, &view, "refusal shown", |studio| {
        studio.message.contains("EAN-8 can't encode")
    });
    assert_eq!(code(cx).unwrap().kind, CodeKind::Ean13);
    // The same digits as a Data Matrix, then as a UPC-A they don't fit.
    click(cx, "code-kind-5");
    settle(cx, &view, "data matrix", |studio| {
        studio
            .selected_code()
            .is_some_and(|(_, spec)| spec.kind == CodeKind::DataMatrix)
    });
    click(cx, "code-kind-6");
    settle(cx, &view, "UPC-A refused", |studio| {
        studio.message.contains("UPC-A can't encode")
    });
    assert_eq!(code(cx).unwrap().kind, CodeKind::DataMatrix);
    click(cx, "code-invert");
    settle(cx, &view, "inverted", |studio| {
        studio.selected_code().is_some_and(|(_, spec)| spec.invert)
    });
}

/// Both arc tools: clicks place the points, snapping to artwork; the Object
/// tab shows the radius and angle, and typed ones are held.
#[gpui::test]
fn arcs_are_drawn_by_clicks_and_typed_values(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    draw_rectangle(cx, &view);
    let shapes = |studio: &Studio| studio.document.shapes.len();
    let box_of = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            studio.document.shapes.last().unwrap().bounds()
        })
    };
    let hover_bed = |cx: &mut VisualTestContext, mm: (f32, f32)| {
        let at = bed_point(cx, &view, mm);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
        at
    };
    let click_bed = |cx: &mut VisualTestContext, mm: (f32, f32)| {
        let at = hover_bed(cx, mm);
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };
    let field = |cx: &mut VisualTestContext, angle: bool| -> f64 {
        view.update(cx, |studio, cx| {
            let text = studio.arc_field_text(angle, cx);
            text.parse().unwrap_or(f64::NAN)
        })
    };
    click(cx, "rail-6");
    click(cx, "shape-menu-arc");
    bounds(cx, "arc-step");
    // Near the rectangle's corners (60, 130) and (60, 150): both ends snap.
    click_bed(cx, (60.6, 130.5));
    click_bed(cx, (60.6, 149.5));
    hover_bed(cx, (70., 140.));
    assert!((field(cx, false) - 10.).abs() < 0.3);
    assert!((field(cx, true) - 180.).abs() < 3.);
    // Escape drops the points and keeps the tool.
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Arc cancelled");
        assert_eq!(studio.drawing.tool, Tool::Arc);
        assert_eq!(shapes(studio), 1);
    });
    click_bed(cx, (60.6, 130.5));
    click_bed(cx, (60.6, 149.5));
    // A held radius too short for the ends is refused, then one that fits.
    hover_bed(cx, (64., 140.));
    click(cx, "arc-radius");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("5");
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "The radius must be at least 10.00 mm to reach both ends"
        );
        assert_eq!(shapes(studio), 1);
    });
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("12.5");
    cx.run_until_parked();
    // Ends 20 mm apart on a 12.5 mm circle: 106.26°, 5 mm deep.
    assert!((field(cx, true) - 106.26).abs() < 0.01);
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "arc drawn", |studio| shapes(studio) == 2);
    let (x, y, w, h) = box_of(cx);
    for (got, want) in [(x, 60.), (y, 130.), (w, 5.), (h, 20.)] {
        assert!((got - want).abs() < 1e-3, "{got} {want}");
    }

    click(cx, "rail-6");
    click(cx, "shape-menu-arc-centre");
    click_bed(cx, (150., 150.));
    click_bed(cx, (180., 150.));
    for at in [(150., 180.), (120., 150.), (150., 120.)] {
        hover_bed(cx, at);
    }
    let (radius, angle) = (field(cx, false), field(cx, true));
    assert!((radius - 30.).abs() < 1. && (angle - 270.).abs() < 3.);
    click(cx, "arc-angle");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("-90");
    cx.run_until_parked();
    // The held angle stays while the pointer moves; the click draws it.
    click_bed(cx, (120., 170.));
    settle(cx, &view, "arc from centre", |studio| shapes(studio) == 3);
    let (_, y, w, h) = box_of(cx);
    assert!((w - radius).abs() < 0.1 && (h - radius).abs() < 0.1);
    assert!(y < 125., "anticlockwise, over the top: {y}");
    view.read_with(cx, |studio, _| assert_eq!(studio.message, "Arc created"));
    // The next arc starts from the pointer, not from the typed angle.
    click_bed(cx, (150., 230.));
    click_bed(cx, (180., 230.));
    hover_bed(cx, (150., 260.));
    assert!((field(cx, true) - 90.).abs() < 3.);
    // Another tool ends it.
    click(cx, "rail-0");
    assert!(cx.debug_bounds("arc-step").is_none());
    assert_eq!(view.read_with(cx, |studio, _| shapes(studio)), 3);
}

/// The Object tab holds the options of a line, a path and a group.
#[gpui::test]
fn the_object_tab_shows_line_path_and_group_options(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let select = |cx: &mut VisualTestContext, targets: serde_json::Value| {
        let wanted = targets.as_array().unwrap().len();
        action(
            &handle,
            "select_targets",
            json!({"targets":targets,"change":"replace"}),
        );
        let epoch = handle.editor().vector.selection_epoch;
        settle(cx, &view, "selected", |s| {
            s.selection.observed.targets.len() == wanted && s.selection.observed.epoch == epoch
        });
    };
    let shape = |id: u64| json!({"kind":"shape","id":id});
    let line = action(
        &handle,
        "create_line",
        json!({"start":{"x":50,"y":60},"end_point":{"x":30,"y":40},
            "expected_selection_epoch":handle.editor().vector.selection_epoch}),
    )["id"]
        .as_u64()
        .unwrap();
    select(cx, json!([shape(line)]));
    let measure = |s: &Studio| {
        s.document
            .shapes
            .iter()
            .find(|s| s.id() == line)
            .unwrap()
            .line_measure()
            .unwrap()
    };
    let type_into = |cx: &mut VisualTestContext, selector: &str, value: &str| {
        click(cx, selector);
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    type_into(cx, "line-length", "20");
    settle(cx, &view, "length", |s| (measure(s).0 - 20.).abs() < 1e-9);
    type_into(cx, "line-angle", "-45");
    settle(cx, &view, "angle", |s| (measure(s).1 + 45.).abs() < 1e-9);
    let revision = handle.metadata().revision;
    type_into(cx, "line-length", "0");
    view.read_with(cx, |s, _| {
        assert_eq!(s.message, "Enter a line length above 0 mm");
        assert!((measure(s).0 - 20.).abs() < 1e-9);
    });
    // Leaving the refused text and coming back changes nothing.
    click(cx, "panel-tab-machine");
    click(cx, "line-angle");
    cx.simulate_keystrokes("enter");
    assert_eq!(handle.metadata().revision, revision);

    // A path says what it is and opens the node editor.
    let path = handle
        .add_path(vec![
            lasercraft::model::Point { x: 100., y: 100. },
            lasercraft::model::Point { x: 120., y: 100. },
            lasercraft::model::Point { x: 120., y: 130. },
        ])
        .unwrap();
    select(cx, json!([shape(path)]));
    assert!(cx.debug_bounds("line-length").is_none());
    bounds(cx, "path-facts");
    click(cx, "path-edit-nodes");
    assert!(view.read_with(cx, |s, _| s.pen.edit.is_some()));
    bounds(cx, "node-toolbar");
    view.update(cx, |s, _| s.finish_node_edit());

    action(
        &handle,
        "group_targets",
        json!({"targets":[shape(line), shape(path)]}),
    );
    settle(cx, &view, "grouped", |s| {
        matches!(
            s.selection.observed.targets.as_slice(),
            [lasercraft::composition::SelectionTarget::Group { .. }]
        )
    });
    bounds(cx, "group-count");
    click(cx, "composition-primary");
    settle(cx, &view, "ungrouped", |s| s.document.groups.is_empty());
}

fn action(handle: &SessionHandle, name: &str, args: serde_json::Value) -> serde_json::Value {
    let reply = handle.action(name, args, false);
    assert!(reply.ok, "{name}: {reply:?}");
    reply.result.unwrap_or_default()
}

/// A session connected to the in-memory simulator, with its trace directory
/// under the build directory (never /tmp).
fn connected_simulator(options: HarnessOptions) -> (Harness, SessionOwner, std::path::PathBuf) {
    let output = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))
        .join(format!(
            "ui-simulator-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
    let simulator = Harness::new_with_options(&output, options).unwrap();
    let pin: [u8; 32] = Sha256::digest(CERT).into();
    let owner = SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_connector_and_synthetic_loopback(
            None,
            simulator.connector(),
            SyntheticLoopbackCapability {
                address: "127.0.0.1:28900".parse().unwrap(),
                leaf_sha256: pin,
            },
        ),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap();
    // Fixture state, as in the native journeys; tests then use the window.
    let handle = owner.client();
    action(
        &handle,
        "configure_guest_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,
            "ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}", Sha256::digest(CERT)),
            "timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.,
            "firmware":"m1-ultra-workflow-1"}}),
    );
    action(
        &handle,
        "connect_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch}),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while handle.device_connection_snapshot().state != ConnectionState::Connected {
        assert!(Instant::now() < deadline, "simulator connection");
        std::thread::sleep(Duration::from_millis(5));
    }
    (simulator, owner, output)
}

/// The status read goes first when the position poll is due in the same tick;
/// side by side, the refused status read left "Checking status…" on screen.
#[gpui::test(iterations = 5)]
fn status_read_is_not_starved_by_the_position_poll(cx: &mut TestAppContext) {
    let (_simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "idle connection", |studio| {
        studio
            .handle
            .device()
            .connection
            .pending_operation
            .is_none()
    });
    let before = handle.device_runtime_snapshot().attempt_id;
    view.update(cx, |studio, cx| {
        studio.device_connection.state.runtime_request = None;
        studio.hardware_position_poll = Instant::now() - Duration::from_secs(1);
        studio.device_clock_tick(cx);
    });
    cx.run_until_parked();
    assert!(handle.device_runtime_snapshot().attempt_id > before);
    settle(cx, &view, "status", |studio| {
        studio.handle.device().runtime.last_success.is_some()
    });
    let _ = std::fs::remove_dir_all(output);
}

/// Opening Move head moves nothing. Tab then reaches the arrows and Enter
/// presses one; a refused move says why in the section, not under Distance.
#[gpui::test]
fn move_head_works_from_the_keyboard_and_explains_a_refusal(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let x = || {
        simulator.operator(json!({"action":"query"})).unwrap()["state"]["position_mm"]["X"]
            .as_f64()
            .unwrap()
    };
    let start = x();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "free", |studio| {
        studio.automatic_distance_blocker().is_none()
    });
    click(cx, "jog-button");
    press(cx, "enter");
    assert!(view.read_with(cx, |studio, _| !studio.jog_running()));
    assert_eq!(x(), start);
    // Up, down, left, then right.
    cx.update(|window, cx| (0..4).for_each(|_| window.focus_next(cx)));
    press(cx, "enter");
    settle(cx, &view, "moved", |studio| {
        !studio.jog_running() && (x() - start - 10.).abs() < 0.01
    });
    simulator
        .operator(json!({"action":"process_accessories","gap_closed":false,
            "drawer_closed":true,"heighten_present":false,"heighten_door_closed":true,
            "smoking_fan_present":true}))
        .unwrap();
    click(cx, "jog-right");
    settle(cx, &view, "refused", |studio| {
        studio.automatic_distance.head_failure().is_some()
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.automatic_distance.head_failure(),
            Some("Close the cover before moving the head.")
        );
        assert_eq!(studio.automatic_distance.measure_failure(), None);
    });
    assert!((x() - start - 10.).abs() < 0.01);
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Rapid jog clicks queue: five 10 mm clicks move the head 50 mm in total,
/// with no "finish first" refusal and no shift of the panel.
#[gpui::test]
fn rapid_jog_clicks_add_up_to_one_final_position(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let head =
        || simulator.operator(json!({"action":"query"})).unwrap()["state"]["position_mm"].clone();
    let start = head();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    click(cx, "menubar-device");
    click(cx, "editor-menu-device.move_head");
    click(cx, "jog-step-10");
    settle(cx, &view, "head position read", |studio| {
        studio.hardware_position.is_some()
    });
    let pad = bounds(cx, "jog-right");
    for _ in 0..5 {
        click(cx, "jog-right");
        // The device reports no position mid-move; the cross stays drawn.
        bounds(cx, "head-cross");
        assert_eq!(bounds(cx, "jog-right"), pad, "the pad never moves");
        view.read_with(cx, |studio, _| {
            assert!(
                !studio.message.contains("Finish the current action"),
                "{}",
                studio.message
            );
        });
    }
    settle(cx, &view, "queued jogs sent", |studio| {
        !studio.jog_running() && studio.jog_queue == (0.0, 0.0)
    });
    let end = head();
    let x = |v: &serde_json::Value| v["X"].as_f64().unwrap();
    assert!(
        (x(&end) - x(&start) - 50.0).abs() < 0.01,
        "{start} -> {end}"
    );
    assert_eq!(end["Y"], start["Y"]);
    // A jog that worked says nothing.
    view.read_with(cx, |studio, _| assert_eq!(studio.message, ""));
    // The red cross sits on the head's bed position (Y grows downwards from
    // the top-left corner), not clipped and not offset by the bed.
    settle(cx, &view, "head position read", |studio| {
        studio
            .hardware_position
            .as_ref()
            .is_some_and(|p| (p.xy[0] - x(&end)).abs() < 0.01)
    });
    let xy = view.read_with(cx, |studio, _| {
        studio.hardware_position.as_ref().unwrap().xy
    });
    let expected = bed_point(cx, &view, (xy[0] as f32, xy[1] as f32));
    let cross = center(cx, "head-cross");
    assert!(
        (cross.x - expected.x).abs() < px(1.5) && (cross.y - expected.y).abs() < px(1.5),
        "cross at {cross:?}, head at {expected:?}"
    );
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn processes_a_design_to_the_simulator(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    // Simulator mode, as `--simulator-profile` starts the app.
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    // Each Process entry prepares afresh, also after Back to the editor.
    let mut generations = Vec::new();
    for _ in 0..3 {
        click(cx, "process");
        // A drawn rectangle starts at 1% power, so Process first shows the tip.
        if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
            click(cx, "process-tip-continue");
        }
        settle(cx, &view, "Process review open", |studio| {
            studio.scene == Scene::Process
                && studio.upload.candidate.is_some()
                && !studio.upload.busy
        });
        let preview = view.read_with(cx, |studio, _| {
            action(&studio.handle, "get_prepared_preview", json!({}))
        });
        generations.push(preview["prepared_preview"]["generation"].clone());
        if generations.len() < 3 {
            click(cx, "process-back");
            settle(cx, &view, "back in the editor", |studio| {
                studio.scene == Scene::Editor
            });
        }
    }
    assert!(
        !generations[0].is_null()
            && generations[0] != generations[1]
            && generations[1] != generations[2],
        "{generations:?}"
    );
    assert!(cx.debug_bounds("process-layers-1").is_some());
    // Start says what holds now, also when that changes under a still pointer.
    let start = center(cx, "process-start");
    cx.simulate_mouse_move(start, None, Modifiers::none());
    cx.run_until_parked();
    let hint = view.read_with(cx, |studio, _| studio.hover_hint);
    assert!(hint.is_some_and(|hint| hint.starts_with("Send the reviewed job")));
    let pending = |on| {
        move |studio: &mut Studio, cx: &mut gpui::Context<Studio>| {
            studio.upload.begin_pending = on;
            studio.offline_process_preview = None;
            studio.upload_admission_readiness = if on {
                lasercraft::device::UploadAdmissionReadiness::Busy
            } else {
                lasercraft::device::UploadAdmissionReadiness::Ready
            };
            studio.refresh_process_button_hint();
            cx.notify();
        }
    };
    let held = view.update(cx, |studio, cx| {
        pending(true)(studio, cx);
        studio.hover_hint
    });
    assert!(held.is_some() && held != hint, "{held:?}");
    view.update(cx, pending(false));
    click(cx, "process-start");
    settle(cx, &view, "job sent to the simulator", |studio| {
        studio
            .upload
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.outcome.is_some())
    });
    let state = simulator.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Foil through the window: choose the pen and its settings in Properties, then
/// Process sends a hot pen task to a simulator with the pen fitted.
#[gpui::test]
fn foil_settings_in_properties_reach_the_simulator_as_a_hot_pen_task(cx: &mut TestAppContext) {
    use lasercraft::material_context::{FoilStyle, FoilTip, VectorOperation};
    use lasercraft::tool::Tool;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    simulator
        .operator(json!({"action":"head","value":{"driving":3,"drived":44,"drivingLock":1,"drivingError":0}}))
        .unwrap();
    for (offset, point) in [
        ("1", json!({"X":-0.3,"Y":-0.2,"Z":0.0})),
        ("3", json!({"X":0.0,"Y":0.0,"Z":23.8})),
    ] {
        simulator
            .operator(json!({"action":"calibration_point","type":"Zcontrol","offset":offset,"point":point}))
            .unwrap();
    }
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    // Tall enough for every Foil control in Properties.
    cx.simulate_resize(size(px(1600.), px(1100.)));
    cx.run_until_parked();
    draw_rectangle(cx, &view);
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let foil = |studio: &Studio| {
        studio
            .document
            .vector_assignment(id)
            .ok()
            .filter(|_| studio.document.shape_tool(id) == Tool::HotFoilPen)
            .map(|b| b.foil.settings)
    };
    click(cx, "mode-2");
    settle(cx, &view, "rectangle is Cut", |studio| {
        let binding = studio.document.vector_assignment(id).unwrap();
        binding.active_operation == VectorOperation::Cut
    });
    click(cx, "tool-2");
    settle(cx, &view, "rectangle is Foil", |studio| {
        foil(studio).is_some()
    });
    let start = view.read_with(cx, |studio, _| foil(studio).unwrap());
    for selector in [
        "foil-style-1",
        "foil-tip-2",
        "foil-pressure-up",
        "foil-speed-up",
        "foil-passes-up",
    ] {
        let before = view.read_with(cx, |studio, _| foil(studio));
        click(cx, selector);
        settle(cx, &view, selector, |studio| foil(studio) != before);
    }
    // Fill shows its line spacing.
    let before = view.read_with(cx, |studio, _| foil(studio));
    click(cx, "foil-spacing-up");
    settle(cx, &view, "spacing", |studio| foil(studio) != before);
    let end = view.read_with(cx, |studio, _| foil(studio).unwrap());
    assert_eq!((end.style, end.tip), (FoilStyle::Fill, FoilTip::Bold));
    assert_eq!(end.pressure_g, start.pressure_g + 5);
    assert_eq!(end.speed_mm_s, start.speed_mm_s + 1.);
    assert_eq!(end.passes, start.passes + 1);
    assert!((end.line_spacing_mm - start.line_spacing_mm - 0.05).abs() < 1e-9);
    let description = process_on_simulator(cx, &view, &simulator, &output);
    assert!(
        description.contains(r#""tool_type":"Hot_Pen""#),
        "{description}"
    );
    // The laser still cuts the rectangle: the pen changed nothing of it.
    action(
        &view.read_with(cx, |studio, _| studio.handle.clone()),
        "set_tool",
        json!({"tool":"laser"}),
    );
    settle(cx, &view, "laser again", |studio| {
        studio.document.shape_tool(id) == Tool::Laser
            && studio
                .document
                .vector_assignment(id)
                .unwrap()
                .active_operation
                == VectorOperation::Cut
    });
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// The blade through the window: its settings and the mat height reach the
/// simulator in a blade task.
#[gpui::test]
fn blade_settings_in_properties_reach_the_simulator_as_a_blade_task(cx: &mut TestAppContext) {
    use lasercraft::tool::Tool;
    use std::io::Read;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    simulator
        .operator(json!({"action":"head","value":{"driving":3,"drived":43,"drivingLock":1,"drivingError":0}}))
        .unwrap();
    for (offset, point) in [
        ("1", json!({"X":-0.3,"Y":-0.2,"Z":0.0})),
        ("3", json!({"X":0.0,"Y":0.0,"Z":23.8})),
        ("4", json!({"X":0.0,"Y":0.0,"Z":12.0})),
    ] {
        simulator
            .operator(json!({"action":"calibration_point","type":"Zcontrol","offset":offset,"point":point}))
            .unwrap();
    }
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    cx.simulate_resize(size(px(1600.), px(1100.)));
    cx.run_until_parked();
    draw_rectangle(cx, &view);
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let blade = |studio: &Studio| {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .blade
            .settings
    };
    click(cx, "tool-3");
    settle(cx, &view, "blade chosen", |studio| {
        studio.document.shape_tool(id) == Tool::FineBlade
    });
    for selector in ["blade-pressure-up", "blade-speed-up", "blade-passes-up"] {
        let before = view.read_with(cx, |studio, _| blade(studio));
        click(cx, selector);
        settle(cx, &view, selector, |studio| blade(studio) != before);
    }
    let end = view.read_with(cx, |studio, _| blade(studio));
    assert_eq!((end.pressure_g, end.speed_mm_s, end.passes), (105, 25., 2));
    click(cx, "electrostatic-mat");
    settle(cx, &view, "mat on", |studio| {
        studio.document.layer_on_mat(1)
    });
    let description = process_on_simulator(cx, &view, &simulator, &output);
    assert!(
        description.contains(r#""tool_type":"Knife_Drived""#),
        "{description}"
    );
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    let mut gcode = String::new();
    archive
        .by_name("1-passive_knife_gcode.txt")
        .unwrap()
        .read_to_string(&mut gcode)
        .unwrap();
    // 105 g is 1.44 mm on a reference of 23.8, less the 12 mm mat.
    assert!(gcode.contains("G1 S0 F1500\n"), "{gcode}");
    assert!(gcode.contains("G0 V13.240\n"), "{gcode}");
    assert!(gcode.contains("G0 V4.000\n"), "{gcode}");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// The print colours of a shape are offered on an Inkjet layer only.
#[gpui::test]
fn a_shape_on_an_inkjet_layer_gets_print_colours(cx: &mut TestAppContext) {
    use lasercraft::print_style::PrintColour;
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    click(cx, "panel-tab-object");
    assert!(cx.debug_bounds("print-colours").is_none(), "a laser layer");
    click(cx, "tool-6");
    settle(cx, &view, "inkjet", |s| {
        s.document.shape_tool(s.document.shapes[0].id()).prints()
    });
    let paint = |s: &Studio| s.document.print_paint(&s.document.shapes[0]);
    click(cx, "print-fill-3");
    settle(cx, &view, "red inside", |s| {
        paint(s).fill == Some(PrintColour::new(0xe02020))
    });
    assert!(cx.debug_bounds("print-line-width").is_none(), "no outline");
    for text in ["pink", "12"] {
        type_into(cx, &[("print-line-text", text)]);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }
    view.read_with(cx, |s, _| {
        assert_eq!(
            s.message,
            "Write a colour as # and six digits, such as #FF8000"
        );
        assert_eq!(paint(s).line, None);
    });
    type_into(cx, &[("print-line-text", "00ff80")]);
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "green outline", |s| {
        paint(s).line == Some(PrintColour::new(0x00ff80))
    });
    type_into(cx, &[("print-line-width", "2")]);
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "2 mm", |s| paint(s).line_width_mm == 2.);
    // Backspace in the field edits the text, not the design.
    click(cx, "print-fill-text");
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    click(cx, "print-fill-0");
    settle(cx, &view, "nothing inside", |s| paint(s).fill.is_none());
    view.read_with(cx, |s, _| {
        assert_eq!(s.document.shapes.len(), 1);
        assert_eq!(s.printed_looks().len(), 1);
    });
    click(cx, "tool-0");
    settle(cx, &view, "laser again", |s| s.printed_looks().is_empty());
    assert!(cx.debug_bounds("print-colours").is_none());
}

/// An SVG imported to be printed keeps its colours on a layer of its own, and
/// can be engraved instead.
#[gpui::test]
fn an_svg_is_imported_to_print_or_engraved_instead(cx: &mut TestAppContext) {
    use lasercraft::tool::Tool;
    let (view, cx) = open(cx, Studio::new());
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-print");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}.svg", std::process::id()));
    std::fs::write(
        &file,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20"><rect width="40" height="20" fill="#ff8000"/></svg>"##,
    )
    .unwrap();
    click(cx, "menubar-file");
    bounds(cx, "editor-menu-import-print");
    cx.simulate_keystrokes("escape");
    let import = |cx: &mut VisualTestContext, path: std::path::PathBuf| {
        view.update(cx, |studio, cx| {
            let guard = studio.import_guard();
            studio.accept_file_choice(super::FileAction::ImportPrint, guard, Some(path), cx);
        });
    };
    import(cx, "drawing.dxf".into());
    view.read_with(cx, |s, _| {
        assert_eq!(
            s.message,
            "Choose an SVG, PNG, JPEG, WebP, BMP, GIF or TIFF file to print"
        );
    });
    import(cx, file.clone());
    settle(cx, &view, "imported", |s| s.active_ink().is_some());
    std::fs::remove_file(file).unwrap();
    let id = view.read_with(cx, |s, _| {
        assert_eq!(s.message, "Image imported");
        let runs = s.document.tool_runs();
        assert_eq!((runs.len(), runs[0].tool), (1, Tool::Inkjet));
        s.document.shapes[0].id()
    });
    bounds(cx, "ink-settings");
    // Settings of an engraving are not offered for a print.
    click(cx, "panel-tab-object");
    assert!(cx.debug_bounds("picture-detail").is_some());
    assert!(cx.debug_bounds("bitmap-mode").is_none());
    click(cx, "image-print");
    settle(cx, &view, "engraved", |s| {
        s.document.shape_tool(id) == Tool::Laser
    });
    view.read_with(cx, |s, _| assert!(s.active_bitmap().is_some()));
    click(cx, "image-print");
    settle(cx, &view, "printed", |s| {
        s.document.shape_tool(id) == Tool::Inkjet
    });
}

/// A print through the window: its settings, the preview of its colours, the
/// cap taken off before it goes out, and the reminder once it is done.
#[gpui::test]
fn a_print_asks_for_the_cap_and_reminds_of_it_afterwards(cx: &mut TestAppContext) {
    use lasercraft::session::CapStatus;
    use lasercraft::tool::Tool;
    // The module is only known on a connection made like the real one.
    let (machine, port, output) = peer::simulator("ui-print");
    let head = json!({"driving":31,"drived":41,"drivingLock":1,"drivingError":0});
    peer::operator(port, json!({"action":"head","value":head}));
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    peer::connect(&owner.client());
    peer::idle(&owner.client());
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    cx.simulate_resize(size(px(1600.), px(1100.)));
    cx.run_until_parked();
    draw_rectangle(cx, &view);
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    click(cx, "tool-6");
    settle(cx, &view, "inkjet chosen", |studio| {
        studio.document.shape_tool(id) == Tool::Inkjet
    });
    // The laser's Distance is not the module's.
    settle(cx, &view, "its own Distance", |studio| {
        studio
            .automatic_distance
            .current
            .as_ref()
            .is_some_and(|d| d.value_mm.is_none())
    });
    let ink = |studio: &Studio| studio.active_ink().unwrap().1;
    for selector in ["ink-intensity-up", "ink-passes-up", "ink-intensity-down"] {
        let before = view.read_with(cx, |studio, _| ink(studio));
        click(cx, selector);
        settle(cx, &view, selector, |studio| ink(studio) != before);
    }
    let set = view.read_with(cx, |studio, _| ink(studio));
    assert_eq!((set.intensity_percent, set.passes), (60, 2));

    view.update(cx, |studio, _| studio.enter_preview());
    cx.run_until_parked();
    bounds(cx, "preview-print-note");
    view.read_with(cx, |studio, _| {
        let geometry = studio.preview_geometry.as_ref().unwrap();
        assert!(geometry.error.is_none(), "{:?}", geometry.error);
        assert!(geometry.outlines[0].image.is_some());
    });
    view.update(cx, |studio, _| studio.close_preview());

    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let revision =
        action(&handle, "preparation_distance_status", json!({}))["preparation"]["revision"]
            .clone();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":revision}),
    );
    settle(cx, &view, "Distance accepted", |studio| {
        (studio.automatic_distance).ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    settle(cx, &view, "print prepared", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    // Putting the question off sends nothing.
    click(cx, "process-start");
    cx.run_until_parked();
    bounds(cx, "ink-cap-question");
    moves_by_its_title(cx, &view, "ink-cap-question");
    click(cx, "ink-cap-later");
    cx.run_until_parked();
    assert!(cx.debug_bounds("ink-cap-question").is_none());
    assert!(!output.join("last-transfer.bin").exists());
    click(cx, "process-start");
    cx.run_until_parked();
    click(cx, "ink-cap-off");
    settle(cx, &view, "print sent", |studio| {
        (studio.upload.attempt.as_ref()).is_some_and(|attempt| attempt.outcome.is_some())
    });
    settle(cx, &view, "waiting for its button", |studio| {
        (studio.processing_status.as_ref()).is_some_and(|status| status.state == "prepared")
    });
    assert!(cx.debug_bounds("ink-cap-reminder").is_none());
    peer::operator(port, json!({"action":"start"}));
    settle(cx, &view, "printing", |studio| {
        (studio.processing_status.as_ref()).is_some_and(|status| status.state == "working")
    });
    // A running job is not disturbed by the list of accessories.
    view.read_with(cx, |studio, _| {
        let epoch = studio.handle.device().connection.epoch;
        assert!(studio.handle.refresh_accessories(epoch).is_err());
    });
    peer::operator(port, json!({"action":"advance","ms":3_600_000}));
    settle(cx, &view, "printed", |studio| {
        studio.ink_cap == Some(CapStatus::PutBack)
    });
    cx.run_until_parked();
    bounds(cx, "ink-cap-reminder");
    click(cx, "ink-cap-back");
    settle(cx, &view, "cap back", |studio| studio.ink_cap.is_none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("ink-cap-reminder").is_none());
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// With nothing on the head the window connects, says so with what to do, and
/// answers Home and Process with the same reason; an unknown module is named
/// by its number.
#[gpui::test]
fn an_empty_or_unknown_head_is_named_and_refuses_work(cx: &mut TestAppContext) {
    for (code, words) in [(0, "No module detected"), (99, "(code 99)")] {
        let (machine, port, output) = peer::simulator("ui-no-module");
        let head = json!({"driving":code,"drived":41,"drivingLock":0,"drivingError":0});
        peer::operator(port, json!({"action":"head","value":head}));
        let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
        let owner = SessionOwner::new().unwrap();
        peer::connect(&owner.client());
        peer::idle(&owner.client());
        action(
            &owner.client(),
            "set_preparation_distance",
            json!({"value_mm":10.,"expected_preparation_revision":0}),
        );
        let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
        draw_rectangle(cx, &view);
        bounds(cx, "module-note");
        view.read_with(cx, |studio, _| {
            let connection = &studio.handle.device().connection;
            let note = super::device_connection_ui::module_note(connection).unwrap();
            assert!(note.contains(words), "{note}");
            use lasercraft_ui_model::i18n::{Locale, tr, with_locale};
            let french = with_locale(Locale::French, || tr(note.clone()));
            assert!(french.contains("reconnectez-vous"), "{french}");
        });
        settle(cx, &view, "free", |studio| {
            studio.automatic_distance_blocker().is_none()
        });
        click(cx, "menubar-device");
        click(cx, "editor-menu-device.move_head");
        click(cx, "home-device");
        settle(cx, &view, "Home refused", |studio| {
            studio.message.contains(words)
        });
        view.update(cx, |studio, _| {
            studio.message = super::Notice::info("cleared")
        });
        click(cx, "process");
        cx.run_until_parked();
        click(cx, "process-tip-continue");
        settle(cx, &view, "Process refused", |studio| {
            studio.message.contains(words) || studio.upload.message.contains(words)
        });
        assert!(!output.join("last-transfer.bin").exists());
        drop(bridge);
        drop(machine);
        let _ = std::fs::remove_dir_all(output);
    }
}

/// The ink test through the window: the cap, the question, a missing colour.
#[gpui::test]
fn an_ink_test_asks_for_the_cap_and_then_for_the_colours(cx: &mut TestAppContext) {
    use crate::ink_ui::InkTestStep;
    let (machine, port, output) = peer::simulator("ui-ink-test");
    let head = json!({"driving":31,"drived":41,"drivingLock":1,"drivingError":0});
    peer::operator(port, json!({"action":"head","value":head}));
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    peer::connect(&owner.client());
    peer::idle(&owner.client());
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    cx.simulate_resize(size(px(1600.), px(1100.)));
    cx.run_until_parked();
    draw_rectangle(cx, &view);
    click(cx, "tool-6");
    settle(cx, &view, "inkjet chosen", |studio| {
        studio.active_ink().is_some() && studio.automatic_distance_blocker().is_none()
    });
    click(cx, "ink-test");
    cx.run_until_parked();
    bounds(cx, "ink-test-window");
    click(cx, "ink-test-run");
    settle(cx, &view, "the question", |studio| {
        studio.ink_test == Some(InkTestStep::Look)
    });
    cx.run_until_parked();
    click(cx, "ink-test-missing");
    cx.run_until_parked();
    bounds(cx, "ink-test-step-5");
    // A fault on the way is told in the same window.
    peer::operator(port, json!({"action":"inkjet_cable","connected":false}));
    settle(cx, &view, "free again", |studio| {
        studio.automatic_distance_blocker().is_none()
    });
    click(cx, "ink-test-run");
    settle(
        cx,
        &view,
        "refused",
        |studio| matches!(&studio.ink_test, Some(InkTestStep::Failed(text)) if text.contains("USB-C")),
    );
    cx.run_until_parked();
    click(cx, "ink-test-close");
    cx.run_until_parked();
    assert!(cx.debug_bounds("ink-test-window").is_none());
    settle(cx, &view, "the reminder", |studio| studio.ink_cap.is_some());
    cx.run_until_parked();
    bounds(cx, "ink-cap-reminder");
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// After an interrupted homing the ink test, Distance and a print offer Home
/// where they are refused. One confirmation, and nothing starts after it.
#[gpui::test]
fn an_interrupted_homing_offers_home_with_the_inkjet_module(cx: &mut TestAppContext) {
    use crate::ink_ui::InkTestStep;
    let (machine, port, output) = peer::simulator("ui-ink-home");
    let head = json!({"driving":31,"drived":41,"drivingLock":1,"drivingError":0});
    peer::operator(port, json!({"action":"head","value":head}));
    peer::operator(port, json!({"action":"auto_probe","value":120,"error":0}));
    let interrupt = || {
        let homing = json!({"action":"startup_homing","interrupted":true,"active":false});
        peer::operator(port, homing);
    };
    interrupt();
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    peer::connect(&owner.client());
    peer::idle(&owner.client());
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    cx.simulate_resize(size(px(1600.), px(1100.)));
    draw_rectangle(cx, &view);
    click(cx, "tool-6");
    let free = |cx: &mut VisualTestContext| {
        settle(cx, &view, "free", |studio| {
            studio.active_ink().is_some() && studio.automatic_distance_blocker().is_none()
        });
        cx.run_until_parked();
    };
    let home = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.read_with(cx, |studio, _| {
            assert_eq!(studio.ink_test, Some(InkTestStep::ClearBed));
        });
        click(cx, "ink-test-run");
        settle(cx, &view, "homed", |studio| {
            peer::operator(port, json!({"action":"advance","ms":500}));
            studio.ink_test == Some(InkTestStep::HomeDone)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("ink-test-home").is_none());
        click(cx, "ink-test-close");
        cx.run_until_parked();
        view.read_with(cx, |studio, _| assert_eq!(studio.ink_test, None));
    };
    free(cx);

    click(cx, "ink-test");
    click(cx, "ink-test-run");
    settle(
        cx,
        &view,
        "refused",
        |studio| matches!(&studio.ink_test, Some(InkTestStep::Failed(text)) if text.contains("Use Home")),
    );
    free(cx);
    // Asked, put off: nothing moves.
    click(cx, "ink-test-home");
    click(cx, "ink-test-close");
    click(cx, "panel-tab-machine");
    click(cx, "distance-home");
    home(cx);

    // Distance is measured now, and refused in its turn with its own way out.
    free(cx);
    interrupt();
    view.update(cx, |studio, cx| studio.begin_automatic_distance(cx));
    settle(cx, &view, "Distance refused", |studio| {
        studio.automatic_distance.failure_label().is_some()
    });
    free(cx);
    click(cx, "panel-tab-machine");
    click(cx, "distance-home");
    home(cx);
    free(cx);
    assert!(cx.debug_bounds("distance-home").is_none());
    view.update(cx, |studio, cx| studio.begin_automatic_distance(cx));
    settle(cx, &view, "measured", |studio| {
        (studio.automatic_distance).ready(studio.upload.setup.distance_mm().ok())
    });

    click(cx, "process");
    settle(cx, &view, "print prepared", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    interrupt();
    click(cx, "process-start");
    cx.run_until_parked();
    click(cx, "ink-cap-off");
    settle(cx, &view, "print refused", |studio| {
        studio.upload.message == crate::HOMING_REFUSED_TEXT
            && studio.automatic_distance_blocker().is_none()
    });
    cx.run_until_parked();
    click(cx, "process-home");
    home(cx);
    assert!(cx.debug_bounds("process-home").is_none());
    assert!(!output.join("last-transfer.bin").exists());
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// The Machine tab lists what is connected with an empty sheet and follows the
/// mat without reconnecting. The Layer tab says when the mat and the selected
/// layer disagree, without touching the switch.
#[gpui::test]
fn the_machine_tab_lists_what_is_connected(cx: &mut TestAppContext) {
    let (machine, port, output) = peer::simulator("ui-accessories");
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    click(cx, "panel-tab-machine");
    assert!(cx.debug_bounds("connected-accessories").is_none());
    peer::connect(&handle);
    let mat = |studio: &Studio| {
        let device = studio.handle.device();
        (device.accessories.as_ref()).and_then(|list| list.electrostatic_mat)
    };
    settle(cx, &view, "read", |studio| mat(studio) == Some(false));
    bounds(cx, "connected-accessories");
    let plug = |present: bool| {
        peer::operator(port, json!({"action":"adsorption_mat","present":present}));
    };
    plug(true);
    settle(cx, &view, "plugged in", |studio| mat(studio) == Some(true));
    cx.run_until_parked();
    assert!(cx.debug_bounds("mat-disagreement").is_none());

    // On another tab nothing is asked.
    click(cx, "panel-tab-layer");
    let asked = view.update(cx, |studio, _| {
        studio.accessories_read = None;
        studio.request_accessories()
    });
    assert!(!asked);

    draw_rectangle(cx, &view);
    view.update(cx, |studio, _| {
        let tool = json!({"tool":"fine_blade","layer":1});
        assert!(studio.handle.action("set_tool", tool, false).ok);
        studio.refresh();
    });
    bounds(cx, "mat-disagreement");
    bounds(cx, "mat-detected");
    view.read_with(cx, |studio, _| assert!(!studio.document.layer_on_mat(1)));
    // The pen has no such switch and is told to have the mat taken out.
    let tool = |cx: &mut VisualTestContext, name: &str| {
        view.update(cx, |studio, cx| {
            let tool = json!({"tool":name,"layer":1});
            assert!(studio.handle.action("set_tool", tool, false).ok);
            studio.refresh();
            cx.notify();
        });
        cx.run_until_parked();
    };
    tool(cx, "pen");
    bounds(cx, "mat-disagreement");
    assert!(cx.debug_bounds("electrostatic-mat").is_none());
    tool(cx, "fine_blade");
    bounds(cx, "electrostatic-mat");
    // The answer is asked again while this tab shows a layer.
    plug(false);
    settle(cx, &view, "unplugged", |studio| mat(studio) == Some(false));
    cx.run_until_parked();
    assert!(cx.debug_bounds("mat-disagreement").is_none());
    click(cx, "panel-tab-machine");
    assert!(cx.debug_bounds("electrostatic-mat").is_none());
    action(&handle, "disconnect_device", json!({}));
    settle(cx, &view, "disconnected", |studio| {
        studio.handle.device().connection.state == ConnectionState::Disconnected
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("connected-accessories").is_none());
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// A blade that the machine did not name is said so in the Machine tab, with
/// the button that reads it again; only that button sends the question, and the
/// blade then joins the list.
#[gpui::test]
fn the_blade_is_read_again_from_the_machine_tab(cx: &mut TestAppContext) {
    use lasercraft::identity::HeadModule;
    let (machine, port, output) = peer::simulator("ui-blade");
    let head = json!({"driving":24,"drived":41,"drivingLock":1,"drivingError":0});
    peer::operator(port, json!({"action":"head","value":head}));
    let blade_read = |answer: &str| {
        peer::operator(
            port,
            json!({"action":"blade_read","answer":answer,"delay_ms":200}),
        );
    };
    blade_read("refuse");
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    click(cx, "panel-tab-machine");
    assert!(cx.debug_bounds("machine-blade").is_none());
    peer::connect(&handle);
    let module = |studio: &Studio| studio.handle.device().connection.module;
    settle(cx, &view, "not named", |studio| {
        module(studio) == Some(HeadModule::Carriage)
    });
    cx.run_until_parked();
    bounds(cx, "blade-unread");

    // The list of accessories goes on being read, and never asks for the blade.
    let asked = || {
        let trace = std::fs::read_to_string(output.join("trace.jsonl")).unwrap();
        trace.matches("\"blade_asked\"").count()
    };
    let before = asked();
    for _ in 0..2 {
        view.update(cx, |studio, _| studio.accessories_read = None);
        settle(cx, &view, "list read", |studio| {
            studio.accessories_read.is_some()
                && studio
                    .handle
                    .device()
                    .connection
                    .pending_operation
                    .is_none()
        });
    }
    let epoch = handle.device().connection.epoch;
    handle.refresh_device_details_connected(epoch).unwrap();
    settle(cx, &view, "details read", |studio| {
        (studio.handle.device_details_status()).is_some_and(|read| read.result.is_some())
    });
    assert_eq!(asked(), before);

    // A sheet for this blade may be framed, with a word about it.
    draw_rectangle(cx, &view);
    view.update(cx, |studio, _| {
        let tool = json!({"tool":"rotary_blade","layer":1});
        assert!(studio.handle.action("set_tool", tool, false).ok);
        studio.refresh();
        use lasercraft_ui_model::i18n::{Locale, tr, with_locale};
        let note = studio.frame_blade_note().unwrap();
        assert!(note.contains("has not said which blade"), "{note}");
        assert!(with_locale(Locale::French, || tr(note)).contains("lame reste levée"));
    });

    blade_read("tool");
    click(cx, "panel-tab-machine");
    click(cx, "read-blade");
    settle(cx, &view, "named", |studio| {
        module(studio) == Some(HeadModule::RotaryBlade) && !studio.blade_pending
    });
    cx.run_until_parked();
    assert_eq!(asked(), before + 1);
    assert!(cx.debug_bounds("blade-unread").is_none());
    assert!(cx.debug_bounds("blade-message").is_none());
    view.read_with(cx, |studio, _| assert!(studio.frame_blade_note().is_none()));
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// The ink test from the Machine tab: only beside a connected inkjet module,
/// with an empty sheet, and the same as the one of a print layer.
#[gpui::test]
fn the_machine_tab_offers_the_ink_test_with_nothing_selected(cx: &mut TestAppContext) {
    use crate::ink_ui::InkTestStep;
    use lasercraft::panels::{Dock, Panel, Target};
    let (machine, port, output) = peer::simulator("ui-ink-machine");
    let fit = |driving: u64| {
        let head = json!({"driving":driving,"drived":41,"drivingLock":1,"drivingError":0});
        peer::operator(port, json!({"action":"head","value":head}));
    };
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    cx.simulate_resize(size(px(800.), px(560.)));
    click(cx, "panel-tab-machine");
    assert!(cx.debug_bounds("machine-ink-test").is_none());
    let connect = |cx: &mut VisualTestContext| {
        peer::connect(&handle);
        peer::idle(&handle);
        settle(cx, &view, "connected", |studio| {
            studio.handle.device().connection.state == ConnectionState::Connected
                && studio.automatic_distance_blocker().is_none()
        });
        cx.run_until_parked();
    };
    let disconnect = |cx: &mut VisualTestContext| {
        action(&handle, "disconnect_device", json!({}));
        settle(cx, &view, "disconnected", |studio| {
            studio.handle.device().connection.state == ConnectionState::Disconnected
        });
        cx.run_until_parked();
    };
    // A laser, nothing at all, and a module nobody knows.
    for other in [15, 0, 99] {
        fit(other);
        connect(cx);
        assert!(cx.debug_bounds("machine-ink-test").is_none(), "{other}");
        disconnect(cx);
    }
    fit(31);
    connect(cx);
    view.read_with(cx, |studio, _| assert!(studio.document.shapes.is_empty()));

    // In view without scrolling, in the smallest window.
    let button = cx.debug_bounds("machine-ink-test").expect("offered");
    let panel = inspector(cx).unwrap();
    assert!(button.top() >= panel.top() && button.bottom() <= panel.bottom());

    // Busy: the reason, and no window.
    view.update(cx, |studio, _| studio.file_busy = true);
    click(cx, "machine-ink-test");
    view.update(cx, |studio, _| {
        assert_eq!(studio.message, "Finish the current action first");
        assert!(studio.ink_test.is_none());
        studio.file_busy = false;
    });

    // From the keyboard: past the Run order tab and the three buttons of the
    // device.
    click(cx, "panel-tab-machine");
    cx.update(|window, cx| (0..5).for_each(|_| window.focus_next(cx)));
    press(cx, "enter");
    cx.run_until_parked();
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.ink_test, Some(InkTestStep::TakeCapOff));
    });
    click(cx, "ink-test-run");
    settle(cx, &view, "the question", |studio| {
        studio.ink_test == Some(InkTestStep::Look)
    });
    cx.run_until_parked();
    click(cx, "ink-test-close");
    settle(cx, &view, "the reminder", |studio| studio.ink_cap.is_some());
    cx.run_until_parked();
    click(cx, "ink-cap-back");

    // Beside the settings of a print layer, each button is its own.
    cx.simulate_resize(size(px(1600.), px(1100.)));
    draw_rectangle(cx, &view);
    click(cx, "tool-6");
    settle(cx, &view, "inkjet chosen", |studio| {
        studio.active_ink().is_some() && studio.automatic_distance_blocker().is_none()
    });
    view.update(cx, |studio, cx| {
        studio.set_panel_open(Panel::Run, true, cx);
        let (dock, index) = (Dock::Left, 0);
        studio.drop_panel(Panel::Run, Target::Split { dock, index }, cx);
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "panel-tab-layer");
    for id in ["ink-test", "machine-ink-test"] {
        assert!(cx.debug_bounds(id).is_some(), "{id}");
        click(cx, id);
        view.read_with(cx, |studio, _| assert!(studio.ink_test.is_some(), "{id}"));
        click(cx, "ink-test-close");
    }
    disconnect(cx);
    assert!(cx.debug_bounds("machine-ink-test").is_none());
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// Both blades of the multi-function module through the window: their settings,
/// and a refusal in words while the laser module is still fitted. The job itself
/// is in `tests/carriage_blades.rs`.
#[gpui::test]
fn turning_blades_are_set_in_properties_and_refused_without_their_module(cx: &mut TestAppContext) {
    use lasercraft::tool::Tool;
    for (index, tool, refusal, pressure_g) in [
        (
            4,
            Tool::CuttingBlade,
            lasercraft::session::CUTTING_BLADE_REQUIRED_TEXT,
            105,
        ),
        (
            5,
            Tool::RotaryBlade,
            lasercraft::session::ROTARY_BLADE_REQUIRED_TEXT,
            250,
        ),
    ] {
        let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
        let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
        cx.simulate_resize(size(px(1600.), px(1100.)));
        cx.run_until_parked();
        draw_rectangle(cx, &view);
        // Every tool stays on the panel in a small window.
        cx.simulate_resize(size(px(1100.), px(740.)));
        cx.run_until_parked();
        let window = cx.update(|window, _| window.viewport_size());
        for i in 0..Tool::ALL.len() {
            let row = bounds(cx, &format!("tool-{i}"));
            assert!(row.right() <= window.width, "tool-{i}: {row:?}");
        }
        cx.simulate_resize(size(px(1600.), px(1100.)));
        cx.run_until_parked();
        let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
        let blade = |studio: &Studio| {
            (studio.document.vector_assignment(id).unwrap())
                .blade_of(tool)
                .settings
        };
        click(cx, &format!("tool-{index}"));
        settle(cx, &view, "blade chosen", |studio| {
            studio.document.shape_tool(id) == tool
        });
        bounds(cx, "distance-not-needed");
        for selector in ["blade-pressure-up", "blade-speed-up", "blade-passes-up"] {
            let before = view.read_with(cx, |studio, _| blade(studio));
            click(cx, selector);
            settle(cx, &view, selector, |studio| blade(studio) != before);
        }
        let set = view.read_with(cx, |studio, _| blade(studio));
        assert_eq!((set.pressure_g, set.passes), (pressure_g, 2));

        // The laser module is still fitted. No word about the laser's power.
        click(cx, "process");
        assert!(view.read_with(cx, |studio, _| studio.process_tip_open.is_none()));
        settle(cx, &view, "Process review open", |studio| {
            studio.scene == Scene::Process && studio.upload.candidate.is_some()
        });
        click(cx, "process-start");
        settle(cx, &view, "refused", |studio| {
            (studio.upload.message.to_string() + &studio.message.to_string()).contains(refusal)
        });
        assert!(!output.join("last-transfer.bin").exists());
        drop(view);
        drop(simulator);
        let _ = std::fs::remove_dir_all(output);
    }
}

/// My machine: opened from the menu and the Machine tab, ticked from the
/// keyboard, and only after Save are the unticked tools no longer offered. A
/// tool the project already uses stays, with a note.
#[gpui::test]
fn my_machine_hides_the_tools_that_are_not_ticked(cx: &mut TestAppContext) {
    use lasercraft::{material_context::LaserModule, my_machine::OwnedItem, tool::Tool};
    let path = std::env::temp_dir().join(format!("lc-ui-my-machine-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    draw_rectangle(cx, &view);
    let id = handle.document().shapes[0].id();
    let offered = |cx: &mut VisualTestContext| -> Vec<usize> {
        bounds(cx, "layer-tool");
        (0..Tool::ALL.len())
            .filter(|i| {
                let id: &'static str = Box::leak(format!("tool-{i}").into_boxed_str());
                cx.debug_bounds(id).is_some()
            })
            .collect()
    };
    let saved = || handle.editor().preferences.my_machine.clone();
    assert_eq!(offered(cx), [0, 1, 2, 3, 4, 5, 6], "never saved: as before");

    // From the menu, then left with Escape: nothing is saved.
    view.update_in(cx, |studio, window, cx| {
        studio.perform_action(lasercraft::keymap::Action::MyMachine, window, cx);
        cx.notify();
    });
    cx.run_until_parked();
    let page = cx.debug_bounds("my-machine").unwrap();
    assert!(
        page.top() >= px(0.) && page.bottom() <= px(740.),
        "{page:?}"
    );
    for item in OwnedItem::TOOLS {
        let name = json!(item);
        let id = format!("own-{}", name.as_str().unwrap());
        assert!(cx.debug_bounds(Box::leak(id.into_boxed_str())).is_some());
    }
    press(cx, "escape");
    view.read_with(cx, |studio, _| assert!(studio.my_machine.is_none()));
    assert_eq!(saved(), None);

    // From the Machine tab; the first Tab lands on the first tick.
    click(cx, "panel-tab-machine");
    click(cx, "my-machine-open");
    cx.update(|window, cx| window.focus_next(cx));
    press(cx, "space");
    click(cx, "own-pen");
    click(cx, "own-cutting_blade");
    bounds(cx, "my-machine-needs-module");
    click(cx, "own-rotary_blade");
    click(cx, "own-rotary_blade");
    assert_eq!(saved(), None, "nothing counts before Save");
    click(cx, "my-machine-save");
    settle(cx, &view, "saved", |studio| !studio.preference_busy);
    assert_eq!(
        saved().unwrap().into_iter().collect::<Vec<_>>(),
        [OwnedItem::Laser10W, OwnedItem::CuttingBlade, OwnedItem::Pen]
    );
    assert_eq!(offered(cx), [0, 1, 4], "the laser is always offered");
    assert!(cx.debug_bounds("tool-not-ticked").is_none());
    view.read_with(cx, |studio, _| {
        assert!(studio.my_machine_notes().is_empty());
        assert_eq!(studio.handle.known_laser(), Some(LaserModule::W10));
    });

    // The cutting blade is ticked, its module is not.
    click(cx, "tool-4");
    settle(cx, &view, "cutting blade", |studio| {
        studio.document.shape_tool(id) == Tool::CuttingBlade
    });
    cx.run_until_parked();
    bounds(cx, "tool-not-ticked");

    // A project that uses something else keeps it.
    action(&handle, "set_tool", json!({"tool":"inkjet","layer":1}));
    settle(cx, &view, "inkjet", |studio| {
        studio.document.shape_tool(id) == Tool::Inkjet
    });
    cx.run_until_parked();
    assert_eq!(offered(cx), [0, 1, 4, 6]);
    bounds(cx, "tool-not-ticked");
    click(cx, "panel-tab-machine");
    bounds(cx, "my-machine-note-0");
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.my_machine_notes(),
            ["Used in this sheet but not ticked in My machine: Inkjet module."]
        );
    });
    assert_eq!(handle.document().shape_tool(id), Tool::Inkjet);

    // Both lasers, neither ever connected: the window says it assumes.
    action(
        &handle,
        "set_my_machine",
        json!({"items":["laser_10w","laser_20w"]}),
    );
    view.read_with(cx, |studio, _| {
        assert!(studio.material_module_text().contains("assumes this one"));
    });
    drop(view);
    let _ = std::fs::remove_file(path);
}

/// The address of the machine in My machine: only for a remembered machine,
/// typed and changed from the keyboard, with the outcome in words.
#[gpui::test]
fn my_machine_shows_and_changes_the_address(cx: &mut TestAppContext) {
    let (machine, _port, output) = peer::simulator("ui-address");
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    let shapes =
        |cx: &mut VisualTestContext| view.read_with(cx, |studio, _| studio.document.shapes.len());
    click(cx, "panel-tab-machine");
    click(cx, "my-machine-open");
    assert!(cx.debug_bounds("my-machine-address").is_none());
    press(cx, "escape");
    peer::connect(&handle);
    peer::idle(&handle);
    action(&handle, "disconnect_device", json!({}));
    settle(cx, &view, "disconnected", |studio| {
        studio.handle.device().connection.state == ConnectionState::Disconnected
    });
    cx.run_until_parked();
    click(cx, "my-machine-open");
    let page = cx.debug_bounds("my-machine").unwrap();
    assert!(
        page.top() >= px(0.) && page.bottom() <= px(740.),
        "{page:?}"
    );
    let typed = |cx: &mut VisualTestContext, text: &str| {
        click(cx, "my-machine-address");
        cx.simulate_keystrokes("ctrl-a backspace");
        cx.simulate_input(text);
        press(cx, "enter");
    };
    view.read_with(cx, |studio, cx| {
        let shown = studio.address_input().unwrap().read(cx).value();
        assert_eq!(shown, "127.0.0.2");
    });
    typed(cx, "192.168.1");
    bounds(cx, "my-machine-address-note");
    assert_eq!(
        handle.remembered_address(),
        Some(("127.0.0.2".parse().unwrap(), None))
    );
    assert_eq!(shapes(cx), 1, "Backspace stayed in the field");
    typed(cx, "127.0.0.3");
    settle(cx, &view, "waiting there", |studio| {
        (studio.handle.remembered_address())
            .is_some_and(|(_, next)| next == Some("127.0.0.3".parse().unwrap()))
    });
    cx.run_until_parked();
    bounds(cx, "my-machine-address-note");
    assert!(cx.debug_bounds("my-machine-address-other").is_none());
    press(cx, "escape");
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// The device library: says how to add a machine, lists the one known while it
/// is off, leads to My machine, changes its address and removes it once asked.
#[gpui::test]
fn the_device_library_lists_the_known_machines(cx: &mut TestAppContext) {
    let (machine, _port, output) = peer::simulator("ui-library");
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let library = |cx: &mut VisualTestContext| {
        view.update_in(cx, |studio, window, cx| studio.open_devices(window, cx));
        cx.run_until_parked();
        click(cx, "device-tab-library");
        settle(cx, &view, "the list is read", |studio| {
            studio.device_connection.library.machines.is_some()
        });
        cx.run_until_parked();
    };
    library(cx);
    bounds(cx, "device-library-empty");
    press(cx, "escape");
    settle(cx, &view, "search over", |studio| {
        studio.handle.device_discovery_snapshot().phase
            != lasercraft::device_discovery::DiscoveryPhase::Searching
    });
    peer::connect(&handle);
    peer::idle(&handle);
    action(&handle, "disconnect_device", json!({}));
    settle(cx, &view, "disconnected", |studio| {
        studio.handle.device().connection.state == ConnectionState::Disconnected
    });
    library(cx);
    bounds(cx, "device-library-0");
    click(cx, "device-library-address-0");
    cx.simulate_keystrokes("ctrl-a backspace");
    cx.simulate_input("127.0.0.3");
    view.read_with(cx, |studio, cx| {
        let (_, input) = studio.device_connection.library.address.as_ref().unwrap();
        assert_eq!(input.read(cx).value(), "127.0.0.3");
    });
    click(cx, "device-library-address-save");
    settle(cx, &view, "an answer", |studio| {
        studio.device_connection.library.said.is_some()
    });
    view.read_with(cx, |studio, _| {
        let waiting = Some("127.0.0.3".parse().unwrap());
        let address = studio.handle.remembered_address();
        assert!(
            address.is_some_and(|(_, next)| next == waiting),
            "{:?}",
            studio.device_connection.library.said
        );
    });
    bounds(cx, "device-library-said");
    click(cx, "device-library-mine-0");
    bounds(cx, "my-machine-address");
    press(cx, "escape");
    library(cx);
    click(cx, "device-library-connect-0");
    settle(cx, &view, "connected from the list", |studio| {
        studio.handle.device().connection.state == ConnectionState::Connected
    });
    cx.run_until_parked();
    // Connected, it can't be removed.
    assert!(cx.debug_bounds("device-library-remove-0").is_none());
    peer::idle(&handle);
    action(&handle, "disconnect_device", json!({}));
    settle(cx, &view, "disconnected again", |studio| {
        studio.handle.device().connection.state == ConnectionState::Disconnected
    });
    cx.run_until_parked();
    click(cx, "device-library-remove-0");
    click(cx, "device-library-remove-no");
    assert!(handle.remembered_address().is_some());
    click(cx, "device-library-remove-0");
    click(cx, "device-library-remove-yes");
    settle(cx, &view, "removed", |studio| {
        studio.handle.remembered_address().is_none()
            && studio.device_connection.library.machines == Some(Vec::new())
    });
    cx.run_until_parked();
    bounds(cx, "device-library-empty");
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// Each layer has its own tool: switching one keeps the other's, the list says
/// which is which, and the laser over a mat is asked about before Process.
#[gpui::test]
fn a_layer_takes_its_own_tool_and_the_laser_over_a_mat_is_asked_about(cx: &mut TestAppContext) {
    use lasercraft::tool::Tool;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    let first = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let second = handle.add_rectangle(200., 200., 20., 20.).unwrap();
    let on = |id| json!([{"kind":"shape","id":id}]);
    action(
        &handle,
        "set_targets_layer",
        json!({"targets":on(first),"layer":1}),
    );
    action(
        &handle,
        "set_targets_layer",
        json!({"targets":on(second),"layer":2}),
    );
    action(
        &handle,
        "select_targets",
        json!({"targets":on(second),"change":"replace"}),
    );
    settle(cx, &view, "second selected", |studio| {
        studio.selection.observed.targets
            == [lasercraft::composition::SelectionTarget::Shape { id: second }]
            && studio.document.layer_tool(2) == Tool::Laser
    });
    cx.run_until_parked();
    let window = cx.update(|window, _| window.viewport_size());
    let row = bounds(cx, "layer-tool");
    assert!(row.right() <= window.width, "{row:?}");
    click(cx, "tool-3");
    settle(cx, &view, "blade on layer 2 only", |studio| {
        studio.document.shape_tool(second) == Tool::FineBlade
            && studio.document.shape_tool(first) == Tool::Laser
    });
    bounds(cx, "layer-tool-name-2");
    assert!(cx.debug_bounds("layer-tool-name-1").is_none());

    click(cx, "process");
    settle(cx, &view, "asked", |studio| {
        studio.process_tip_open.is_some()
    });
    cx.run_until_parked();
    bounds(cx, "process-tip-mat");
    assert!(!handle.laser_over_mat_confirmed());
    click(cx, "process-tip-continue");
    settle(cx, &view, "prepared", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some()
    });
    assert!(handle.laser_over_mat_confirmed());
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Two tools for one holder: the window stops after the first job, refuses the
/// wrong tool, and prepares the next job once the right one is confirmed.
#[gpui::test]
fn the_window_stops_between_steps_and_goes_on_only_with_the_right_tool(cx: &mut TestAppContext) {
    use lasercraft::session::StepsPhase;
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    let fit = |drived: u64, lock: u64| {
        simulator
            .operator(json!({"action":"head","value":{"driving":3,"drived":drived,"drivingLock":lock,"drivingError":0}}))
            .unwrap();
    };
    fit(43, 1);
    let handle = owner.client();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    action(&handle, "set_run_order", json!({"mode":"manual"}));
    for (layer, tool) in [(1, "fine_blade"), (2, "pen")] {
        let id = handle
            .add_rectangle(20. + 40. * layer as f64, 20., 20., 20.)
            .unwrap();
        let targets = json!([{"kind":"shape","id":id}]);
        action(
            &handle,
            "set_targets_layer",
            json!({"targets":targets,"layer":layer}),
        );
        action(&handle, "set_tool", json!({"tool":tool,"layer":layer}));
    }
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "steps known", |s| s.process_steps.is_some());
    let phase = |s: &Studio| s.process_steps.as_ref().map(|steps| steps.phase);

    let description = process_on_simulator(cx, &view, &simulator, &output);
    assert!(description.contains("Knife_Drived"), "{description}");
    simulator.operator(json!({"action":"start"})).unwrap();
    settle(cx, &view, "working", |s| {
        (s.processing_status.as_ref()).is_some_and(|status| status.state == "working")
            && phase(s) == Some(StepsPhase::Running)
    });
    simulator
        .operator(json!({"action":"advance","ms":3_600_000}))
        .unwrap();
    settle(cx, &view, "stopped for the pen", |s| {
        phase(s) == Some(StepsPhase::ChangeTool)
    });
    cx.run_until_parked();
    let window = cx.update(|window, _| window.viewport_size());
    for part in ["process-step-1", "process-step-2", "process-step-fit"] {
        let bounds = bounds(cx, part);
        assert!(bounds.right() <= window.width, "{part}: {bounds:?}");
    }
    let refused = |code: &'static str| {
        move |s: &Studio| (s.step_message.as_ref()).is_some_and(|(found, _)| found == code)
    };
    click(cx, "process-step-confirm");
    settle(cx, &view, "the blade is refused", refused("wrong_tool"));
    fit(42, 0);
    click(cx, "process-step-confirm");
    settle(cx, &view, "not locked", refused("tool_not_locked"));
    fit(42, 1);
    click(cx, "process-step-confirm");
    settle(cx, &view, "second job prepared", |s| {
        s.scene == Scene::Process && s.upload.candidate.is_some()
    });
    // Prepared, and nothing more: the last transfer is still the blade's.
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    assert!(archive.by_name("1-passive_knife_gcode.txt").is_ok());
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// The same blade on two layers, the second on the electrostatic mat: the
/// window stops, asks for the mat and for the material in the same place, and
/// goes on only when the machine reports the mat.
#[gpui::test]
fn the_window_stops_for_the_mat_between_two_layers(cx: &mut TestAppContext) {
    use lasercraft::session::{MatMove, StepsPhase};
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    simulator
        .operator(json!({"action":"head","value":{"driving":3,"drived":43,"drivingLock":1,"drivingError":0}}))
        .unwrap();
    let handle = owner.client();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let mut ids = Vec::new();
    for layer in [1, 2] {
        let id = handle
            .add_rectangle(20. + 40. * layer as f64, 20., 20., 20.)
            .unwrap();
        ids.push(id);
        let targets = json!([{"kind":"shape","id":id}]);
        action(
            &handle,
            "set_targets_layer",
            json!({"targets":targets,"layer":layer}),
        );
        action(
            &handle,
            "set_tool",
            json!({"tool":"fine_blade","layer":layer}),
        );
    }
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":ids[1]}],"change":"replace"}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "layer 2", |s| s.selection_layer() == Some(2));
    click(cx, "electrostatic-mat");
    settle(cx, &view, "on the mat, and two steps", |s| {
        s.document.layer_on_mat(2)
            && !s.document.layer_on_mat(1)
            && (s.process_steps.as_ref()).is_some_and(|steps| steps.mat_changes == 1)
    });
    view.read_with(cx, |s, _| {
        assert!(s.steps_line().unwrap().contains("electrostatic mat"));
    });
    process_on_simulator(cx, &view, &simulator, &output);
    simulator.operator(json!({"action":"start"})).unwrap();
    let phase = |s: &Studio| s.process_steps.as_ref().map(|steps| steps.phase);
    settle(cx, &view, "working", |s| {
        (s.processing_status.as_ref()).is_some_and(|status| status.state == "working")
            && phase(s) == Some(StepsPhase::Running)
    });
    simulator
        .operator(json!({"action":"advance","ms":3_600_000}))
        .unwrap();
    settle(cx, &view, "stopped for the mat", |s| {
        phase(s) == Some(StepsPhase::ChangeTool)
            && s.process_steps.as_ref().unwrap().mat == Some(MatMove::PutIn)
    });
    cx.run_until_parked();
    let window = cx.update(|window, _| window.viewport_size());
    assert!(bounds(cx, "process-step-mat").right() <= window.width);
    click(cx, "process-step-confirm");
    settle(cx, &view, "refused without the mat", |s| {
        (s.step_message.as_ref()).is_some_and(|(code, _)| code == "electrostatic_mat_not_fitted")
    });
    simulator
        .operator(json!({"action":"adsorption_mat","present":true}))
        .unwrap();
    click(cx, "process-step-confirm");
    settle(cx, &view, "second job prepared", |s| {
        s.scene == Scene::Process && s.upload.candidate.is_some()
    });
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// A project whose first step was made before the app closed: the window says
/// so, shows the steps, and goes on only after the word about the material.
/// Killed during the second step, it asks what the piece shows.
#[gpui::test]
fn reopening_a_project_shows_its_finished_steps_and_starts_nothing(cx: &mut TestAppContext) {
    use lasercraft::session::{StepState, StepsPhase};
    let dir = recovery_folder();
    let project = dir.join("box.lcraft");
    let database = dir.join("library.sqlite3");
    let phase = |s: &Studio| s.process_steps.as_ref().map(|steps| steps.phase);
    let state = |s: &Studio, step: usize| s.process_steps.as_ref().unwrap().steps[step - 1].state;
    // The app started again, with the machine connected and `tool` fitted.
    let start = |tool: u64| {
        let (simulator, owner, output) = connected_simulator(HarnessOptions {
            studio_events: true,
        });
        simulator
            .operator(json!({"action":"head","value":{"driving":3,"drived":tool,"drivingLock":1,"drivingError":0}}))
            .unwrap();
        owner.remember_steps(database.clone());
        let handle = owner.client();
        action(
            &handle,
            "set_preparation_distance",
            json!({"value_mm":10.,"expected_preparation_revision":0}),
        );
        (simulator, owner, output)
    };
    {
        let (simulator, owner, output) = start(43);
        let handle = owner.client();
        action(&handle, "set_run_order", json!({"mode":"manual"}));
        for (layer, tool) in [(1, "fine_blade"), (2, "pen")] {
            let id = handle
                .add_rectangle(20. + 40. * layer as f64, 20., 20., 20.)
                .unwrap();
            let targets = json!([{"kind":"shape","id":id}]);
            action(
                &handle,
                "set_targets_layer",
                json!({"targets":targets,"layer":layer}),
            );
            action(&handle, "set_tool", json!({"tool":tool,"layer":layer}));
        }
        action(&handle, "save_file", json!({"path":project}));
        let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
        process_on_simulator(cx, &view, &simulator, &output);
        simulator.operator(json!({"action":"start"})).unwrap();
        settle(cx, &view, "working", |s| {
            (s.processing_status.as_ref()).is_some_and(|status| status.state == "working")
        });
        simulator
            .operator(json!({"action":"advance","ms":3_600_000}))
            .unwrap();
        settle(cx, &view, "stopped for the pen", |s| {
            phase(s) == Some(StepsPhase::ChangeTool)
        });
        // Stored behind the window's back, which takes a moment.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !std::fs::read(&database)
            .is_ok_and(|bytes| bytes.windows(14).any(|part| part == b"\"state\":\"done\""))
        {
            assert!(Instant::now() < deadline, "step 1 stored");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Closing the window ends the session with it.
        cx.update(|window, _| window.remove_window());
        drop(view);
        let _ = std::fs::remove_dir_all(output);
    }

    let (simulator, owner, output) = start(42);
    action(&owner.client(), "open_project", json!({"path":project}));
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "told", |s| {
        s.message
            .starts_with("Steps already made on this design: 1 of 2.")
    });
    view.read_with(cx, |s, _| {
        assert_eq!((s.scene, state(s, 1)), (Scene::Editor, StepState::Done));
    });
    click(cx, "process");
    cx.run_until_parked();
    let window = cx.update(|window, _| window.viewport_size());
    for part in ["process-step-1", "process-step-unmoved"] {
        let bounds = bounds(cx, part);
        assert!(bounds.right() <= window.width, "{part}: {bounds:?}");
    }
    // Not before the box is ticked.
    view.update(cx, |s, cx| {
        assert_eq!(s.scene, Scene::Process);
        s.confirm_step(2, cx);
    });
    settle(cx, &view, "material asked", |s| {
        (s.step_message.as_ref()).is_some_and(|(code, _)| code == "material_not_confirmed")
    });
    click(cx, "process-step-unmoved");
    click(cx, "process-step-confirm");
    settle(cx, &view, "step 2 prepared", |s| {
        s.scene == Scene::Process && s.upload.candidate.is_some() && !s.upload.busy
    });
    assert!(
        !output.join("last-transfer.bin").exists(),
        "nothing is sent"
    );
    click(cx, "process-start");
    settle(cx, &view, "step 2 with the machine", |s| {
        phase(s) == Some(StepsPhase::Running) && s.processing_status.is_some()
    });
    // What a kill leaves behind is what the disk holds now.
    std::fs::copy(&database, dir.join("killed.sqlite3")).unwrap();
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);

    let (simulator, owner, output) = start(42);
    owner.remember_steps(dir.join("killed.sqlite3"));
    action(&owner.client(), "open_project", json!({"path":project}));
    let cx = &mut cx.cx.clone();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "told about step 2", |s| {
        s.message.starts_with("Step 2 of this design was begun")
    });
    click(cx, "process");
    assert_eq!(view.read_with(cx, |s, _| state(s, 2)), StepState::Unknown);
    // Starting over asks first.
    click(cx, "process-steps-restart");
    click(cx, "process-step-keep");
    assert_eq!(view.read_with(cx, |s, _| state(s, 1)), StepState::Done);
    click(cx, "process-step-seen");
    settle(cx, &view, "every step made", |s| {
        phase(s) == Some(StepsPhase::Finished) && state(s, 2) == StepState::SeenDone
    });
    assert!(!output.join("last-transfer.bin").exists());
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The library's settings for the blade on the sheet's material are offered
/// in Properties, and one click takes them.
#[gpui::test]
fn a_blade_takes_the_settings_of_the_sheets_material(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(1100.)));
    cx.run_until_parked();
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    let mut catalogue: serde_json::Value = serde_json::from_str(include_str!(
        "../crates/model/assets/materials/starter-m1-ultra-20w.json"
    ))
    .unwrap();
    let paras = catalogue["materials"][0]["raw_detail"]["machineParas"]
        .as_array_mut()
        .unwrap();
    // The heaviest is beyond the blade's limit and never offered.
    for (n, pressure) in [2000, 1800, 1900, 2900].into_iter().enumerate() {
        let mut row = paras[0].clone();
        row["id"] = json!(1_999_000 + n);
        row["laserPower"] = json!({"code":"0"});
        row["laserSource"] = json!(null);
        row["processHead"] = json!({"code":"ACTIVE_DISC"});
        row["processingMode"] = json!({"code":"KNIFE_COMBINE"});
        row["processingType"] = json!({"code":"ACTIVE_DISC_PRESS"});
        row["cutPressure"] = json!(pressure);
        row["speed"] = json!(20);
        row["repeat"] = json!(1);
        paras.push(row);
    }
    let count = paras.len();
    catalogue["provenance"]["recipe_count"] = json!(count);
    let path =
        std::env::temp_dir().join(format!("lasercraft-ui-blade-{}.json", std::process::id()));
    std::fs::write(&path, catalogue.to_string()).unwrap();
    action(&handle, "load_material_catalogue", json!({"path":path}));
    let _ = std::fs::remove_file(&path);
    let page = action(
        &handle,
        "material_recipes",
        json!({"material_id":1137,"offset":0,"limit":20}),
    );
    let scope = lasercraft::output::OutputScope::PRIMARY;
    let state = action(&handle, "canvas_material_state", json!({"scope":scope}));
    action(
        &handle,
        "apply_canvas_material",
        json!({"scope":scope,"material_choice":{"kind":"catalogue","material_id":1137},
            "explicit_variants":[],"laser_power_code":"20",
            "expected_catalogue_sha256":page["snapshot_sha256"],
            "expected_selection_epoch":state["selection_epoch"],
            "expected_context_fingerprint":state["context_fingerprint"]}),
    );
    action(&handle, "set_tool", json!({"tool":"rotary_blade"}));
    settle(cx, &view, "settings offered", |studio| {
        let offered = &studio.handle.editor().blade_settings;
        offered
            .iter()
            .map(|(_, s)| s.pressure_g)
            .eq([1800, 1900, 2000])
    });
    cx.run_until_parked();
    click(cx, "blade-material-1");
    settle(cx, &view, "settings taken", |studio| {
        let blade = studio
            .document
            .vector_assignment(id)
            .unwrap()
            .rotary_blade
            .settings;
        (blade.pressure_g, blade.speed_mm_s, blade.passes) == (1900, 20., 1)
    });
    // This material has nothing for the other blade.
    action(&handle, "set_tool", json!({"tool":"cutting_blade"}));
    settle(cx, &view, "nothing offered", |studio| {
        studio.handle.editor().blade_settings.is_empty()
    });
}

/// The drawing pen through the window: Fill and its settings reach the
/// simulator as a pen task.
#[gpui::test]
fn pen_settings_in_properties_reach_the_simulator_as_a_pen_task(cx: &mut TestAppContext) {
    use lasercraft::material_context::FoilStyle;
    use lasercraft::tool::Tool;
    use std::io::Read;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    simulator
        .operator(json!({"action":"head","value":{"driving":3,"drived":42,"drivingLock":1,"drivingError":0}}))
        .unwrap();
    simulator
        .operator(json!({"action":"calibration_point","type":"Zcontrol","offset":"3","point":{"X":0.0,"Y":0.0,"Z":23.8}}))
        .unwrap();
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    cx.simulate_resize(size(px(1600.), px(1100.)));
    cx.run_until_parked();
    draw_rectangle(cx, &view);
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let pen = |studio: &Studio| studio.document.vector_assignment(id).unwrap().pen.settings;
    click(cx, "tool-1");
    settle(cx, &view, "pen chosen", |studio| {
        studio.document.shape_tool(id) == Tool::Pen
    });
    for selector in [
        "pen-style-1",
        "pen-pressure-up",
        "pen-speed-up",
        "pen-passes-up",
    ] {
        let before = view.read_with(cx, |studio, _| pen(studio));
        click(cx, selector);
        settle(cx, &view, selector, |studio| pen(studio) != before);
    }
    let before = view.read_with(cx, |studio, _| pen(studio));
    click(cx, "pen-spacing-up");
    settle(cx, &view, "spacing", |studio| pen(studio) != before);
    let end = view.read_with(cx, |studio, _| pen(studio));
    assert_eq!(end.style, FoilStyle::Fill);
    assert_eq!((end.pressure_g, end.speed_mm_s, end.passes), (40, 15., 2));
    let description = process_on_simulator(cx, &view, &simulator, &output);
    assert!(
        description.contains(r#""tool_type":"Brush""#),
        "{description}"
    );
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    let mut gcode = String::new();
    archive
        .by_name("1-Office brush 1 black-brush_gcode.txt")
        .unwrap()
        .read_to_string(&mut gcode)
        .unwrap();
    // 40 g is 0.11 mm on a reference of 23.8.
    assert!(gcode.contains("# M1 LITE PEN START\nM4010 S7\n"), "{gcode}");
    assert!(gcode.contains("G1 S0 F900\n"), "{gcode}");
    assert!(gcode.contains("G0 V23.910\n"), "{gcode}");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Presses Process and Start, then returns the `describe.json` of the job
/// the simulator received.
fn process_on_simulator(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
    simulator: &Harness,
    output: &std::path::Path,
) -> String {
    use std::io::Read;
    settle(cx, view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, view, "job sent to the simulator", |studio| {
        studio
            .upload
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.outcome.is_some())
    });
    let state = simulator.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    let mut description = String::new();
    archive
        .by_name("describe.json")
        .unwrap()
        .read_to_string(&mut description)
        .unwrap();
    description
}

/// Score, Engrave (fill) and Cut chosen in Properties each reach the simulator as
/// a laser job.
#[gpui::test]
fn each_laser_operation_in_properties_reaches_the_simulator(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    for (mode, operation) in [
        ("mode-0", VectorOperation::Score),
        ("mode-1", VectorOperation::Fill),
        ("mode-2", VectorOperation::Cut),
    ] {
        let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
        action(
            &owner.client(),
            "set_preparation_distance",
            json!({"value_mm":10.,"expected_preparation_revision":0}),
        );
        let (view, window) = open(cx, Studio::new_with_handle_mode(false, owner, true));
        draw_rectangle(window, &view);
        let id = view.read_with(window, |studio, _| studio.document.shapes[0].id());
        click(window, mode);
        settle(window, &view, mode, |studio| {
            studio
                .document
                .vector_assignment(id)
                .is_ok_and(|b| b.active_operation == operation)
        });
        let description = process_on_simulator(window, &view, &simulator, &output);
        assert!(
            !description.contains("Hot_Pen"),
            "{operation:?}: {description}"
        );
        drop(view);
        drop(simulator);
        let _ = std::fs::remove_dir_all(output);
    }
}

/// Device settings through the window: Basic info, the read-only Device
/// tab, an air assist change on the simulator, and a firmware check that
/// reports the network is off.
#[gpui::test]
fn device_settings_dialog_reads_and_edits_the_simulator(cx: &mut TestAppContext) {
    use super::device_connection_ui::Dialog;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let dialog = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| studio.device_connection.state.dialog)
    };
    let cut_level = |studio: &Studio| {
        studio
            .device_connection
            .state
            .settings
            .as_ref()
            .and_then(|snapshot| snapshot.last_success.as_ref())
            .map(|observation| format!("{:?}", observation.settings.airassist_cut))
    };
    click(cx, "device-settings");
    assert!(matches!(dialog(cx), Some(Dialog::Settings)));
    settle(cx, &view, "device details", |studio| {
        studio
            .handle
            .device_details_status()
            .is_some_and(|read| read.result.is_some())
    });
    let details = view
        .read_with(cx, |studio, _| studio.handle.device_details_status())
        .unwrap()
        .result
        .unwrap()
        .unwrap();
    assert_eq!(
        details.serial_number.as_deref(),
        Some("SIMULATOR-M1-ULTRA-0001")
    );
    assert_eq!(details.laser_serial.as_deref(), Some("SIMULATOR-LASER-20W"));
    assert_eq!(details.usage.powered_seconds, Some(0));
    assert_eq!(details.cover_closed, Some(true));
    assert_eq!(details.laser_points[0], Some([1., 2., 5.]));
    // The simulator refuses these reads, which leaves only them unknown.
    assert_eq!(details.laser_points[2], None);
    assert_eq!(details.head_temperature_c, None);
    click(cx, "device-settings-tab-2");
    settle(cx, &view, "device settings read", |studio| {
        cut_level(studio).is_some() && !studio.device_connection.state.settings_request_pending
    });
    click(cx, "device-settings-tab-3");
    let before = view.read_with(cx, |studio, _| cut_level(studio).unwrap());
    let level = if before == "Value(1)" { 2 } else { 1 };
    click(cx, &format!("accessory-level-0-{level}"));
    settle(cx, &view, "cut air assist changed", |studio| {
        cut_level(studio).as_deref() == Some(format!("Value({level})").as_str())
    });
    // An answer that arrives after the machine has finished: the dialog shows
    // the machine's settings, not older ones.
    settle(cx, &view, "device idle", |studio| {
        studio
            .handle
            .device()
            .connection
            .pending_operation
            .is_none()
            && !studio.device_connection.state.settings_request_pending
    });
    view.update(cx, |studio, _| {
        studio.device_connection.state.settings = None;
        studio.show_current_settings();
        assert_eq!(cut_level(studio), Some(format!("Value({level})")));
    });
    moves_by_its_title(cx, &view, "device-settings");
    click(cx, "device-settings-tab-1");
    click(cx, "device-settings-tab-4");
    click(cx, "device-settings-tab-0");
    click(cx, "settings-check-firmware");
    assert!(matches!(dialog(cx), Some(Dialog::Firmware)));
    settle(cx, &view, "firmware check refused", |studio| {
        studio
            .firmware_error()
            .is_some_and(|error| error.contains("network"))
    });
    moves_by_its_title(cx, &view, "device-firmware");
    click(cx, "firmware-close");
    assert!(dialog(cx).is_none());
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// The Objects tree's right-click menu and keys: move into and out of a
/// group, rename, hide, walk the rows and delete.
#[gpui::test]
fn object_tree_menu_and_keys_reorganise_the_design(cx: &mut TestAppContext) {
    use lasercraft::composition::{SelectionTarget as T, member, parent};
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    cx.run_until_parked();
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let a = handle.add_rectangle(40., 40., 20., 10.).unwrap();
    let b = handle.add_rectangle(70., 40., 20., 10.).unwrap();
    let c = handle.add_rectangle(100., 40., 20., 10.).unwrap();
    action(
        &handle,
        "group_targets",
        json!({"targets": [{"kind": "shape", "id": a}, {"kind": "shape", "id": b}]}),
    );
    settle(cx, &view, "group shown", |studio| {
        studio.document.groups.len() == 1
    });
    let group = view.read_with(cx, |studio, _| studio.document.groups[0].id);
    let name = |target: T| format!("object-name-{target:?}");
    let menu = |cx: &mut VisualTestContext, target: T, item: usize| {
        let at = center(cx, &name(target));
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        click(cx, &format!("object-menu-{item}"));
    };
    let parent_of = |studio: &Studio, id: u64| parent(&studio.document, member(T::Shape { id }));

    // Move into group… lists the sheet root, then the group.
    menu(cx, T::Shape { id: c }, 3);
    click(cx, "object-menu-1");
    settle(cx, &view, "moved into the group", |studio| {
        parent_of(studio, c) == Some(group)
    });
    menu(cx, T::Shape { id: c }, 4);
    settle(cx, &view, "moved out of the group", |studio| {
        parent_of(studio, c).is_none()
    });

    // Rename edits the name in place; Enter keeps it.
    menu(cx, T::Shape { id: c }, 0);
    cx.simulate_input("Lid");
    press(cx, "enter");
    settle(cx, &view, "renamed", |studio| {
        studio.document.object_name(member(T::Shape { id: c })) == Some("Lid")
    });

    // Hide from the menu hides the shape.
    menu(cx, T::Shape { id: a }, 6);
    settle(cx, &view, "hidden", |studio| studio.document.is_hidden(a));

    // Up selects the row above; Delete removes the focused row.
    click(cx, &name(T::Shape { id: c }));
    press(cx, "up");
    settle(cx, &view, "row above selected", |studio| {
        studio.selection.observed.targets.len() == 1
            && studio.selection.observed.targets[0] != T::Shape { id: c }
    });
    click(cx, &name(T::Shape { id: c }));
    press(cx, "delete");
    settle(cx, &view, "deleted", |studio| {
        studio.document.shapes.iter().all(|shape| shape.id() != c)
    });
}

/// A flammable paper goes up to Start, with its warnings beside the button and
/// a time; a refusal there is in words, in both languages.
#[gpui::test]
fn paper_reaches_start_with_its_warnings_in_view(cx: &mut TestAppContext) {
    use lasercraft::process_preparation::ProcessPreparationError;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    let mut document = lasercraft::model::Document::from_json(include_bytes!(
        "../tests/fixtures/documents/birch-transfer.json"
    ))
    .unwrap();
    let material = document.material_contexts[0].material.as_mut().unwrap();
    material.category = "Paper".into();
    // A mirror metal is told in full there, apart from the others.
    use lasercraft::material_context::PrecautionCode;
    (document.material_contexts[0]
        .precaution_codes
        .as_mut()
        .unwrap())
    .extend([PrecautionCode::MirrorMetal, PrecautionCode::Unknown]);
    handle
        .load_json(&document.to_json().unwrap(), true)
        .unwrap();
    let revision = handle.job().preparation_distance.revision;
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":revision}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process
            && studio.upload.candidate.is_some()
            && !studio.upload.busy
            && matches!(
                studio.handle.job().estimate,
                lasercraft::ordinary_process_estimate::OrdinaryProcessEstimateStatus::Ready { .. }
            )
    });
    let window = cx.update(|window, _| window.viewport_size());
    let mirror = bounds(cx, "process-mirror-warning");
    let warning = bounds(cx, "process-material-warning");
    assert!(mirror.size.height > px(0.) && mirror.bottom() <= warning.top());
    assert!(warning.size.height > px(0.) && warning.bottom() <= window.height);
    assert!(warning.bottom() <= bounds(cx, "process-start").top());
    click(cx, "process-start");
    settle(cx, &view, "job ready on the simulator", |studio| {
        studio
            .processing_status
            .as_ref()
            .is_some_and(|status| status.state == "prepared")
    });

    let error = ProcessPreparationError::InvalidDistance;
    let shown = format!("{}: {}", error.code(), error.message());
    assert_eq!(super::plain_summary(&shown), error.message());
    lasercraft_ui_model::i18n::set_locale(lasercraft_ui_model::i18n::Locale::French);
    assert!(super::tr(super::plain_summary(&shown).to_owned()).starts_with("La distance"));
    lasercraft_ui_model::i18n::set_locale(lasercraft_ui_model::i18n::Locale::English);
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Process details: preparation choices change the job context, Prepare job
/// makes an offline candidate, and the other sections show it.
#[gpui::test]
fn process_details_choices_prepare_an_offline_job(cx: &mut TestAppContext) {
    use lasercraft::job::{HeadAirAssist, MaterialCategory};
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1400.), px(1000.)));
    cx.run_until_parked();
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    click(cx, "sidebar-diagnostics");
    assert_eq!(view.read_with(cx, |studio, _| studio.scene), Scene::Upload);
    click(cx, "upload-section-2");
    for selector in [
        "accessory-birch",
        "head-air-levels",
        "head-air-cut-minus",
        "material-wood",
        "ordering-stable",
    ] {
        scroll_into_view(cx, "upload-review-body", selector);
        click(cx, selector);
    }
    let accessories = view.read_with(cx, |studio, _| studio.upload.accessories.unwrap());
    assert_eq!(accessories.backpack, 100);
    assert!(matches!(
        accessories.head_air_assist,
        HeadAirAssist::Levels(levels) if levels.cut == 3 && levels.score == 1
    ));
    assert_eq!(
        view.read_with(cx, |studio, _| studio.upload.material),
        Some(MaterialCategory::Wood)
    );
    scroll_into_view(cx, "upload-review-body", "upload-prepare");
    click(cx, "upload-prepare");
    settle(cx, &view, "offline job prepared", |studio| {
        studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "upload-section-3");
    click(cx, "upload-section-4");
    click(cx, "upload-back");
    settle(cx, &view, "back in the editor", |studio| {
        studio.scene == Scene::Editor
    });
}

/// A drawn rectangle uploaded to the simulator, ready to start.
fn rectangle_job_ready(
    cx: &mut TestAppContext,
) -> (
    Harness,
    Entity<Studio>,
    &mut VisualTestContext,
    std::path::PathBuf,
) {
    // Studio events carry the finish that completes the attempt.
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, &view, "job ready on the simulator", |studio| {
        studio
            .processing_status
            .as_ref()
            .is_some_and(|status| status.state == "prepared")
    });
    (simulator, view, cx, output)
}

/// The rectangle job of `rectangle_job_ready`, running, with its connection
/// then lost.
fn lost_rectangle_job(
    cx: &mut TestAppContext,
) -> (
    Harness,
    Entity<Studio>,
    &mut VisualTestContext,
    std::path::PathBuf,
) {
    let (simulator, view, cx, output) = rectangle_job_ready(cx);
    simulator.operator(json!({"action":"start"})).unwrap();
    settle(cx, &view, "job working", |studio| {
        (studio.processing_status.as_ref()).is_some_and(|status| status.state == "working")
    });
    lose_connection(cx, &view, &simulator);
    (simulator, view, cx, output)
}

/// The simulator drops the connection at its next request.
fn lose_connection(cx: &mut VisualTestContext, view: &Entity<Studio>, simulator: &Harness) {
    simulator
        .operator(json!({"action":"fault","kind":"disconnect"}))
        .unwrap();
    settle(cx, view, "connection lost", |studio| {
        let connection = &studio.handle.device().connection;
        matches!(
            connection.state,
            ConnectionState::Disconnected | ConnectionState::Failed
        ) && connection.pending_operation.is_none()
    });
}

/// What the machine reports of a lost job, on a live connection.
fn lost_job_report(studio: &Studio) -> Option<&'static str> {
    let device = studio.handle.device();
    if device.connection.state != ConnectionState::Connected {
        return None;
    }
    device.lost_job.as_ref()?.report
}

fn wait_for_report(cx: &mut VisualTestContext, view: &Entity<Studio>, state: &'static str) {
    settle(cx, view, state, |studio| {
        lost_job_report(studio) == Some(state)
    });
}

/// Head movement and marking are refused with the reason, as the CLI and MCP
/// send them. Process has its own page for it, also for `send_to_laser`.
fn assert_no_new_work(cx: &mut VisualTestContext, view: &Entity<Studio>, place: &str) {
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let status = action(&handle, "preparation_distance_status", json!({}));
    let distance = &status["preparation"]["revision"];
    let epoch = handle.device_connection_snapshot().epoch;
    for (name, mut arguments) in [
        (
            "home_device",
            json!({"expected_preparation_revision":distance}),
        ),
        (
            "jog_device",
            json!({"expected_preparation_revision":distance,"dx_mm":1.,"dy_mm":0.}),
        ),
        ("mark_area_open", json!({})),
    ] {
        arguments["expected_connection_epoch"] = json!(epoch);
        let reply = handle.action(name, arguments, false);
        assert_eq!(
            (reply.ok, reply.code.as_deref()),
            (false, Some("job_not_confirmed")),
            "{place}: {name}: {reply:?}"
        );
        assert_eq!(
            reply.error.as_deref(),
            Some(lasercraft::session::JOB_NOT_CONFIRMED_TEXT)
        );
    }
    action(&handle, "send_to_laser", json!({}));
    cx.run_until_parked();
    let sent = action(&handle, "ui_state", json!({}))["send_to_laser"].clone();
    assert_eq!(sent["stage"], "refused", "{place}: {sent}");
    assert_eq!(sent["message"], lasercraft::session::JOB_NOT_CONFIRMED_TEXT);
}

/// A connection lost during a job: the page says that the laser may still be
/// running, and offers Reconnect and Back to editor. Nothing new is sent until
/// the machine reports that it is idle, wherever the person goes meanwhile.
#[gpui::test]
fn a_connection_lost_during_a_job_offers_reconnect_and_back(cx: &mut TestAppContext) {
    let (simulator, view, cx, output) = lost_rectangle_job(cx);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    bounds(cx, "lost-job-reconnect");
    assert_no_new_work(cx, &view, "disconnected");
    click(cx, "lost-job-back");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.scene, Scene::Editor);
        assert_eq!(studio.message, *lasercraft::session::JOB_NOT_CONFIRMED_TEXT);
    });
    // The drawing can be copied and edited; Process shows that page again.
    let copy = json!({"targets":[{"kind":"shape","id":1}]});
    action(&handle, "duplicate_targets", copy);
    cx.run_until_parked();
    click(cx, "process");
    bounds(cx, "lost-job-reconnect");
    assert!(cx.debug_bounds("process-start").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    view.read_with(cx, |studio, _| assert_eq!(studio.scene, Scene::Editor));
    // So do framing, head movement and marking.
    for start in [
        (|studio, _| studio.open_framing()) as fn(&mut Studio, &mut gpui::Context<Studio>),
        |studio, cx| studio.begin_head_action(crate::HeadAction::Home, cx),
        |studio, cx| studio.begin_automatic_distance(cx),
        |studio, cx| studio.open_mark_area(cx),
    ] {
        view.update(cx, start);
        assert!(view.read_with(cx, |studio, _| studio.shown_lost_job().is_some()));
        view.update(cx, |studio, _| studio.leave_lost_job());
    }

    // Another project opens; the refusal stays with the machine.
    action(&handle, "new_project", json!({}));
    settle(cx, &view, "new project", |studio| {
        studio.document.shapes.is_empty()
    });
    click(cx, "process");
    click(cx, "lost-job-reconnect");
    wait_for_report(cx, &view, "working");
    assert_no_new_work(cx, &view, "still working");
    // No command is offered that could not reach the job.
    for absent in ["process-stop", "process-pause", "lost-job-reconnect"] {
        assert!(cx.debug_bounds(absent).is_none(), "{absent}");
    }

    // A second loss forgets that report; then paused at the machine, and resumed.
    lose_connection(cx, &view, &simulator);
    view.read_with(cx, |studio, _| {
        assert_eq!(lost_job_report(studio), None);
        assert!(studio.job_unconfirmed());
    });
    bounds(cx, "lost-job-problem");
    simulator.operator(json!({"action":"pause"})).unwrap();
    click(cx, "lost-job-reconnect");
    wait_for_report(cx, &view, "paused");
    simulator.operator(json!({"action":"resume"})).unwrap();
    wait_for_report(cx, &view, "working");
    assert_no_new_work(cx, &view, "resumed");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Once the machine reports that it is idle, the page says so without
/// claiming that the job was completed, and the next job goes out as usual.
#[gpui::test]
fn an_idle_report_after_a_lost_job_allows_new_work(cx: &mut TestAppContext) {
    let (simulator, view, cx, output) = lost_rectangle_job(cx);
    // Lost again while it reconnects: nothing was reported.
    simulator
        .operator(json!({"action":"fault","kind":"disconnect"}))
        .unwrap();
    click(cx, "lost-job-reconnect");
    settle(cx, &view, "reconnect failed", |studio| {
        let connection = &studio.handle.device().connection;
        connection.state == ConnectionState::Failed && connection.pending_operation.is_none()
    });
    bounds(cx, "lost-job-problem");
    assert_no_new_work(cx, &view, "failed reconnect");

    // The job ends unseen.
    simulator
        .operator(json!({"action":"advance","ms":3_600_000}))
        .unwrap();
    click(cx, "lost-job-reconnect");
    wait_for_report(cx, &view, "idle");
    assert!(cx.debug_bounds("lost-job-reconnect").is_none());
    click(cx, "lost-job-back");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.scene, Scene::Editor);
        assert!(studio.message.is_empty(), "{}", studio.message);
    });
    process_on_simulator(cx, &view, &simulator, &output);
    assert!(view.read_with(cx, |studio, _| {
        studio.handle.device().lost_job.is_none() && studio.shown_lost_job().is_none()
    }));
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// The window closes from that page: the warning was given, and the next
/// start keeps the refusal.
#[gpui::test]
fn the_window_can_close_after_a_lost_job(cx: &mut TestAppContext) {
    let (simulator, view, cx, output) = lost_rectangle_job(cx);
    let closed = view.update(cx, |studio, cx| studio.window_should_close(cx));
    assert!(!closed, "the drawing is unsaved");
    settle(cx, &view, "asked to save first", |studio| {
        studio.close_project_prompt
    });
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// An attached session (CLI or MCP) sends the open design to the laser in one
/// step: the window runs Process and Start for it, shows the job, and the
/// laser waits for its own button before anything runs.
#[gpui::test]
fn send_to_laser_processes_and_starts_the_job_for_an_attached_session(cx: &mut TestAppContext) {
    let (simulator, owner, _output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let stage = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let state = action(&handle, "ui_state", json!({}));
        state["send_to_laser"].clone()
    };
    // Nothing to process yet: the window refuses and says why.
    action(&handle, "send_to_laser", json!({}));
    let refused = stage(cx);
    assert_eq!(refused["stage"], "refused", "{refused}");
    assert!(
        !refused["message"].as_str().unwrap().is_empty(),
        "{refused}"
    );
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    draw_rectangle(cx, &view);
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    let queued = action(&handle, "send_to_laser", json!({}));
    assert_eq!(queued["queued"], true);
    // A second send while the first is under way is refused without
    // disturbing the first.
    let second = action(&handle, "send_to_laser", json!({}));
    settle(cx, &view, "job waits on the simulator", |studio| {
        studio
            .processing_status
            .as_ref()
            .is_some_and(|status| status.state == "prepared")
    });
    let waiting = stage(cx);
    assert_eq!(waiting["stage"], "waiting_for_button", "{waiting}");
    assert_eq!(waiting["request"], queued["request"]);
    let last = action(&handle, "ui_state", json!({}))["last_action"].clone();
    assert_eq!(last["request"], second["request"], "{last}");
    assert_eq!(last["ok"], false, "{last}");
    view.read_with(cx, |studio, _| assert_eq!(studio.scene, Scene::Process));
    // The laser's own Start button runs it.
    simulator.operator(json!({"action":"start"})).unwrap();
    simulator
        .operator(json!({"action":"advance","ms":3_600_000}))
        .unwrap();
    settle(cx, &view, "job finished", |studio| {
        studio
            .processing_status
            .as_ref()
            .is_some_and(|status| status.state == "finished")
    });
    assert_eq!(stage(cx)["stage"], "finished");
    // A second send closes the finished job's page and sends again.
    action(&handle, "send_to_laser", json!({}));
    settle(cx, &view, "second job waits on the simulator", |studio| {
        studio.processing_status.as_ref().is_some_and(|status| {
            status.state == "prepared"
                && studio
                    .send_to_laser
                    .as_ref()
                    .is_some_and(|send| send.attempt == Some(status.attempt_id))
        })
    });
}

/// While the simulator runs a job, the processed part of the toolpath is drawn
/// over the artwork and a progress bar fills; the device's finish completes it.
#[gpui::test]
fn draws_job_progress_on_the_artwork_while_processing(cx: &mut TestAppContext) {
    use super::prepared_preview_ui::{PreparedGeometry, processed_snapshot, stroke_runs};
    let (simulator, view, cx, output) = rectangle_job_ready(cx);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ready = action(&handle, "job_progress", json!({}));
    assert_eq!(ready["fraction"], 0.0, "{ready}");
    assert!(cx.debug_bounds("processing-progress").is_none());
    simulator.operator(json!({"action":"start"})).unwrap();
    // Laser-on length of the drawn picture: all of it, and the processed part.
    let drawn = |studio: &Studio| {
        let picture = studio
            .retained_attempt_picture()
            .expect("submitted artwork");
        let mut artwork = picture.view.snapshot.clone();
        artwork.mode = lasercraft::playback::PlaybackMode::Artwork;
        let geometry = PreparedGeometry::new(&picture.view, 400., 400.);
        let length = |snapshot| {
            stroke_runs(&geometry.segments, snapshot)
                .iter()
                .filter(|run| !run.travel)
                .flat_map(|run| run.points.windows(2))
                .map(|pair| (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1))
                .sum::<f32>()
        };
        let progress = studio.running_job_progress().expect("job progress");
        (
            progress.fraction,
            length(&processed_snapshot(&artwork, &progress)),
            length(&artwork),
        )
    };
    settle(cx, &view, "part of the artwork processed", |studio| {
        studio
            .processing_status
            .as_ref()
            .is_some_and(|status| status.state == "working")
            && drawn(studio).1 > 0.
    });
    let (first, processed, whole) = view.read_with(cx, |studio, _| drawn(studio));
    assert!(first > 0. && first < 1., "{first}");
    assert!(
        processed > 0. && processed < whole,
        "{processed} of {whole}"
    );
    assert!(cx.debug_bounds("processing-progress").is_some());
    settle(cx, &view, "progress moves on", |studio| {
        drawn(studio).0 > first
    });
    let working = action(&handle, "job_progress", json!({}));
    assert_eq!(working["state"], "working", "{working}");
    assert!(working["done_path_length_mm"].as_f64().unwrap() > 0.);
    assert!(working["fraction"].as_f64().unwrap() < 1.);
    // Back in the editor, switching workspace leaves the job running and the
    // Run panel follows it.
    let job = |studio: &Studio| {
        let status = studio.processing_status.clone().unwrap();
        (status.attempt_id, status.connection_epoch, status.state)
    };
    let before = view.read_with(cx, |studio, _| job(studio));
    view.update(cx, |studio, cx| {
        studio.scene = Scene::Editor;
        studio.set_workspace(lasercraft::panels::Workspace::Run, cx);
        cx.notify();
    });
    cx.run_until_parked();
    let bar = |cx: &mut VisualTestContext| {
        cx.debug_bounds("run-progress-bar")
            .expect("progress in the Run panel")
            .size
            .width
    };
    let width = bar(cx);
    let deadline = Instant::now() + Duration::from_secs(30);
    while bar(cx) <= width {
        assert!(Instant::now() < deadline, "the Run panel's bar never moved");
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    view.update(cx, |studio, cx| {
        studio.set_workspace(lasercraft::panels::Workspace::Design, cx);
        assert_eq!(job(studio), before);
        studio.scene = Scene::Process;
        cx.notify();
    });
    // The simulator runs to its end; only its finished state completes progress.
    simulator
        .operator(json!({"action":"advance","ms":3_600_000}))
        .unwrap();
    settle(cx, &view, "job finished", |studio| {
        studio
            .processing_status
            .as_ref()
            .is_some_and(|status| status.state == "finished")
    });
    let (last, processed, whole) = view.read_with(cx, |studio, _| drawn(studio));
    assert_eq!(last, 1.);
    assert!((processed - whole).abs() < 0.01, "{processed} of {whole}");
    let finished = action(&handle, "job_progress", json!({}));
    assert_eq!(finished["fraction"], 1.0);
    assert_eq!(
        finished["done_path_length_mm"],
        finished["total_path_length_mm"]
    );
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// After a confirmed Stop the head parks at the origin, so the progress head
/// cross moves there; the processed part stays where the stop froze it.
#[gpui::test]
fn stopped_job_shows_the_head_parked_at_the_origin(cx: &mut TestAppContext) {
    use super::prepared_preview_ui::processed_snapshot;
    let (simulator, view, cx, output) = rectangle_job_ready(cx);
    simulator.operator(json!({"action":"start"})).unwrap();
    settle(cx, &view, "head moved off the origin", |studio| {
        studio.running_job_progress().is_some_and(|progress| {
            progress.state == "working"
                && progress.done_path_length_mm > 0.
                && (progress.position.x, progress.position.y) != (0., 0.)
        })
    });
    let (handle, status) = view.read_with(cx, |studio, _| {
        (
            studio.handle.clone(),
            studio.processing_status.clone().unwrap(),
        )
    });
    view.update(cx, |studio, cx| {
        studio.processing_cancel = Some((status.attempt_id, status.connection_epoch));
        cx.notify();
    });
    moves_by_its_title(cx, &view, "processing-cancel");
    view.update(cx, |studio, cx| {
        studio.processing_cancel = None;
        cx.notify();
    });
    action(
        &handle,
        "processing_command",
        json!({"attempt_id":status.attempt_id,
            "expected_connection_epoch":status.connection_epoch,"command":"stop"}),
    );
    settle(cx, &view, "stop confirmed", |studio| {
        studio
            .running_job_progress()
            .is_some_and(|progress| progress.state == "stopped")
    });
    view.read_with(cx, |studio, _| {
        let progress = studio.running_job_progress().unwrap();
        assert!(progress.done_path_length_mm > 0., "{progress:?}");
        let mut artwork = studio
            .retained_attempt_picture()
            .unwrap()
            .view
            .snapshot
            .clone();
        artwork.mode = lasercraft::playback::PlaybackMode::Artwork;
        let head = processed_snapshot(&artwork, &progress).position.unwrap();
        assert_eq!((head.x, head.y), (0., 0.));
    });
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// A job begun on the shared session by another client (as `lasercraft-cli`
/// and MCP do over the socket) opens the same Processing page and progress as
/// one begun with the Process button.
#[gpui::test]
fn shows_progress_of_a_job_begun_by_another_client(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    let client = owner.client();
    action(
        &client,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"wood",
        "manual_distance_mm":10.0,
        "translation":{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"}});
    action(
        &client,
        "begin_prepared_preview",
        json!({"context":context}),
    );
    let candidate = action(&client, "prepare_upload", json!({"context":context}));
    // Passive position reads keep the device briefly busy; a refused begin sent nothing.
    loop {
        settle(cx, &view, "device ready", |_| {
            client.device().upload_admission_readiness
                == lasercraft::device::UploadAdmissionReadiness::Ready
        });
        let begin = client.action(
            "begin_upload",
            json!({"candidate_id":candidate["candidate_id"],
                "expected_connection_epoch":client.device_connection_snapshot().epoch,
                "completion_policy":"simulated_cut"}),
            false,
        );
        if begin.ok {
            break;
        }
        assert_eq!(begin.code.as_deref(), Some("device_busy"), "{begin:?}");
    }
    settle(
        cx,
        &view,
        "Processing page for the other client's job",
        |studio| {
            studio.scene == Scene::Process
                && studio
                    .current_processing_status()
                    .is_some_and(|status| status.state == "prepared")
        },
    );
    assert!(view.read_with(cx, |studio, _| studio.retained_attempt_picture().is_some()));
    simulator.operator(json!({"action":"start"})).unwrap();
    settle(cx, &view, "progress shown", |studio| {
        studio
            .current_processing_status()
            .is_some_and(|status| status.state == "working")
            && studio.running_job_progress().is_some()
    });
    assert!(cx.debug_bounds("processing-progress").is_some());
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Framing ends on its own when the simulator reports the outline traced, and
/// the button goes back to Start framing without the user pressing Stop.
#[gpui::test]
fn framing_ends_on_its_own_and_returns_to_start_framing(cx: &mut TestAppContext) {
    use super::framing_ui::PrimaryAction;
    use lasercraft::upload::{FrameOutcome, FramePhase};
    // Studio events carry the device's end-of-work report.
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    view.update(cx, |studio, cx| {
        studio.open_framing();
        cx.notify();
    });
    let start_framing = |studio: &Studio| {
        let view = studio.frame_presentation();
        view.action == PrimaryAction::ConfigureFrame && view.action_enabled
    };
    settle(cx, &view, "Start framing offered", start_framing);
    click(cx, "frame-primary");
    settle(cx, &view, "frame set up on the machine", |studio| {
        studio.framing.attempt.as_ref().is_some_and(|attempt| {
            attempt.progress.as_ref().is_some_and(|progress| {
                progress.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown
            })
        }) && studio.frame_presentation().action == PrimaryAction::Stop
    });
    simulator.operator(json!({"action":"start"})).unwrap();
    settle(cx, &view, "tracing", |studio| {
        studio.framing.attempt.as_ref().is_some_and(|attempt| {
            attempt
                .progress
                .as_ref()
                .is_some_and(|progress| progress.phase == FramePhase::SimulatedWorking)
        })
    });
    let primary = bounds(cx, "frame-primary");
    // The button goes straight from Stop framing to Start framing: it never
    // disappears or shows another label on the way. The first label is read
    // before the trace ends, which may be over by the next look.
    let label = |studio: &Studio| studio.frame_primary(studio.frame_presentation()).0;
    let labels = std::cell::RefCell::new(vec![view.read_with(cx, |studio, _| label(studio))]);
    // The trace runs to its end; nobody presses Stop.
    simulator
        .operator(json!({"action":"advance","ms":120_000}))
        .unwrap();
    settle(cx, &view, "back to Start framing", |studio| {
        let label = label(studio);
        let mut labels = labels.borrow_mut();
        if labels.last() != Some(&label) {
            labels.push(label);
        }
        studio.scene == Scene::Framing && studio.framing.attempt.is_none() && start_framing(studio)
    });
    assert_eq!(*labels.borrow(), ["Stop framing", "Start framing"]);
    assert_eq!(bounds(cx, "frame-primary"), primary);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let receipt = handle.frame_status().unwrap().progress.unwrap();
    assert_eq!(
        receipt.outcome,
        Some(FrameOutcome::StopAcknowledgedIdleObserved)
    );
    assert!(receipt.device_finished);
    assert_eq!(
        simulator.operator(json!({"action":"query"})).unwrap()["state"]["status"],
        "WORK_STOPED"
    );
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Switching between One frame and Auto regions prepares the new frame by
/// itself (there is no Prepare step) and moves none of the panel's controls.
/// Start framing pressed while the new frame is still being got ready starts
/// it as soon as it is.
#[gpui::test]
fn switching_frame_regions_prepares_by_itself_without_moving_the_panel(cx: &mut TestAppContext) {
    use super::framing_ui::PrimaryAction;
    use lasercraft::framing::FrameRegionMode;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    view.update(cx, |studio, cx| {
        studio.open_framing();
        cx.notify();
    });
    let ready = |mode: FrameRegionMode| {
        move |studio: &Studio| {
            let view = studio.frame_presentation();
            studio.framing.region_mode == mode
                && studio.framing.candidate.as_ref().is_some_and(|candidate| {
                    candidate
                        .regional_geometry
                        .as_ref()
                        .is_some_and(|geometry| geometry.mode == mode)
                })
                && view.action == PrimaryAction::ConfigureFrame
                && view.action_enabled
        }
    };
    settle(
        cx,
        &view,
        "One frame ready",
        ready(FrameRegionMode::OneFrame),
    );
    let selectors = [
        "frame-preview",
        "frame-one-frame",
        "frame-auto-regions",
        "frame-summary",
        "frame-details-toggle",
        "frame-back",
        "frame-primary",
    ];
    let layout = |cx: &mut VisualTestContext| {
        selectors
            .iter()
            .map(|selector| bounds(cx, selector))
            .collect::<Vec<_>>()
    };
    let before = layout(cx);
    for (button, mode) in [
        ("frame-auto-regions", FrameRegionMode::AutoRegions),
        ("frame-one-frame", FrameRegionMode::OneFrame),
    ] {
        click(cx, button);
        let labels = std::cell::RefCell::new(Vec::<&'static str>::new());
        settle(cx, &view, "new frame ready", |studio| {
            let (label, _) = studio.frame_primary(studio.frame_presentation());
            labels.borrow_mut().push(label);
            ready(mode)(studio)
        });
        assert!(
            labels
                .borrow()
                .iter()
                .all(|label| *label == "Start framing"),
            "{:?}",
            labels.borrow()
        );
        assert_eq!(layout(cx), before, "{button} moved the panel");
    }
    // Start pressed while the new frame is still being got ready, even
    // before the old frame is cleared, is kept until it is ready.
    click(cx, "frame-auto-regions");
    view.update(cx, |studio, cx| {
        if studio.framing.region_change_pending {
            studio.frame_start_requested = true;
            studio.poll_frame_queue(cx);
            assert!(
                studio.frame_start_requested,
                "Start dropped mid region change"
            );
        }
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.frame_primary(studio.frame_presentation()),
            ("Start framing", true)
        );
    });
    click(cx, "frame-primary");
    settle(cx, &view, "framing set up", |studio| {
        studio.framing.active_attempt() && studio.frame_presentation().action == PrimaryAction::Stop
    });
    assert_eq!(layout(cx), before);
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Chooses a format, a scope, a resolution and marks in File ▸ Export; the
/// chosen file is written with them and the message says where the marks are.
#[gpui::test]
fn export_panel_writes_the_selection_in_the_chosen_format(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let menu = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(super::EditorMenu::File, "export", window, cx);
                cx.notify();
            })
        });
        bounds(cx, "export-panel");
    };
    // Nothing is selected, so the selection can't be chosen.
    menu(cx);
    click(cx, "export-selection");
    assert!(!view.read_with(cx, |studio, _| studio.export_choice.selection_only));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("export-panel").is_none());

    let id = handle.add_rectangle(20., 30., 40., 10.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "rectangle selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    menu(cx);
    assert!(cx.debug_bounds("export-dpi").is_none(), "only for a PNG");
    click(cx, "export-png");
    click(cx, "export-selection");
    click(cx, "export-marks");
    // A resolution out of range can't be exported.
    click(cx, "export-dpi");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("5");
    click(cx, "export-confirm");
    bounds(cx, "export-panel");
    click(cx, "export-dpi");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("254");
    // Confirm without the desktop's file chooser: take the choice, then
    // answer as the chooser would.
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-export");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-plate.png", std::process::id()));
    view.update(cx, |studio, cx| {
        studio.export_choice = studio.read_export_choice(cx).expect("a complete choice");
        studio.export_dialog = None;
        let guard = studio.guard();
        studio.accept_file_choice(super::FileAction::Export, guard, Some(file.clone()), cx);
    });
    settle(cx, &view, "PNG written", |studio| {
        studio.message.contains("PNG exported")
    });
    view.read_with(cx, |studio, _| {
        assert!(
            studio
                .message
                .contains("Registration marks from X 11.9 Y 21.9 to X 68.1 Y 48.1 mm"),
            "{:?}",
            studio.message
        );
    });
    let picture = image::open(&file).unwrap();
    std::fs::remove_file(file).unwrap();
    // The 40.2 mm of the drawn rectangle, 8 mm and a mark's 4.1 mm each side.
    assert_eq!((picture.width(), picture.height()), (644, 344));
}

/// Imports a DXF through the file chooser path, shows what was skipped and cuts it on the
/// simulator.
#[gpui::test]
fn imports_a_dxf_and_processes_it_to_the_simulator(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/vector-import/plate.dxf");
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        // The chooser lists bitmaps and vectors together; a .dxf is vector artwork.
        studio.accept_file_choice(super::FileAction::ImportBitmap, guard, Some(path), cx);
    });
    settle(cx, &view, "DXF imported", |studio| {
        studio.document.shapes.len() == 6
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Import notes · Text was skipped; convert text to outlines before importing"
        );
        assert_eq!(studio.message.kind, super::notice_ui::Kind::Warning);
        assert!(studio.metadata.can_undo);
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, &view, "job sent to the simulator", |studio| {
        studio
            .upload
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.outcome.is_some())
    });
    let state = simulator.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Opens a LightBurn project through the Open chooser path: it shows what was
/// skipped, its layers and their LightBurn settings, and engraves on the
/// simulator with Lasercraft's own.
#[gpui::test]
fn opens_a_lightburn_project_and_processes_it_to_the_simulator(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lightburn/layer-modes.lbrn2");
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(super::FileAction::Open, guard, Some(path), cx);
    });
    settle(cx, &view, "LightBurn project opened", |studio| {
        studio.document.name.as_deref() == Some("layer-modes")
    });
    view.read_with(cx, |studio, _| {
        let message = &studio.message.text;
        assert!(message.starts_with("Import notes · "), "{message}");
        assert!(message.contains("choose settings for this laser"));
        assert!(studio.metadata.dirty && studio.metadata.path.is_none());
        assert_eq!(studio.geometry.error, None);
        assert_eq!(
            studio.document.layer_title(1),
            "CUT (LightBurn: 35 %, 20 mm/s)"
        );
    });
    let revision = handle.job().preparation_distance.revision;
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":revision}),
    );
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, &view, "job prepared on the simulator", |_| {
        simulator.operator(json!({"action":"query"})).unwrap()["state"]["status"] == "WORK_PREPARED"
    });
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Opens an xTool Studio project through the Open chooser path as a new unsaved project,
/// shows what was skipped and processes its first canvas (every documented object kind,
/// with Studio's settings) on the simulator.
#[gpui::test]
fn opens_a_studio_project_and_processes_it_to_the_simulator(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let path = output.join("coasters.xs");
    std::fs::write(&path, lasercraft::xs_import::sample_xs()).unwrap();
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(super::FileAction::Open, guard, Some(path), cx);
    });
    settle(cx, &view, "Studio project opened", |studio| {
        studio.document.name.as_deref() == Some("Coaster set")
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Import notes · Studio QRCODE objects aren't supported and were skipped"
        );
        assert!(studio.metadata.dirty && studio.metadata.path.is_none());
        assert_eq!(studio.handle.project_tabs().len(), 2);
    });
    click(cx, "sheet-tab-0");
    settle(cx, &view, "Canvas1 active", |studio| {
        studio.document.shapes.len() == 8
    });
    // A new project and sheet are a new physical piece, measured afresh.
    let revision = handle.job().preparation_distance.revision;
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":revision}),
    );
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, &view, "job sent to the simulator", |studio| {
        studio
            .upload
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.outcome.is_some())
    });
    let state = simulator.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// A project dropped on the canvas opens, and one made for another laser power
/// brings a window saying that its power and speed were left behind.
#[gpui::test]
fn a_dropped_lac_project_opens_and_says_its_power_was_left(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    // The simulator has a 20 W laser, the file was made for 10 W.
    let path = output.join("shelf.lac");
    std::fs::write(&path, lasercraft::lac_import::sample_lac()).unwrap();
    let position = center(cx, "canvas-area");
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths([path].into_iter().collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position });
    cx.simulate_event(gpui::FileDropEvent::Ended);
    settle(cx, &view, "window open", Studio::foreign_project_open);
    let panel = cx.debug_bounds("foreign-project").unwrap();
    assert!(panel.top() >= px(0.) && panel.bottom() <= px(740.));
    click(cx, "foreign-project-close");
    settle(cx, &view, "closed", |studio| !studio.foreign_project_open());
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.document.name.as_deref(), Some("shelf"));
        assert_eq!(studio.document.shapes.len(), 6);
        assert_eq!(studio.geometry.past_edge, 0);
        assert!(studio.geometry.error.is_none());
    });
    drop(view);
    drop(simulator);
}

/// A project made for a larger machine opens with a window on what to check,
/// and the parts it leaves over the edge are named in Preview and before Start.
#[gpui::test]
fn a_project_for_another_machine_says_what_to_check(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let path = output.join("stand.xs");
    std::fs::write(&path, lasercraft::xs_import::sample_xs_for_m2()).unwrap();
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(super::FileAction::Open, guard, Some(path), cx);
    });
    settle(cx, &view, "window open", Studio::foreign_project_open);
    // It fits the smallest usual window, and its button can be reached.
    let panel = cx.debug_bounds("foreign-project").unwrap();
    assert!(panel.top() >= px(0.) && panel.bottom() <= px(740.));
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, super::foreign_project_ui::CHECK);
        assert_eq!(studio.geometry.past_edge, 1, "the wide plate");
    });
    moves_by_its_title(cx, &view, "foreign-project");
    click(cx, "foreign-project-close");
    settle(cx, &view, "closed", |studio| !studio.foreign_project_open());
    // The status line opens it again; Escape closes it.
    click(cx, "foreign-project-link");
    settle(cx, &view, "open again", Studio::foreign_project_open);
    press(cx, "escape");
    settle(cx, &view, "closed again", |studio| {
        !studio.foreign_project_open()
    });

    view.update(cx, |studio, cx| studio.start_preview(cx));
    settle(cx, &view, "preview", |studio| {
        studio.scene == Scene::Preview
    });
    assert!(cx.debug_bounds("past-edge-note").is_some());
    view.update(cx, |studio, cx| {
        studio.close_preview();
        cx.notify();
    });
    let revision = handle.job().preparation_distance.revision;
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":revision}),
    );
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    // Beside Start, which the note does not block or push away.
    let note = cx.debug_bounds("past-edge-note").unwrap();
    let start = cx.debug_bounds("process-start").unwrap();
    assert!(note.bottom() <= start.top() && start.bottom() <= px(740.));
    view.read_with(cx, |studio, _| {
        assert!(studio.process_start_readiness(None).0);
    });

    // The first sheet was moved onto the bed: nothing to point out there.
    view.update(cx, |studio, cx| {
        studio.request_upload_back(cx);
        cx.notify();
    });
    settle(cx, &view, "editor", |studio| studio.scene == Scene::Editor);
    click(cx, "sheet-tab-0");
    settle(cx, &view, "Canvas1 active", |studio| {
        studio.document.shapes.len() == 8
    });
    view.read_with(cx, |studio, _| assert_eq!(studio.geometry.past_edge, 0));
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn processes_a_material_test_grid_to_the_simulator(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let mut grid = lasercraft::material_test::MaterialTestGrid::default();
    (grid.columns.count, grid.rows.count) = (2, 2);
    (grid.columns.min, grid.columns.max) = (20., 40.);
    (grid.rows.min, grid.rows.max) = (20., 40.);
    action(
        &handle,
        "create_material_test_grid",
        json!({"grid":grid,"expected_selection_epoch":handle.editor_snapshot().1.selection_epoch}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, &view, "job sent to the simulator", |studio| {
        studio
            .upload
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.outcome.is_some())
    });
    // The simulator's toolpath has each cell's S (% × 10; it reports S / 1000)
    // and speed, and the labels' 50 % at 150 mm/s.
    let mut burns = Vec::new();
    let mut offset = Some(0);
    while let Some(at) = offset {
        let page = simulator
            .operator(json!({"action":"preview","offset":at}))
            .unwrap();
        let playback = &page["playback"];
        assert_eq!(playback["kind"], "job", "{page}");
        for segment in playback["segments"].as_array().unwrap() {
            if segment["laser"] == true {
                burns.push((
                    (segment["power"].as_f64().unwrap() * 1000.).round() as u64,
                    segment["speed_mm_s"].as_f64().unwrap().round() as u64,
                ));
            }
        }
        offset = playback["next_offset"].as_u64();
    }
    burns.sort_unstable();
    burns.dedup();
    assert_eq!(
        burns,
        [(200, 20), (200, 40), (400, 20), (400, 40), (500, 150)]
    );
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn processes_a_generated_box_to_the_simulator(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    action(
        &handle,
        "generate",
        json!({"kind":"box","width_mm":40,"depth_mm":30,"height_mm":20,"lid":"open"}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, &view, "job sent to the simulator", |studio| {
        studio
            .upload
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.outcome.is_some())
    });
    // The simulator burned the five panels' outlines: every burn lies inside
    // the laid-out panels, and together they span all of them.
    let (left, right, burns) = burned_x_span(&simulator);
    let (start, end) = handle
        .document()
        .shapes
        .iter()
        .map(|s| s.bounds())
        .fold((f64::MAX, f64::MIN), |(start, end), (x, _, w, _)| {
            (start.min(x), end.max(x + w))
        });
    assert!(burns > 50, "{burns} burns");
    assert!(
        (right - left - (end - start)).abs() < 1.,
        "burned {left}..{right}, laid out {start}..{end}"
    );
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// The X span of the simulator's laser-on segments and how many there were.
fn burned_x_span(simulator: &Harness) -> (f64, f64, usize) {
    let (mut left, mut right, mut burns) = (f64::MAX, f64::MIN, 0);
    let mut offset = Some(0);
    while let Some(at) = offset {
        let page = simulator
            .operator(json!({"action":"preview","offset":at}))
            .unwrap();
        let playback = &page["playback"];
        assert_eq!(playback["kind"], "job", "{page}");
        for segment in playback["segments"].as_array().unwrap() {
            if segment["laser"] == true {
                burns += 1;
                for key in ["from", "to"] {
                    let x = segment[key][0]
                        .as_f64()
                        .unwrap_or_else(|| panic!("{segment}"));
                    (left, right) = (left.min(x), right.max(x));
                }
            }
        }
        offset = playback["next_offset"].as_u64();
    }
    (left, right, burns)
}

/// An array of numbered labels and a clipped shape on a layer that fills and
/// then cuts: the simulator burns what the job planned from the project says,
/// at the same powers and in the same order.
#[gpui::test]
fn processes_arrays_masks_and_layer_operations_to_the_simulator(cx: &mut TestAppContext) {
    use lasercraft::job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job,
    };
    use std::io::Read;
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let shape = |id: u64| json!({"kind":"shape","id":id});
    for (name, arguments) in [
        (
            "add_rectangle",
            json!({"x":40,"y":40,"width":30,"height":20}),
        ),
        ("add_ellipse", json!({"x":45,"y":35,"width":20,"height":30})),
        (
            "add_text",
            json!({"spec":{"text":"{serial}","font":{"family":"Lato"},"font_size_pt":20,
                "variables":{"serial_start":7}},"placement":{"center_x_mm":55,"baseline_y_mm":80}}),
        ),
        (
            "set_layer",
            json!({"layer":1,"operation":"fill","fill":{"power_percent":20}}),
        ),
        ("add_layer_operation", json!({"layer":1,"operation":"cut"})),
        (
            "set_layer",
            json!({"layer":1,"number":2,"cut":{"power_percent":60}}),
        ),
        (
            "make_clipping_mask",
            json!({"targets":[shape(1), shape(2)],"mask":2}),
        ),
        (
            "array_targets",
            json!({"targets":[shape(1), shape(2), shape(3)],
                "layout":{"kind":"grid","columns":3,"rows":1,"x_spacing":10,"y_spacing":5}}),
        ),
        (
            "set_power_scale",
            json!({"targets":[shape(3)],"percent":50}),
        ),
    ] {
        action(&handle, name, arguments);
    }
    let planned = prepare_ordinary_planar_job(
        &handle.document(),
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Plastic,
            translation: lasercraft::score::PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.),
        },
    )
    .unwrap()
    .gcode;
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    process_on_simulator(cx, &view, &simulator, &output);
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    let name = (0..archive.len())
        .map(|at| archive.by_index(at).unwrap().name().unwrap().into_owned())
        .find(|name| name.ends_with("gcode.txt"))
        .unwrap()
        .to_owned();
    let mut sent = String::new();
    (archive.by_name(&name).unwrap())
        .read_to_string(&mut sent)
        .unwrap();
    // The powers in the order they are used, and how many moves burn.
    let burns = |gcode: &str| -> Vec<String> {
        (gcode.lines())
            .filter(|line| line.starts_with("G1"))
            .filter_map(|line| line.split_once('S').map(|(_, rest)| rest))
            .map(|rest| rest.split(|c: char| c != '.' && !c.is_ascii_digit()).next())
            .map(|power| power.unwrap().to_owned())
            .collect()
    };
    assert_eq!(burns(&sent), burns(&planned));
    for power in ["100", "200", "300", "600"] {
        assert!(burns(&sent).iter().any(|s| s == power), "{power}");
    }
    let (left, right, _) = burned_x_span(&simulator);
    // Two steps of 40 mm, and the clipped part 20 mm wide.
    assert!((right - left - 100.).abs() < 0.3, "{left} to {right}");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// An assistant connected over MCP to the running app follows the `design`
/// prompt: imports SVG art, adds text, sets operations, looks at the picture
/// and groups the result; the owner then processes it to the simulator.
#[gpui::test]
fn processes_an_assistant_design_to_the_simulator(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let server = lasercraft::session::SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap().to_owned();
    let mut mcp = lasercraft::mcp::Server::new(Some(socket));
    fn rpc(
        mcp: &mut lasercraft::mcp::Server,
        method: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        let message = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let reply = mcp.reply(Ok(message.to_string().into_bytes())).unwrap();
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].clone()
    }
    rpc(
        &mut mcp,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"assistant","version":"1"}}),
    );
    let initialized = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert!(mcp.reply(Ok(initialized.to_vec())).is_none());
    let prompt = rpc(
        &mut mcp,
        "prompts/get",
        json!({"name":"design","arguments":{"description":"a fox head outline with my name under it","width_mm":"60"}}),
    );
    let prompt = prompt["messages"][0]["content"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    // Every tool the attached prompt names exists.
    for tool in prompt.split('`').skip(1).step_by(2) {
        assert!(lasercraft::command::spec(tool).is_some(), "{tool}");
    }
    // Guarded tools name the document state of the latest reply.
    let mut session = json!({});
    let mut call = |name: &str, mut arguments: serde_json::Value| {
        if lasercraft::command::spec(name).unwrap().hints.guarded {
            arguments["expected_document_id"] = session["document_id"].clone();
            arguments["expected_revision"] = session["revision"].clone();
        }
        let result = rpc(
            &mut mcp,
            "tools/call",
            json!({"name":name,"arguments":arguments}),
        );
        assert_eq!(result["isError"], false, "{name}: {result}");
        let content = &result["structuredContent"];
        session = content.get("session").unwrap_or(&content["result"]).clone();
        result
    };
    call("session", json!({}));
    let fox = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="63mm" viewBox="0 0 60 63" fill="none" stroke="#000"><path d="M0 0 L18 19 C26 15 34 15 42 19 L60 0 L56 33 C50 50 38 61 30 63 C22 61 10 50 4 33 Z"/><circle cx="20" cy="33" r="3"/><circle cx="40" cy="33" r="3"/><path d="M26 49 Q30 53 34 49 A4 2 0 0 0 26 49 Z"/></svg>"##;
    let art = call("import_svg_design", json!({"svg":fox}))["structuredContent"]["result"].clone();
    let art = json!({"kind":"group","id":art["group_id"]});
    let fonts = call("list_fonts", json!({}));
    let family = fonts["structuredContent"]["result"]["fonts"][0]["family"].clone();
    let text = call(
        "add_text",
        json!({"spec":{"text":"Ric","font":{"family":family},"font_size_pt":36},"placement":{"center_x_mm":150,"baseline_y_mm":195}}),
    )["structuredContent"]["result"]["id"]
        .clone();
    let text = json!({"kind":"shape","id":text});
    for (target, operation) in [(&art, "cut"), (&text, "fill")] {
        call(
            "select_targets",
            json!({"targets":[target],"change":"replace"}),
        );
        call(
            "set_targets_vector_operation",
            json!({"targets":[target],"operation":operation}),
        );
    }
    let picture = call("render_canvas", json!({}));
    assert_eq!(picture["content"][0]["type"], "image", "{picture}");
    call("group_targets", json!({"targets":[art, text]}));
    let preview = call("preview", json!({}));
    let items = preview["structuredContent"]["result"]["preview"]["items"].clone();
    let operations: Vec<_> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["operation"].as_str())
        .collect();
    assert_eq!(
        operations,
        [Some("cut"); 4]
            .into_iter()
            .chain([Some("fill")])
            .collect::<Vec<_>>()
    );
    assert_eq!(handle.document().groups.len(), 2);
    drop(mcp);
    drop(server);

    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.candidate.is_some() && !studio.upload.busy
    });
    click(cx, "process-start");
    settle(cx, &view, "job sent to the simulator", |studio| {
        studio
            .upload
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.outcome.is_some())
    });
    // The burns span the fox's 60 mm width.
    let (left, right, burns) = burned_x_span(&simulator);
    assert!(burns > 20, "{burns} burns");
    assert!((right - left - 60.).abs() < 1., "burned {left}..{right}");
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn device_panel_follows_published_snapshots_without_the_poll_clock(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let connected = view.read_with(cx, |studio, _| {
        assert!(studio.synthetic_simulator);
        studio.upload.connection.clone().unwrap()
    });
    assert_eq!(connected.state, ConnectionState::Connected);
    // An attached client disconnects on another thread; the device
    // subscription installs the snapshot without any poll tick.
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    std::thread::spawn(move || action(&handle, "disconnect_device", json!({})))
        .join()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let (authorized, connection) = view.read_with(cx, |studio, _| {
            (studio.synthetic_simulator, studio.upload.connection.clone())
        });
        if !authorized
            && connection.is_some_and(|c| {
                c.state == ConnectionState::Disconnected && c.pending_operation.is_none()
            })
        {
            break;
        }
        assert!(Instant::now() < deadline, "device panel did not follow");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn the_clock_runs_only_while_something_changes_with_time(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    settle(cx, &view, "idle clock", |studio| !studio.clock_running);
    // The Framing scene ages its position; any notify starts the clock.
    view.update(cx, |studio, cx| {
        studio.scene = Scene::Framing;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |studio, _| studio.clock_running));
    view.update(cx, |studio, cx| {
        studio.scene = Scene::Editor;
        cx.notify();
    });
    settle(cx, &view, "stopped clock", |studio| !studio.clock_running);
}

#[gpui::test]
fn position_and_placement_follow_published_snapshots_without_the_clock(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let epoch = handle.device_connection_snapshot().epoch;
    // Only engine publications wake the view: the clock never advances, so
    // the Studio requests no reads of its own.
    let until = |cx: &mut VisualTestContext, what: &str, done: &dyn Fn(&Studio) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !view.read_with(cx, |studio, _| done(studio)) {
            assert!(Instant::now() < deadline, "{what} did not follow");
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let reader = handle.clone();
    std::thread::spawn(move || reader.refresh_hardware_position(epoch).unwrap())
        .join()
        .unwrap();
    until(cx, "head position", &|studio| {
        studio.hardware_position.is_some()
            && studio.upload_admission_readiness
                == lasercraft::device::UploadAdmissionReadiness::Ready
    });
    let reader = handle.clone();
    until(cx, "idle device", &|_| {
        reader
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    let reader = handle.clone();
    std::thread::spawn(move || reader.refresh_frame_position(epoch).unwrap())
        .join()
        .unwrap();
    until(cx, "placement observation", &|studio| {
        studio
            .placement
            .observation
            .as_ref()
            .is_some_and(|observation| observation.fresh && observation.current_binding)
    });
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn process_review_follows_published_job_snapshots_without_the_poll_clock(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions::default());
    action(
        &owner.client(),
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    draw_rectangle(cx, &view);
    settle(cx, &view, "Distance accepted", |studio| {
        studio
            .automatic_distance
            .ready(studio.upload.setup.distance_mm().ok())
    });
    click(cx, "process");
    if view.read_with(cx, |studio, _| studio.process_tip_open.is_some()) {
        click(cx, "process-tip-continue");
    }
    settle(cx, &view, "Process review open", |studio| {
        studio.scene == Scene::Process && studio.upload.preview.is_some() && !studio.upload.busy
    });
    // An attached client switches the shared viewer on another thread; the
    // job subscription installs it without any poll tick.
    let (handle, snapshot) = view.read_with(cx, |studio, _| {
        let binding = studio.upload.preview.as_ref().unwrap();
        (studio.handle.clone(), binding.view.snapshot.clone())
    });
    let kind = if snapshot.mode == PlaybackMode::Path {
        "show_artwork"
    } else {
        "show_path"
    };
    let control = json!({"expected_generation":snapshot.generation,
        "expected_control_revision":snapshot.control_revision,"command":{"kind":kind}});
    std::thread::spawn(move || action(&handle, "control_prepared_preview", control))
        .join()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let current = view.read_with(cx, |studio, _| {
            studio
                .upload
                .preview
                .as_ref()
                .map(|binding| binding.view.snapshot.clone())
        });
        let current = current.expect("review kept");
        if current.control_revision > snapshot.control_revision {
            assert_ne!(current.mode, snapshot.mode);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "viewer did not follow the job snapshot"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn escape_closes_preview_when_a_geometry_field_had_focus(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    click(cx, "transform-input-0");
    view.update(cx, |studio, _| studio.enter_preview());
    settle(cx, &view, "preview open", |studio| {
        studio.scene == Scene::Preview
    });
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |studio, _| studio.scene != Scene::Preview));
}

/// Preview shows how much of the shared edges is cut once, and its path
/// leaves them out.
#[gpui::test]
fn preview_shows_the_shared_edges_it_left_out(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids = [10., 20.].map(|x| handle.add_rectangle(x, 10., 10., 10.).unwrap());
    let targets = json!(ids.map(|id| json!({"kind":"shape","id":id})));
    for (shared, burned) in [(false, 80.), (true, 70.)] {
        action(
            &handle,
            "patch_targets_process_settings",
            json!({"targets":targets,"mode":"score","patch":{"shared_edges_enabled":shared}}),
        );
        let revision = handle.metadata().revision;
        settle(cx, &view, "option shown", |studio| {
            studio.metadata.revision == revision
        });
        view.update(cx, |studio, cx| {
            studio.enter_preview();
            cx.notify();
        });
        settle(cx, &view, "preview open", |studio| {
            studio.scene == Scene::Preview
        });
        assert_eq!(cx.debug_bounds("preview-shared-edges").is_some(), shared);
        view.read_with(cx, |studio, _| {
            let playback = studio.preview_playback.as_ref().unwrap();
            assert!((playback.total_mm - playback.travel_mm - burned).abs() < 1e-6);
        });
        cx.simulate_keystrokes("escape");
        settle(cx, &view, "preview closed", |studio| {
            studio.scene != Scene::Preview
        });
    }
}

/// Leads and a picked start point, from the Layer tab to Preview, which warns
/// about a lead that cuts into the next object.
#[gpui::test]
fn a_start_point_is_picked_and_leads_are_previewed(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(1100.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.add_rectangle(20., 20., 80., 60.).unwrap();
    let next = handle.add_rectangle(101., 20., 40., 60.).unwrap();
    let target = |id: u64| json!([{"kind":"shape","id":id}]);
    for id in [next, id] {
        action(
            &handle,
            "set_targets_processing_mode",
            json!({"targets":target(id),"mode":"cut"}),
        );
    }
    action(
        &handle,
        "select_targets",
        json!({"targets":target(id),"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
            && studio.metadata.revision == studio.handle.metadata().revision
    });
    click(cx, "panel-tab-layer");
    assert!(cx.debug_bounds("cut-option-lead-in").is_none());
    click(cx, "cut-option-leads");
    let options = |studio: &Studio| {
        let assignment = studio.document.vector_assignment(id).unwrap();
        assignment.cut.settings.cut_options
    };
    settle(cx, &view, "leads on", |studio| {
        options(studio).leads_enabled
    });
    click(cx, "cut-option-lead-in-plus");
    settle(cx, &view, "longer lead-in", |studio| {
        options(studio).lead_in_mm == 2.5
    });
    click(cx, "cut-option-start-place");
    let press = |cx: &mut VisualTestContext, at: (f32, f32)| {
        let at = bed_point(cx, &view, at);
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };
    let starts = || {
        handle
            .document()
            .vector_assignment(id)
            .unwrap()
            .start_points
            .clone()
    };
    // A second click on the outline moves its start.
    press(cx, (50., 20.));
    assert_eq!(starts().len(), 1);
    press(cx, (100., 50.));
    assert_eq!(starts().len(), 1);
    assert!((starts()[0].u - 1.).abs() < 1e-6 && (starts()[0].v - 0.5).abs() < 0.02);
    cx.simulate_keystrokes("escape");
    let preview = |cx: &mut VisualTestContext| {
        settle(cx, &view, "edit shown", |studio| {
            studio.metadata.revision == studio.handle.metadata().revision
        });
        view.update(cx, |studio, cx| {
            studio.enter_preview();
            cx.notify();
        });
        settle(cx, &view, "preview open", |studio| {
            studio.scene == Scene::Preview
        });
        cx.run_until_parked();
    };
    // Both leads run into the object 1 mm to the right.
    preview(cx);
    bounds(cx, "preview-crossing-leads");
    view.read_with(cx, |studio, _| {
        let geometry = studio.preview_geometry.as_ref().unwrap();
        assert_eq!(geometry.crossing_leads.len(), 2);
    });
    cx.simulate_keystrokes("escape");
    settle(cx, &view, "preview closed", |studio| {
        studio.scene != Scene::Preview
    });
    click(cx, "cut-option-start-clear");
    settle(cx, &view, "own start", |studio| {
        let assignment = studio.document.vector_assignment(id).unwrap();
        assignment.start_points.is_empty()
    });
    preview(cx);
    assert!(cx.debug_bounds("preview-crossing-leads").is_none());
}

/// Print and cut from the menu: marks snap to the design, a wrong distance is
/// refused, and the design moves onto the two points marked on the material.
#[gpui::test]
fn print_and_cut_moves_the_design_onto_two_marks(cx: &mut TestAppContext) {
    use crate::marking_ui::{Area, Point, Shape};
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let left = handle.add_rectangle(180., 100., 8., 8.).unwrap();
    handle.add_rectangle(280., 100., 8., 8.).unwrap();
    settle(cx, &view, "drawn", |studio| {
        studio.metadata.revision == studio.handle.metadata().revision
            && studio.document.shapes.len() == 2
    });
    click(cx, "rail-9");
    click(cx, "applications-print-cut");
    bounds(cx, "print-cut-panel");
    let press = |cx: &mut VisualTestContext, at: (f32, f32)| {
        let at = bed_point(cx, &view, at);
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };
    let line = |cx: &mut VisualTestContext, a: (f64, f64), b: (f64, f64)| {
        view.update(cx, |studio, cx| {
            let points = [a, b].map(|(x, y)| Point { x, y }).to_vec();
            studio.marking.areas = vec![Area {
                id: "marks".into(),
                shape: Shape::Line,
                points,
                circle: None,
            }];
            cx.notify();
        });
        cx.run_until_parked();
    };
    // Near the centres of the squares, which are 100 mm apart.
    press(cx, (184.4, 104.4));
    press(cx, (283.6, 103.6));
    assert!(cx.debug_bounds("print-cut-result").is_none());
    line(cx, (100., 150.), (212., 150.));
    bounds(cx, "print-cut-refused");
    click(cx, "print-cut-align");
    let square = |document: &lasercraft::model::Document| {
        let (x, y, ..) = document.shapes[0].bounds();
        (x, y)
    };
    assert_eq!(square(&handle.document()), (180., 100.));
    // 0.4 mm too far apart: 0.2 mm off at each mark.
    line(cx, (100., 150.), (200.4, 150.));
    bounds(cx, "print-cut-result");
    click(cx, "print-cut-align");
    settle(cx, &view, "aligned", |studio| studio.print_cut.is_none());
    let (x, y) = square(&handle.document());
    assert!(
        (x - 96.2).abs() < 1e-6 && (y - 146.).abs() < 1e-6,
        "{x} {y}"
    );
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Design aligned: turned 0.00°, marks 0.2 mm off · Undo puts it back"
        );
    });
    action(&handle, "undo", json!({}));
    assert_eq!(square(&handle.document()), (180., 100.));
    // In the other order the design turns half round; Swap puts that right,
    // and Escape leaves without moving anything.
    settle(cx, &view, "undone", |studio| {
        studio.metadata.revision == studio.handle.metadata().revision
    });
    click(cx, "rail-9");
    click(cx, "applications-print-cut");
    press(cx, (184.4, 104.4));
    press(cx, (283.6, 103.6));
    line(cx, (200., 150.), (100., 150.));
    click(cx, "print-cut-swap");
    click(cx, "print-cut-scale");
    bounds(cx, "print-cut-result");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |studio, _| studio.print_cut.is_none()));
    assert!(handle.document().shapes.iter().any(|s| s.id() == left));
    assert_eq!(square(&handle.document()), (180., 100.));
}

/// A full key press. `simulate_keystrokes` sends only key-down, but GPUI
/// turns Enter and Space into clicks on key-up.
fn press(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(Box::leak(key.to_owned().into_boxed_str())).unwrap(),
    });
    cx.run_until_parked();
}

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
}

fn sheet_ids(cx: &mut VisualTestContext, view: &Entity<Studio>) -> Vec<u64> {
    view.read_with(cx, |studio, _| {
        studio.sheets.tabs.iter().map(|tab| tab.id).collect()
    })
}

fn active_sheet(cx: &mut VisualTestContext, view: &Entity<Studio>) -> u64 {
    view.read_with(cx, |studio, _| studio.metadata.active_sheet_id)
}

/// Where sheet tab `index` can be clicked, if enough of it is in view: at
/// least half of the tab, or half of the strip when the strip is narrower.
fn visible_tab(cx: &mut VisualTestContext, index: usize) -> Option<Point<Pixels>> {
    let strip = bounds(cx, "sheet-tabs-scroll");
    let tab = bounds(cx, &format!("sheet-tab-{index}"));
    let shown = strip.intersect(&tab);
    (shown.size.width >= tab.size.width.min(strip.size.width) / 2.).then(|| shown.center())
}

fn add_sheets(cx: &mut VisualTestContext, view: &Entity<Studio>, count: usize) {
    for added in 1..=count {
        click(cx, "sheet-add");
        settle(cx, view, "sheet added", |studio| {
            studio.sheets.tabs.len() == added + 1
        });
    }
}

#[gpui::test]
fn every_sheet_tab_stays_reachable_when_tabs_overflow(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    add_sheets(cx, &view, 14);
    let ids = sheet_ids(cx, &view);
    // From wide down to the window's minimum width, and back.
    for width in [1600., 800., 1100.] {
        resize(cx, width, 740.);
        // Keyboard: Home and End reach and reveal the ends of the strip.
        let last = ids.len() - 1;
        cx.simulate_keystrokes("home");
        settle(cx, &view, "first sheet", |studio| {
            studio.metadata.active_sheet_id == ids[0]
        });
        assert!(
            visible_tab(cx, 0).is_some(),
            "first tab hidden at {width}px"
        );
        cx.simulate_keystrokes("end");
        settle(cx, &view, "last sheet", |studio| {
            studio.metadata.active_sheet_id == ids[last]
        });
        assert!(
            visible_tab(cx, last).is_some(),
            "last tab hidden at {width}px"
        );
        // Pointer: from the start, the arrows bring every tab into view.
        for _ in 0..ids.len() * 2 {
            click(cx, "sheet-scroll-left");
        }
        for (index, id) in ids.iter().enumerate() {
            for _ in 0..ids.len() * 2 {
                if visible_tab(cx, index).is_some() {
                    break;
                }
                click(cx, "sheet-scroll-right");
            }
            let at = visible_tab(cx, index)
                .unwrap_or_else(|| panic!("tab {index} unreachable at {width}px"));
            cx.simulate_click(at, Modifiers::none());
            settle(cx, &view, "sheet switched", |studio| {
                studio.metadata.active_sheet_id == *id
            });
        }
    }
}

#[gpui::test]
fn sheet_menu_works_from_the_keyboard_dismisses_and_survives_resize(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let menu_open =
        |cx: &mut VisualTestContext| view.read_with(cx, |studio, _| studio.sheets.dialog.is_some());
    let inside_window = |cx: &mut VisualTestContext, width: f32, height: f32| {
        let menu = bounds(cx, "sheet-context-menu");
        assert!(
            menu.left() >= px(0.)
                && menu.top() >= px(0.)
                && menu.right() <= px(width)
                && menu.bottom() <= px(height),
            "menu {menu:?} outside {width}x{height}"
        );
    };
    let right_click = |cx: &mut VisualTestContext| {
        let at = center(cx, "sheet-tab-0");
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    };

    // Right-click opens a compact menu; it stays on screen as the window shrinks.
    right_click(cx);
    settle(cx, &view, "menu open", |studio| {
        studio.sheets.dialog.is_some()
    });
    inside_window(cx, 1100., 740.);
    for (width, height) in [(800., 560.), (1600., 1000.), (1100., 740.)] {
        resize(cx, width, height);
        assert!(menu_open(cx), "resize closed the menu");
        inside_window(cx, width, height);
    }

    // Keyboard: Down moves from Rename to Duplicate and Enter runs it.
    cx.simulate_keystrokes("down");
    press(cx, "enter");
    settle(cx, &view, "sheet duplicated", |studio| {
        studio.sheets.tabs.len() == 2 && studio.sheets.dialog.is_none()
    });

    // Shift+F10 on the focused tab reopens it; Escape dismisses it.
    let active = active_sheet(cx, &view);
    cx.simulate_keystrokes("shift-f10");
    settle(cx, &view, "menu reopened", |studio| {
        studio.sheets.dialog.is_some()
    });
    cx.simulate_keystrokes("escape");
    assert!(!menu_open(cx), "Escape left the menu open");

    // A click outside dismisses it without acting on what lies beneath.
    right_click(cx);
    settle(cx, &view, "menu open again", |studio| {
        studio.sheets.dialog.is_some()
    });
    let outside = bed_point(cx, &view, (150., 150.));
    cx.simulate_click(outside, Modifiers::none());
    cx.run_until_parked();
    assert!(!menu_open(cx), "outside click left the menu open");
    assert_eq!(sheet_ids(cx, &view).len(), 2);
    assert_eq!(active_sheet(cx, &view), active);
    assert!(view.read_with(cx, |studio, _| studio.document.shapes.is_empty()));
}

/// Fixture: imports `svg` as one group and places its top-left at `at` mm.
fn import_svg(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
    svg: &str,
    at: (f64, f64),
) -> Vec<u64> {
    let ids = |cx: &mut VisualTestContext| -> Vec<u64> {
        view.read_with(cx, |studio, _| {
            studio.document.shapes.iter().map(Shape::id).collect()
        })
    };
    let before = ids(cx);
    let action = |cx: &mut VisualTestContext, name: &str, args: serde_json::Value| {
        let reply = view.read_with(cx, |studio, _| studio.handle.action(name, args, false));
        assert!(reply.ok, "{name}: {reply:?}");
    };
    action(cx, "import_svg_design", json!({ "svg": svg }));
    let imported = |studio: &Studio| {
        lasercraft::controller::resolve_target_leaf_ids(
            &studio.document,
            &studio.selection.observed.targets,
        )
        .is_ok_and(|ids| !ids.is_empty() && ids.iter().all(|id| !before.contains(id)))
    };
    settle(cx, view, "import selected", imported);
    for (axis, value) in [("x", at.0), ("y", at.1)] {
        let (targets, epoch) = view.read_with(cx, |studio, _| {
            let observed = &studio.selection.observed;
            (json!(observed.targets), observed.epoch)
        });
        action(
            cx,
            "set_targets_position",
            json!({"targets":targets,"expected_selection_epoch":epoch,"axis":axis,"value":value}),
        );
        settle(cx, view, "import placed", |studio| {
            imported(studio)
                && lasercraft::controller::targets_bounds_in(
                    &studio.document,
                    &studio.selection.observed.targets,
                )
                .is_ok_and(|b| (if axis == "x" { b.x } else { b.y } - value).abs() < 1e-6)
        });
    }
    ids(cx)
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect()
}

fn shape_bounds(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
) -> Vec<(u64, (f64, f64, f64, f64))> {
    view.read_with(cx, |studio, _| {
        studio
            .document
            .shapes
            .iter()
            .map(|shape| (shape.id(), shape.bounds()))
            .collect()
    })
}

fn shape_center(cx: &mut VisualTestContext, view: &Entity<Studio>, id: u64) -> (f32, f32) {
    let (_, (x, y, w, h)) = shape_bounds(cx, view)
        .into_iter()
        .find(|(shape, _)| *shape == id)
        .unwrap();
    ((x + w / 2.) as f32, (y + h / 2.) as f32)
}

#[gpui::test]
fn dragging_a_shape_partly_off_the_bed_keeps_it_there(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let ids = import_svg(
        cx,
        &view,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm"
            viewBox="0 0 300 300"><rect x="0" y="0" width="40" height="20"
            fill="none" stroke="black"/></svg>"#,
        (240., 100.),
    );
    let center = shape_center(cx, &view, ids[0]);
    let at = bed_point(cx, &view, center);
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "rectangle selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    // 40 mm right: half the rectangle now hangs past the right edge.
    let to = bed_point(cx, &view, (center.0 + 40., center.1));
    drag(cx, at, to);
    settle(cx, &view, "rectangle moved off the edge", |studio| {
        let (x, _, w, _) = studio.document.shapes[0].bounds();
        (x - 280.).abs() < 0.5 && (w - 40.).abs() < 1e-6
    });
    let message = view.read_with(cx, |studio, _| studio.message.clone());
    assert!(!message.contains("outside"), "{message}");
}

#[gpui::test]
fn dragging_blank_space_inside_a_selection_moves_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    // Exact moves: nothing snaps.
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(&handle, "set_snapping", json!({"objects": false}));
    settle(cx, &view, "snapping off", |studio| {
        !studio.snap_aids.snapping.objects
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.drawing.tool),
        Tool::Select
    );
    let svg = |body: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm"
                viewBox="0 0 300 300"><g fill="none" stroke="black">{body}</g></svg>"#
        )
    };
    let sparse = import_svg(
        cx,
        &view,
        &svg(r#"<rect x="20" y="20" width="10" height="10"/>
            <rect x="110" y="110" width="10" height="10"/>"#),
        (40., 40.),
    );
    let rotated = import_svg(
        cx,
        &view,
        &svg(r#"<g transform="rotate(30 225 70)">
            <rect x="170" y="60" width="20" height="20"/>
            <rect x="260" y="60" width="20" height="20"/></g>"#),
        (160., 20.),
    );
    let nested = import_svg(
        cx,
        &view,
        &svg(r#"<g><rect x="20" y="180" width="10" height="10"/>
            <rect x="20" y="270" width="10" height="10"/></g>
            <rect x="260" y="225" width="10" height="10"/>"#),
        (30., 180.),
    );
    assert_eq!((sparse.len(), rotated.len(), nested.len()), (2, 2, 3));
    // Each case selects whole groups by clicking one member of each (or keeps
    // the selection), then drags from the blank midpoint between two members.
    let several = [sparse[0], nested[0]];
    let cases: [(&[u64], (u64, u64), f32); 6] = [
        (&sparse[..1], (sparse[0], sparse[1]), 0.),
        (&rotated[..1], (rotated[0], rotated[1]), 0.),
        (&nested[..1], (nested[0], nested[2]), 0.),
        (&several, (sparse[1], nested[0]), 0.),
        // Ctrl+wheel to the zoom limits, centred on the blank point.
        (&[], (sparse[1], nested[0]), 4000.),
        (&[], (sparse[1], nested[0]), -8000.),
    ];
    for (case, (clicked, (a, b), wheel)) in cases.into_iter().enumerate() {
        let (a, b) = (shape_center(cx, &view, a), shape_center(cx, &view, b));
        let gap = ((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
        if wheel != 0. {
            let position = bed_point(cx, &view, gap);
            cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(wheel))),
                modifiers: Modifiers::control(),
                touch_phase: TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            cx.run_until_parked();
        }
        // Select by clicking a member of each group; Shift adds.
        for (index, id) in clicked.iter().enumerate() {
            let center = shape_center(cx, &view, *id);
            let at = bed_point(cx, &view, center);
            let modifiers = if index == 0 {
                Modifiers::none()
            } else {
                Modifiers::shift()
            };
            cx.simulate_click(at, modifiers);
            settle(cx, &view, &format!("{clicked:?} selected"), |studio| {
                studio.selection.observed.targets.len() == index + 1
                    && lasercraft::controller::resolve_target_leaf_ids(
                        &studio.document,
                        &studio.selection.observed.targets,
                    )
                    .is_ok_and(|ids| clicked[..=index].iter().all(|id| ids.contains(id)))
            });
        }
        let (targets, selected, scale, zoom) = view.read_with(cx, |studio, _| {
            let layout = drawing_ui::current_layout(&studio.drawing_layout).unwrap();
            let local = (gap.0 * layout.scale, gap.1 * layout.scale);
            assert!(
                matches!(
                    studio.canvas_hit(layout.scale, local),
                    super::CanvasHit::Empty
                ),
                "drag start is not blank"
            );
            (
                studio.selection.observed.targets.clone(),
                lasercraft::controller::resolve_target_leaf_ids(
                    &studio.document,
                    &studio.selection.observed.targets,
                )
                .unwrap(),
                layout.scale,
                studio.zoom,
            )
        });
        if wheel > 0. {
            assert_eq!(zoom, 800);
        } else if wheel < 0. {
            assert_eq!(zoom, 10);
        }
        let before = shape_bounds(cx, &view);
        // About 5 mm, alternating direction so everything stays on the page.
        let step = if case % 2 == 0 { 1. } else { -1. } * (5. * scale).max(4.);
        let from = bed_point(cx, &view, gap);
        drag(cx, from, point(from.x + px(step), from.y + px(step)));
        settle(cx, &view, "move applied", |studio| {
            studio.canvas_gesture.is_none() && studio.queued_selection.is_none()
        });
        let d = f64::from(step / scale);
        for ((id, old), (_, new)) in before.iter().zip(shape_bounds(cx, &view)) {
            let moved = if selected.contains(id) { d } else { 0. };
            assert!(
                (new.0 - old.0 - moved).abs() < 1e-3 && (new.1 - old.1 - moved).abs() < 1e-3,
                "shape {id} at zoom {zoom}: {old:?} -> {new:?}, expected move {moved:?}"
            );
        }
        assert_eq!(
            view.read_with(cx, |studio, _| studio.selection.observed.targets.clone()),
            targets
        );
    }
}

#[gpui::test]
fn mark_area_panel_reaches_a_long_list_of_regions_from_the_keyboard(cx: &mut TestAppContext) {
    const REGIONS: usize = 12;
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    let handle = owner.client();
    // Fixture: a vendor capture holding many rectangles, through public actions
    // and the simulator's crosshair, as the engine marking tests do.
    let status = || action(&handle, "mark_area_status", json!({}))["marking"].clone();
    let wait = |what: &str, ready: &dyn Fn(&serde_json::Value) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready(&status()) {
            assert!(Instant::now() < deadline, "{what}: {}", status());
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let issue = |name: &str, mut args: serde_json::Value| {
        let current = status();
        args["marking_id"] = current["draft"]["id"].clone();
        args["expected_marking_revision"] = current["marking_revision"].clone();
        action(&handle, name, args);
    };
    action(
        &handle,
        "mark_area_open",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,
            "include_existing":false,"shape":"rectangle"}),
    );
    wait("guide", &|s| s["draft"]["phase"] == "guide");
    issue("mark_area_start", json!({"shape":"rectangle"}));
    wait("collecting", &|s| s["draft"]["phase"] == "collecting");
    for region in 0..REGIONS {
        for (count, corner) in [(1, 0.), (2, 10.)] {
            let at = 10. + 20. * region as f64 + corner;
            simulator
                .operator(json!({"action":"vendor_mark_point","reported_x":at,"reported_y":at}))
                .unwrap();
            wait("point", &|s| {
                s["draft"]["temporary"]
                    .as_array()
                    .is_some_and(|p| p.len() == count)
            });
        }
        issue("mark_area_end", json!({}));
        wait("region", &|s| {
            s["draft"]["regions"]
                .as_array()
                .is_some_and(|r| r.len() == region + 1)
                && s["draft"]["phase"] == "collecting"
        });
    }
    let region_ids = || -> Vec<String> {
        status()["draft"]["regions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|region| region["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let ids = region_ids();

    // The window adopts the capture and shows its regions in the panel.
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    settle(cx, &view, "capture panel open", |studio| {
        studio.marking.modal == super::MarkingModal::Capture
            && studio.marking_region_focus.len() == REGIONS
    });
    let focused = |cx: &mut VisualTestContext, index: usize, part: usize| {
        cx.update(|window, cx| view.read(cx).marking_region_focus[index][part].is_focused(window))
    };
    let tab_to = |cx: &mut VisualTestContext, index: usize, part: usize| {
        for _ in 0..REGIONS * 2 + 10 {
            if focused(cx, index, part) {
                break;
            }
            cx.simulate_keystrokes("tab");
        }
        assert!(focused(cx, index, part), "Tab never reaches region {index}");
    };
    let shown = |cx: &mut VisualTestContext, selector: String| {
        let strip = bounds(cx, "marking-region-strip");
        let element = bounds(cx, &selector);
        assert!(
            element.left() >= strip.left() - px(0.5) && element.right() <= strip.right() + px(0.5),
            "{selector} {element:?} is outside the visible strip {strip:?}"
        );
    };
    // Tab visits every region in order, keeps it in view, and Enter selects it.
    for (index, id) in ids.iter().enumerate() {
        tab_to(cx, index, 0);
        shown(cx, format!("marking-region-{index}"));
        press(cx, "enter");
        settle(cx, &view, "region selected", |studio| {
            studio
                .marking
                .draft
                .as_ref()
                .and_then(|d| d.selected_region_id.as_deref())
                == Some(id.as_str())
                && studio.marking.pending.is_none()
        });
    }
    // Tab on round to the first region's delete button; Enter deletes
    // exactly that region.
    tab_to(cx, 0, 1);
    shown(cx, "marking-region-delete-0".into());
    press(cx, "enter");
    settle(cx, &view, "region deleted", |studio| {
        studio.marking.pending.is_none()
            && studio
                .marking
                .draft
                .as_ref()
                .is_some_and(|d| d.regions.len() == REGIONS - 1)
    });
    assert_eq!(region_ids(), ids[1..]);
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn mark_area_refused_for_homing_offers_home_and_home_runs(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    simulator
        .operator(json!({"action":"startup_homing","interrupted":true,"active":false}))
        .unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    view.update(cx, |studio, cx| studio.open_mark_area(cx));
    settle(cx, &view, "homing refusal shown", |studio| {
        studio.marking.modal == super::MarkingModal::Interrupted && studio.marking.offers_home()
    });
    // Nothing was captured, so no draft is left to block Home or to discard.
    assert!(view.read_with(cx, |studio, _| studio.marking.draft.is_none()));
    assert!(cx.debug_bounds("marking-retire").is_none());
    click(cx, "marking-home");
    settle(cx, &view, "dialog closed", |studio| {
        studio.marking.modal == super::MarkingModal::Closed
    });
    let (panel, section) = (
        inspector(cx).unwrap(),
        cx.debug_bounds("head-section").expect("Move head shown"),
    );
    assert!(section.top() >= panel.top() && section.bottom() <= panel.bottom());
    // The simulated machine homes on its own clock.
    let homed = || {
        simulator
            .operator(json!({"action":"advance","ms":500}))
            .unwrap();
        simulator.operator(json!({"action":"query"})).unwrap()["state"]["startup_homing"]["interrupted"]
            == false
    };
    settle(cx, &view, "Home admitted and finished", |_| homed());
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

/// Runs ready work only: GPUI's clock never advances, so the 100 ms poll loop
/// never ticks and only publications can change the window.
fn follow(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
    what: &str,
    ready: impl Fn(&Studio) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if view.read_with(cx, |studio, _| ready(studio)) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn mark_area_distance_and_process_selection_follow_publications_without_the_poll_loop(
    cx: &mut TestAppContext,
) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    let handle = owner.client();
    action(
        &handle,
        "mark_area_open",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,
            "include_existing":false,"shape":"rectangle"}),
    );
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let draft = |studio: &Studio, phase: &str| {
        studio
            .marking
            .draft
            .as_ref()
            .is_some_and(|draft| draft.phase == phase)
    };
    follow(cx, &view, "capture guide", |studio| draft(studio, "guide"));
    let marking = action(&handle, "mark_area_status", json!({}))["marking"].clone();
    action(
        &handle,
        "mark_area_start",
        json!({"marking_id":marking["draft"]["id"],
            "expected_marking_revision":marking["marking_revision"],"shape":"rectangle"}),
    );
    follow(cx, &view, "collecting", |studio| {
        draft(studio, "collecting")
    });
    // A captured point reaches the window with its device publication.
    simulator
        .operator(json!({"action":"vendor_mark_point","reported_x":10.,"reported_y":10.}))
        .unwrap();
    follow(cx, &view, "captured point", |studio| {
        studio
            .marking
            .draft
            .as_ref()
            .is_some_and(|draft| draft.temporary.len() == 1)
    });

    // Distance and the ordinary Process selection set elsewhere arrive too.
    let revision = handle.job().preparation_distance.revision;
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":12.5,"expected_preparation_revision":revision}),
    );
    follow(cx, &view, "Distance", |studio| {
        studio
            .automatic_distance
            .current
            .as_ref()
            .is_some_and(|current| current.value_mm == Some(12.5))
    });
    let metadata = handle.metadata();
    let selected = handle
        .set_ordinary_process_context(
            &metadata.document_id,
            metadata.revision,
            lasercraft::process_preparation::OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy:
                    lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
                material: lasercraft::process_preparation::ProcessMaterialSelection::UnknownWithoutDetail {},
                placement:
                    lasercraft::process_preparation::ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
            },
            handle.job().ordinary_selection.0,
        )
        .unwrap();
    follow(cx, &view, "Process selection", |studio| {
        studio
            .ordinary_process
            .observed
            .map(|observed| observed.revision)
            == Some(selected.selection_revision)
    });
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn geometry_fields_refuse_invalid_sizes_and_move_with_one_undo(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let document =
        |cx: &mut VisualTestContext| view.read_with(cx, |studio, _| studio.handle.document());
    let drawn = document(cx);
    let type_into = |cx: &mut VisualTestContext, field: usize, value: &str| {
        click(cx, &format!("transform-input-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };

    // A zero width is refused beside the field and leaves the design alone.
    type_into(cx, 2, "0");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.message.clone()),
        "Size must be finite and greater than zero"
    );
    assert_eq!(document(cx), drawn);
    // Escape drops the draft and returns focus to the canvas.
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |studio, _| !studio.transform_pending()));

    // X moves the rectangle; one Undo from the canvas puts it back.
    type_into(cx, 0, "80");
    settle(cx, &view, "rectangle moved", |studio| {
        (studio.document.shapes[0].bounds().0 - 80.).abs() < 1e-6
    });
    assert_eq!(
        document(cx).shapes[0].bounds().2,
        drawn.shapes[0].bounds().2
    );
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "move undone", |studio| {
        studio.document.shapes == drawn.shapes
    });
}

/// Buttons, arrows and the focused wheel step a number; a run is one undo step.
#[gpui::test]
fn number_fields_step_with_buttons_arrows_and_the_focused_wheel(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    view.read_with(cx, |s, _| {
        s.handle.add_rectangle(80., 100., 40., 20.).unwrap();
    });
    view.update(cx, |s, cx| {
        s.refresh();
        s.composition_action(super::CompositionAction::SelectAll);
        cx.notify();
    });
    settle(cx, &view, "selected", |s| {
        !s.selection.observed.targets.is_empty()
    });
    let wheel = |cx: &mut VisualTestContext, at: Point<Pixels>, delta: ScrollDelta| {
        cx.simulate_event(ScrollEvent {
            position: at,
            delta,
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
    };
    let x_is = |cx: &mut VisualTestContext, wanted: f64, revision: u64| {
        settle(cx, &view, &format!("x {wanted}"), |s| {
            !s.transform_pending() && (s.document.shapes[0].bounds().0 - wanted).abs() < 1e-9
        });
        view.read_with(cx, |s, _| assert_eq!(s.metadata.revision, revision));
    };
    let start = view.read_with(cx, |s, _| s.metadata.revision);

    // Unfocused, the wheel changes nothing.
    let field = center(cx, "transform-input-0");
    wheel(cx, field, ScrollDelta::Lines(point(0., 1.)));
    x_is(cx, 80., start);
    assert!(!view.read_with(cx, |s, _| s.transform_pending()));

    // Three presses of the button, then the same field from the keyboard.
    for _ in 0..3 {
        click(cx, "transform-step-0-more");
    }
    x_is(cx, 83., start + 1);
    cx.simulate_keystrokes("up up shift-up secondary-down down");
    x_is(cx, 93.9, start + 2);
    wheel(cx, field, ScrollDelta::Lines(point(0., -1.)));
    // Touchpad travel adds up to a step.
    wheel(cx, field, ScrollDelta::Pixels(point(px(0.), px(-12.))));
    wheel(cx, field, ScrollDelta::Pixels(point(px(0.), px(-12.))));
    x_is(cx, 91.9, start + 3);

    // Each run is undone at once.
    for wanted in [93.9, 83., 80.] {
        view.update(cx, |s, cx| {
            s.undo();
            cx.notify();
        });
        settle(cx, &view, "undone", |s| {
            (s.document.shapes[0].bounds().0 - wanted).abs() < 1e-9
        });
    }

    // A decimal comma; two separators are refused.
    click(cx, "transform-input-0");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("12,5");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "comma", |s| {
        s.document.shapes[0].bounds().0 == 12.5
    });
    let revision = view.read_with(cx, |s, _| s.metadata.revision);
    click(cx, "transform-input-0");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("1,234.5");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(s.metadata.revision, revision);
        assert!(s.transform_draft.as_ref().unwrap().error.is_some());
    });
    cx.simulate_keystrokes("escape");

    // Layer settings step through the same field and stop at their limit.
    let power = |s: &Studio| {
        s.document
            .processing_settings(s.selected)
            .unwrap()
            .active_settings()
            .power_percent
    };
    let before = view.read_with(cx, |s, _| power(s));
    for _ in 0..2 {
        click(cx, "processing-step-0-more");
    }
    settle(cx, &view, "power", |s| {
        !s.processing_settings_pending() && power(s) == before + 2.
    });
    cx.simulate_keystrokes(&["shift-up"; 12].join(" "));
    settle(cx, &view, "full power", |s| {
        !s.processing_settings_pending() && power(s) == 100.
    });
}

#[gpui::test]
fn the_object_tab_edits_size_and_angle_from_the_picked_points(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    view.read_with(cx, |studio, _| {
        studio.handle.add_rectangle(80., 100., 40., 20.).unwrap();
    });
    view.update(cx, |studio, cx| {
        studio.refresh();
        studio.composition_action(super::CompositionAction::SelectAll);
        cx.notify();
    });
    settle(cx, &view, "selected", |s| {
        !s.selection.observed.targets.is_empty()
    });
    let type_only = |cx: &mut VisualTestContext, field: usize, value: &str| {
        click(cx, &format!("transform-input-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    };
    let values = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| {
            [0, 1, 2, 3, 4].map(|field| s.inline_transform_value(field))
        })
    };
    let reads = |cx: &mut VisualTestContext, wanted: [&str; 5]| {
        settle(cx, &view, &format!("{wanted:?}"), |s| {
            !s.transform_pending()
                && [0, 1, 2, 3, 4].map(|field| s.inline_transform_value(field)) == wanted
        });
    };
    // The fields sit in the panel.
    let panel = inspector(cx).unwrap();
    for field in 0..5 {
        let input = bounds(cx, &format!("transform-input-{field}"));
        assert!(input.left() >= panel.left() && input.right() <= panel.right());
    }
    reads(cx, ["80", "100", "40", "20", "0"]);

    // The bottom right corner: X and Y read it, and it stays put.
    click(cx, "transform-anchor-8");
    reads(cx, ["120", "120", "40", "20", "0"]);
    let revision = view.read_with(cx, |s, _| s.metadata.revision);
    type_only(cx, 2, "30");
    cx.simulate_keystrokes("enter");
    reads(cx, ["120", "120", "30", "20", "0"]);
    assert_eq!(
        view.read_with(cx, |s, _| s.metadata.revision),
        revision + 1,
        "one step"
    );
    // The ratio lock keeps the same corner.
    click(cx, "transform-aspect");
    type_only(cx, 3, "40");
    cx.simulate_keystrokes("enter");
    reads(cx, ["120", "120", "60", "40", "0"]);
    // Picking another point first applies what was typed for the old one.
    type_only(cx, 0, "130");
    // It is below the fields, out of what scrolls.
    let notice = cx.debug_bounds("transform-notice").expect("the notice");
    assert!(notice.size.height > px(0.));
    click(cx, "transform-anchor-0");
    reads(cx, ["70", "80", "60", "40", "0"]);

    // The angle turns around its own point: the top left corner stays, so a
    // quarter turn puts the box to its left.
    click(cx, "rotation-pivot-0");
    type_only(cx, 4, "90");
    cx.simulate_keystrokes("enter");
    reads(cx, ["30", "80", "40", "60", "90"]);
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("secondary-z");
    reads(cx, ["70", "80", "60", "40", "0"]);

    // Arrow keys move the point and stop at the edge.
    click(cx, "transform-anchor-0");
    cx.simulate_keystrokes("right left left down");
    assert_eq!(
        view.read_with(cx, |s, _| s.transform_reference.anchor),
        lasercraft::handles::ResizeAnchor::Left
    );
    assert_eq!(values(cx)[1], "100");

    // A refused value stays visible with Cancel, on any tab.
    type_only(cx, 2, "0");
    cx.simulate_keystrokes("enter");
    click(cx, "panel-tab-machine");
    assert!(cx.debug_bounds("transform-notice").is_some());
    let (cancel, panel) = (bounds(cx, "transform-cancel"), inspector(cx).unwrap());
    assert!(cancel.right() <= panel.right(), "{cancel:?} {panel:?}");
    click(cx, "transform-cancel");
    assert!(view.read_with(cx, |s, _| !s.transform_pending()));
    reads(cx, ["70", "100", "60", "40", "0"]);

    // A skew is added once and its field goes back to 0.
    let revision = view.read_with(cx, |s, _| s.metadata.revision);
    type_only(cx, 5, "45");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "slanted", |s| {
        !s.transform_pending()
            && s.inline_transform_value(2) == "100"
            && s.inline_transform_value(5) == "0"
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!view.read_with(cx, |s, _| s.transform_pending()));
    assert_eq!(view.read_with(cx, |s, _| s.metadata.revision), revision + 1);
    // Too steep an angle is refused and stays visible.
    type_only(cx, 6, "85");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "refused", |s| {
        s.transform_draft
            .as_ref()
            .is_some_and(|draft| draft.error.is_some())
    });
    assert_eq!(view.read_with(cx, |s, _| s.metadata.revision), revision + 1);
    let field = bounds(cx, "transform-input-6");
    assert!(field.right() <= inspector(cx).unwrap().right());
    click(cx, "transform-cancel");
}

#[gpui::test]
fn details_dialog_blocks_the_editor_and_closes_with_escape_or_back(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let drawn = view.read_with(cx, |studio, _| studio.handle.document());
    let scene = |cx: &mut VisualTestContext| view.read_with(cx, |studio, _| studio.scene);
    for close in ["escape", "upload-back"] {
        click(cx, "sidebar-diagnostics");
        assert_eq!(scene(cx), Scene::Upload);
        // Editor shortcuts and canvas clicks do not reach the design behind it.
        cx.simulate_keystrokes("secondary-z delete");
        let blank = bed_point(cx, &view, (200., 200.));
        cx.simulate_click(blank, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(scene(cx), Scene::Upload);
        if close == "escape" {
            press(cx, "escape");
        } else {
            click(cx, close);
        }
        settle(cx, &view, "back in the editor", |studio| {
            studio.scene == Scene::Editor
        });
        let (document, selected) = view.read_with(cx, |studio, _| {
            (
                studio.handle.document(),
                studio.selection.observed.targets.len(),
            )
        });
        assert_eq!(document, drawn, "closed with {close}");
        assert_eq!(selected, 1, "closed with {close}");
    }
}

/// Connection details names the machine and its module while connected, and
/// offers Connect only after a disconnection.
#[gpui::test]
fn connection_details_show_the_machine_and_reconnect(cx: &mut TestAppContext) {
    use super::device_connection_ui::Dialog;
    let (_simulator, owner, output) = connected_simulator(HarnessOptions::default());
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    assert_eq!(handle.device_address().unwrap().to_string(), "127.0.0.1");
    let show = |cx: &mut VisualTestContext| {
        view.update(cx, |studio, cx| {
            studio.device_connection.state.dialog = Some(Dialog::Details);
            cx.notify();
        });
        cx.run_until_parked();
    };
    view.update_in(cx, |studio, window, cx| {
        studio.open_connection_details(window, cx);
    });
    show(cx);
    assert!(cx.debug_bounds("device-details-connect").is_none());
    action(&handle, "disconnect_device", json!({}));
    settle(cx, &view, "disconnected", |studio| {
        studio.handle.device().connection.state == ConnectionState::Disconnected
    });
    show(cx);
    click(cx, "device-details-connect");
    settle(cx, &view, "connected again", |studio| {
        studio.handle.device().connection.state == ConnectionState::Connected
    });
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn device_ip_dialog_refuses_an_invalid_address_and_escape_backs_out(cx: &mut TestAppContext) {
    use super::device_connection_ui::Dialog;
    let (view, cx) = open(cx, Studio::new());
    let dialog = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| studio.device_connection.state.dialog)
    };
    click(cx, "device-select");
    assert!(matches!(dialog(cx), Some(Dialog::Devices)));
    click(cx, "device-ip-connection");
    assert!(matches!(dialog(cx), Some(Dialog::Ip)));
    // The address field has focus; Connect explains a bad address and stays.
    cx.simulate_input("999.1.1.1");
    click(cx, "device-ip-connect");
    assert!(matches!(dialog(cx), Some(Dialog::Ip)));
    assert_eq!(
        view.read_with(cx, |studio, _| studio
            .device_connection
            .state
            .message
            .clone()),
        Some("Enter a valid IPv4 address, for example 192.168.1.20.".into())
    );
    assert!(view.read_with(cx, |studio, _| {
        !studio.handle.device_connection_snapshot().configured
    }));
    // Escape returns to the device list, and again closes it.
    press(cx, "escape");
    assert!(matches!(dialog(cx), Some(Dialog::Devices)));
    press(cx, "escape");
    assert!(dialog(cx).is_none());
    assert!(view.read_with(cx, |studio, _| studio.document.shapes.is_empty()));
}

#[gpui::test]
fn clicking_between_letters_selects_the_text(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = action(
        &handle,
        "add_text",
        serde_json::json!({
            "spec": {"text": "I        I", "font": {"family": "Lato"}, "font_size_pt": 72},
            "placement": {"center_x_mm": 100, "baseline_y_mm": 100}
        }),
    )["id"]
        .as_u64()
        .unwrap();
    settle(cx, &view, "text shown", |studio| {
        studio.document.shapes.iter().any(|s| s.id() == id)
    });
    // The middle of the text is blank space between the two letters.
    let (x, y) = shape_center(cx, &view, id);
    let blank = bed_point(cx, &view, (x, y + 40.));
    cx.simulate_click(blank, Modifiers::none());
    settle(cx, &view, "nothing selected", |studio| {
        studio.selection.observed.targets.is_empty()
    });
    let gap = view.read_with(cx, |studio, _| {
        let layout = drawing_ui::current_layout(&studio.drawing_layout).unwrap();
        let glyphs = studio
            .geometry
            .outlines
            .iter()
            .find(|o| o.id == id)
            .unwrap();
        let tolerance = 5. / f64::from(layout.scale);
        assert!(!super::geometry::outline_hit(
            glyphs,
            (f64::from(x), f64::from(y)),
            tolerance
        ));
        studio.canvas_hit(layout.scale, (x * layout.scale, y * layout.scale))
    });
    assert!(matches!(gap, super::CanvasHit::Artwork(hit) if hit == id));
    let at = bed_point(cx, &view, (x, y));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "text selected from the gap", |studio| {
        studio.selection.observed.targets
            == [lasercraft::composition::SelectionTarget::Shape { id }]
    });
    // Well outside the box nothing is hit.
    let outside = view.read_with(cx, |studio, _| {
        let layout = drawing_ui::current_layout(&studio.drawing_layout).unwrap();
        studio.canvas_hit(layout.scale, (x * layout.scale, (y + 40.) * layout.scale))
    });
    assert!(matches!(outside, super::CanvasHit::Empty));
}

#[gpui::test]
fn resizing_text_keeps_its_size_field_in_step(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (50., 50.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "text draft open", |studio| {
        studio.text_creation.active && studio.text_creation.origin.is_some()
    });
    bounds(cx, "text-size-mm");
    click(cx, "text-create-accept");
    settle(cx, &view, "text accepted", |studio| {
        !studio.text_creation.active && !studio.document.shapes.is_empty()
    });
    let size = |studio: &Studio| match studio.document.shapes.as_slice() {
        [Shape::Text { spec, .. }] => spec.font_size_pt,
        _ => 0.,
    };
    let before = view.read_with(cx, |studio, _| size(studio));
    let reply = view.update(cx, |studio, _| {
        let target = json!([{"kind":"shape","id":studio.document.shapes[0].id()}]);
        let b = studio
            .handle
            .action("targets_bounds", json!({"targets":target}), false);
        let b = b.result.unwrap();
        studio.handle.action(
            "set_targets_bounds",
            json!({"targets":target,"x":b["x"],"y":b["y"],
                "width":b["width"].as_f64().unwrap() * 2.,
                "height":b["height"].as_f64().unwrap() * 2.}),
            false,
        )
    });
    assert!(reply.ok, "{:?}", reply.error);
    settle(cx, &view, "resize shown", |studio| {
        size(studio) == before * 2.
    });
    bounds(cx, "text-size-mm");
}

#[gpui::test]
fn text_options_set_alignment_case_letter_spacing_and_leading(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (50., 50.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "text draft open", |studio| {
        studio.text_creation.active && studio.text_creation.origin.is_some()
    });
    cx.simulate_input("Laser");
    click(cx, "text-align-center");
    // The preview redraws in capitals as soon as the case changes.
    let width = |studio: &Studio| {
        studio
            .text_preview_layout
            .as_ref()
            .filter(|(layout, _)| layout.text() == Some("Laser"))
            .map(|(layout, _)| layout.advance_width_mm)
    };
    settle(cx, &view, "preview", |studio| width(studio).is_some());
    let lower = view.read_with(cx, |studio, _| width(studio).unwrap());
    click(cx, "text-case-upper");
    settle(cx, &view, "capitals previewed", |studio| {
        width(studio).is_some_and(|upper| upper > lower)
    });
    for (field, value) in [("text-draft-4", "5"), ("text-draft-5", "-2.5")] {
        click(cx, field);
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
    click(cx, "text-create-accept");
    settle(cx, &view, "text accepted", |studio| {
        !studio.text_creation.active && !studio.document.shapes.is_empty()
    });
    let shapes = view.read_with(cx, |studio, _| studio.handle.document().shapes);
    let [Shape::Text { spec, .. }] = shapes.as_slice() else {
        panic!("expected one text label, got {shapes:?}");
    };
    assert_eq!(
        (
            spec.align,
            spec.uppercase,
            spec.letter_spacing,
            spec.leading
        ),
        (lasercraft::text::TextAlign::Center, true, 5., -2.5)
    );
    let content = spec.text.clone();
    assert_ne!(
        content,
        content.to_uppercase(),
        "the content keeps its case"
    );
    // The selected label shows its settings; going back to the original case
    // applies at once, in one undo step.
    click(cx, "text-case-original");
    settle(cx, &view, "case restored", |studio| {
        !studio.text_creation.active
            && matches!(&studio.document.shapes[0], Shape::Text { spec, .. }
                if !spec.uppercase && spec.text == content)
    });
}

/// A maximum width chosen and typed for a selected text: a longer text shrinks
/// and says so, a shorter one is as it was.
#[gpui::test]
fn a_text_shrinks_to_its_maximum_width_and_says_so(cx: &mut TestAppContext) {
    use lasercraft::text::TextBox;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let text = |content: &str, text_box: serde_json::Value| json!({"text":content,"font":{"family":"Lato"},"font_size_pt":40,"text_box":text_box});
    let added = handle.action(
        "add_text",
        json!({"spec":text("Bartholomew", json!({"mode":"auto_width"})),
            "placement":{"center_x_mm":150,"baseline_y_mm":50}}),
        false,
    );
    assert!(added.ok, "{added:?}");
    let layout = |studio: &Studio| match studio.document.shapes.as_slice() {
        [Shape::Text { spec, layout, .. }] => (spec.text_box, layout.box_mm().unwrap().0),
        _ => (TextBox::AutoWidth, 0.),
    };
    settle(cx, &view, "text drawn", |studio| layout(studio).1 > 60.);
    click(cx, "text-box-max-width");
    settle(cx, &view, "maximum chosen", |studio| {
        matches!(layout(studio).0, TextBox::MaxWidth { .. })
    });
    bounds(cx, "text-shrunk-no");
    click(cx, "text-value-9");
    settle(cx, &view, "draft open", |studio| {
        studio.text_creation.active && studio.text_creation.origin.is_some()
    });
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("40");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "shrunk to 40 mm", |studio| {
        !studio.text_creation.active && (layout(studio).1 - 40.).abs() < 1e-6
    });
    bounds(cx, "text-shrunk-now");
    click(cx, "text-shrink-width");
    settle(cx, &view, "width only", |studio| {
        layout(studio).0
            == TextBox::MaxWidth {
                width_mm: 40.,
                width_only: true,
            }
    });
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let limit = json!({"mode":"max_width","width_mm":40.0});
    let reply = handle.action("set_text", json!({"id":id,"spec":text("Al", limit)}), false);
    assert!(reply.ok, "{reply:?}");
    settle(cx, &view, "a short one", |studio| layout(studio).1 < 30.);
    bounds(cx, "text-shrunk-no");
}

#[gpui::test]
fn text_options_switch_the_layout_between_auto_width_and_auto_height(cx: &mut TestAppContext) {
    use lasercraft::text::TextBox;
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (50., 50.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "text draft open", |studio| {
        studio.text_creation.active && studio.text_creation.origin.is_some()
    });
    cx.simulate_input("Laser cut wood");
    settle(cx, &view, "preview", |studio| {
        studio
            .text_preview_layout
            .as_ref()
            .is_some_and(|(layout, _)| layout.text() == Some("Laser cut wood"))
    });
    click(cx, "text-box-auto-height");
    click(cx, "text-create-accept");
    settle(cx, &view, "text accepted", |studio| {
        !studio.text_creation.active && !studio.document.shapes.is_empty()
    });
    let text = |studio: &Studio| match studio.document.shapes.as_slice() {
        [
            Shape::Text {
                spec,
                layout,
                transform,
                ..
            },
        ] => (
            spec.clone(),
            layout.glyphs.iter().map(|g| g.line).max().unwrap() + 1,
            transform.apply(layout.box_point(0.5, 0.5)).unwrap(),
        ),
        shapes => panic!("expected one text, got {shapes:?}"),
    };
    let (spec, lines, _) = view.read_with(cx, |studio, _| text(studio));
    assert!(matches!(spec.text_box, TextBox::AutoHeight { .. }));
    assert_eq!(lines, 1);
    // Narrowing the box from its side re-wraps the text at the same size.
    let reply = view.update(cx, |studio, _| {
        let target = json!([{"kind":"shape","id":studio.document.shapes[0].id()}]);
        let b = studio
            .handle
            .action("targets_bounds", json!({"targets":target}), false);
        let b = b.result.unwrap();
        studio.handle.action(
            "set_targets_bounds",
            json!({"targets":target,"x":b["x"],"y":b["y"],
                "width":b["width"].as_f64().unwrap() / 2.,
                "height":b["height"]}),
            false,
        )
    });
    assert!(reply.ok, "{:?}", reply.error);
    settle(cx, &view, "re-wrapped", |studio| text(studio).1 > 1);
    let (wrapped, _, centre) = view.read_with(cx, |studio, _| text(studio));
    assert_eq!(wrapped.font_size_pt, spec.font_size_pt);
    // Back to auto width at once: one line, centred on the old box's centre.
    click(cx, "text-box-auto-width");
    settle(cx, &view, "one line again", |studio| {
        !studio.text_creation.active && text(studio).0.text_box == TextBox::AutoWidth
    });
    let (_, lines, moved) = view.read_with(cx, |studio, _| text(studio));
    assert_eq!(lines, 1);
    assert!((moved.x - centre.x).abs() < 1e-6 && (moved.y - centre.y).abs() < 1e-6);
}

#[gpui::test]
fn starring_a_font_lists_it_first_and_keeps_it(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!(
        "lc-ui-favourites-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let owner = lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (50., 50.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "text draft open", |studio| {
        studio.text_creation.active && !studio.text_creation.fonts.is_empty()
    });
    click(cx, "text-font-choose");
    let (arvo, family) = view.read_with(cx, |studio, _| {
        let index = studio
            .text_creation
            .fonts
            .iter()
            .position(|font| font.family == "Arvo")
            .expect("bundled Arvo");
        (index, studio.text_creation.fonts[index].family.clone())
    });
    click(cx, &format!("text-font-star-{arvo}"));
    settle(cx, &view, "starred", |studio| {
        studio.favorite_fonts == [family.clone()]
    });
    let saved = view.read_with(cx, |studio, _| studio.handle.preferences());
    assert_eq!(saved.favorite_fonts, ["Arvo"]);
    click(cx, &format!("text-font-star-{arvo}"));
    settle(cx, &view, "unstarred", |studio| {
        studio.favorite_fonts.is_empty()
    });
    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn a_single_line_font_is_chosen_in_the_font_picker(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (50., 50.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "text draft open", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    click(cx, "text-font-choose");
    click(cx, "text-font-search-row");
    cx.simulate_input("Hershey");
    settle(cx, &view, "searched", |studio| {
        studio.text_panel.font_search == "Hershey"
    });
    let index = view.read_with(cx, |studio, _| {
        studio
            .text_creation
            .fonts
            .iter()
            .position(|font| font.family == "Hershey Sans")
            .expect("bundled Hershey Sans")
    });
    click(cx, &format!("text-font-{index}"));
    // The draft redraws as open centre-line strokes.
    settle(cx, &view, "single-line preview", |studio| {
        studio.text_creation.font_index == Some(index)
            && studio
                .text_preview_layout
                .as_ref()
                .is_some_and(|(layout, _)| !layout.outline.is_closed())
    });
    let away = bed_point(cx, &view, (200., 250.));
    cx.simulate_click(away, Modifiers::none());
    settle(cx, &view, "accepted", |studio| {
        matches!(studio.document.shapes.first(), Some(Shape::Text { spec, layout, .. })
            if spec.font.family == "Hershey Sans" && !layout.outline.is_closed())
    });
}

#[gpui::test]
fn text_is_typed_and_edited_on_the_canvas(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    // The placeholder is selected, so typing replaces it.
    settle(cx, &view, "caret on canvas", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    cx.simulate_input("Laser");
    settle(cx, &view, "typed on canvas", |studio| {
        studio
            .text_preview_layout
            .as_ref()
            .is_some_and(|(layout, _)| layout.text() == Some("Laser"))
    });
    // Enter starts a new line.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("Cut");
    settle(cx, &view, "second line", |studio| {
        studio
            .text_preview_layout
            .as_ref()
            .is_some_and(|(layout, _)| layout.text() == Some("Laser\nCut"))
    });
    // Clicking away accepts it, its box starting at the click.
    let away = bed_point(cx, &view, (200., 250.));
    cx.simulate_click(away, Modifiers::none());
    settle(cx, &view, "accepted", |studio| {
        !studio.text_creation.active && !studio.document.shapes.is_empty()
    });
    let (id, corners, layout, transform) = view.read_with(cx, |studio, _| {
        let Shape::Text {
            id,
            layout,
            transform,
            ..
        } = &studio.document.shapes[0]
        else {
            panic!("expected text");
        };
        (
            *id,
            layout.box_corners(*transform).unwrap(),
            layout.clone(),
            *transform,
        )
    });
    assert!((corners[0].x - 40.).abs() < 0.5, "{corners:?}");
    assert!((corners[0].y - 60.).abs() < 0.5, "{corners:?}");
    // Double-clicking just after the "L" edits it with the caret there.
    let after_l = layout.caret(1).unwrap();
    let mid = -layout.ascent_mm / 2.;
    let target = transform
        .apply(lasercraft::model::Point {
            x: after_l.x + 0.1,
            y: mid,
        })
        .unwrap();
    let position = bed_point(cx, &view, (target.x as f32, target.y as f32));
    cx.simulate_click(position, Modifiers::none());
    settle(cx, &view, "selected", |studio| studio.selected == id);
    for click_count in [1, 2] {
        cx.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
    settle(cx, &view, "editing", |studio| {
        studio.text_creation.active
            && studio.text_creation.editing()
            && studio.text_creation.values[0] == "Laser\nCut"
            && studio.text_pending_caret.is_none()
    });
    cx.simulate_input("X");
    settle(cx, &view, "typed at the caret", |studio| {
        studio.text_creation.values[0] == "LXaser\nCut"
    });
    cx.simulate_keystrokes("escape");
    settle(cx, &view, "edit accepted", |studio| {
        !studio.text_creation.active
            && matches!(&studio.document.shapes[0], Shape::Text { spec, .. } if spec.text == "LXaser\nCut")
    });
}

#[gpui::test]
fn unicode_is_typed_with_fallback_and_missing_characters_are_named(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    // Accents come from Lato, Greek from Noto Sans and Hebrew from Noto Sans Hebrew.
    cx.simulate_input("Café Ωμέγα שלום");
    settle(cx, &view, "shaped", |studio| {
        studio
            .text_preview_layout
            .as_ref()
            .is_some_and(|(layout, _)| layout.text() == Some("Café Ωμέγα שלום"))
    });
    // A character no font has is named in the draft's feedback.
    cx.simulate_input("\u{10FFFD}");
    settle(cx, &view, "refused", |studio| {
        studio
            .text_draft_feedback()
            .is_some_and(|message| message.contains('\u{10FFFD}'))
    });
    // Text past the length limit is refused and the field stays in step with the draft.
    cx.simulate_input(&"a".repeat(4096));
    cx.run_until_parked();
    view.read_with(cx, |studio, cx| {
        let field = studio.text_content_input.as_ref().unwrap().read(cx).value();
        assert_eq!(field, studio.text_creation.values[0]);
        assert!(field.len() <= 4096);
    });
}

#[gpui::test]
fn a_project_in_a_missing_font_warns_and_waits_for_another_font(cx: &mut TestAppContext) {
    use lasercraft::text::{FontFaceInput, TextPlacement, TextSpec, bundled_faces};
    // Made on a machine with Caskaydia Cove, which this one doesn't have.
    let mut faces = bundled_faces();
    faces.push(FontFaceInput {
        bytes: include_bytes!(
            "../tests/fixtures/fonts/caskaydia/CaskaydiaCoveNerdFont-Regular.ttf"
        )
        .to_vec(),
        face_index: 0,
    });
    let fonts = FontRegistry::from_faces(faces).unwrap();
    let font = fonts.list().last().unwrap().clone();
    let mut source = lasercraft::controller::Controller::with_fonts(std::sync::Arc::new(fonts));
    let placement = TextPlacement::TopLeft {
        left_x_mm: 40.,
        top_y_mm: 60.,
    };
    source
        .add_text(TextSpec::new("Saved", font.clone(), 36.), placement)
        .unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!(
            "missing-font-{:016x}.lcraft",
            rand::random::<u64>()
        ));
    std::fs::write(&path, source.project_bytes().unwrap()).unwrap();

    let (view, cx) = open(cx, Studio::new());
    cx.run_until_parked();
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(super::FileAction::Open, guard, Some(path.clone()), cx);
    });
    settle(cx, &view, "opened", |studio| {
        studio.message.contains("Caskaydia") && !studio.document.shapes.is_empty()
    });
    std::fs::remove_file(&path).unwrap();
    view.read_with(cx, |studio, _| {
        assert!(
            studio.message.contains("isn't installed"),
            "{}",
            studio.message
        );
        assert_eq!(studio.message.kind, super::notice_ui::Kind::Warning);
    });
    // Selecting the text badges its font.
    let (id, centre) = view.read_with(cx, |studio, _| {
        let Shape::Text {
            id,
            layout,
            transform,
            ..
        } = &studio.document.shapes[0]
        else {
            panic!("expected text");
        };
        assert!(layout.is_saved_outline());
        let corners = layout.box_corners(*transform).unwrap();
        (
            *id,
            (
                (corners[0].x + corners[2].x) / 2.,
                (corners[0].y + corners[2].y) / 2.,
            ),
        )
    });
    let at = bed_point(cx, &view, (centre.0 as f32, centre.1 as f32));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "selected", |studio| studio.selected == id);
    settle(cx, &view, "badged", |studio| {
        studio.text_font_inventory.is_some()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("text-font-missing").is_some());
    // Editing opens the font list and refuses typing until a font is picked.
    click(cx, "text-font-choose");
    settle(cx, &view, "editing", |studio| {
        studio.text_creation.active && studio.text_creation.missing_font().is_some()
    });
    view.read_with(cx, |studio, _| {
        assert!(studio.text_panel.is_open(TextDrawer::Fonts));
        assert!(studio.text_creation.locked(0));
        assert!(
            studio
                .text_draft_feedback()
                .is_some_and(|feedback| feedback.contains("pick a font"))
        );
    });
    view.update(cx, |studio, cx| {
        studio.text_creation.font_index = Some(0);
        assert!(studio.text_creation.replace(0, "Edited"));
        studio.commit_text_creation(cx);
    });
    settle(cx, &view, "re-shaped", |studio| {
        !studio.text_creation.active
            && matches!(&studio.document.shapes[0], Shape::Text { spec, layout, .. }
                if spec.text == "Edited" && spec.font != font && !layout.is_saved_outline())
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("text-font-missing").is_none());
}

#[gpui::test]
fn weld_toggles_on_a_draft_and_on_selected_text(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    click(cx, "text-weld");
    assert!(view.read_with(cx, |studio, _| studio.text_creation.weld));
    click(cx, "text-create-accept");
    let welded = |weld: bool| {
        move |studio: &Studio| {
            !studio.text_creation.active
                && studio
                    .selected_standalone_text()
                    .is_some_and(|spec| spec.weld == weld)
        }
    };
    settle(cx, &view, "welded text", welded(true));
    // On selected text the button applies at once: "Cancel welding".
    click(cx, "text-weld");
    settle(cx, &view, "unwelded", welded(false));
    click(cx, "text-weld");
    settle(cx, &view, "welded again", welded(true));
}
#[gpui::test]
fn variable_fields_are_inserted_previewed_and_advanced(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_creation.origin.is_some()
    });
    cx.simulate_input("No ");
    click(cx, "text-var-serial");
    click(cx, "text-draft-8");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("3");
    // The file chooser hands its path to the same loader.
    let csv = std::env::temp_dir().join(format!("lasercraft-ui-{}.csv", std::process::id()));
    std::fs::write(&csv, "Name\n\" Ada\"\nBo\n").unwrap();
    view.update(cx, |studio, cx| {
        studio.load_text_csv(&csv);
        cx.notify();
    });
    cx.run_until_parked();
    std::fs::remove_file(&csv).unwrap();
    click(cx, "text-var-column-0");
    let previewed = |copy: u32| {
        move |studio: &Studio| {
            studio
                .text_creation
                .variables
                .as_ref()
                .is_some_and(|v| v.index == copy)
                && !studio.text_preview_busy
                && studio.text_preview_error.is_none()
                && studio.text_preview_key == Some(studio.text_creation.preview_key())
                && studio
                    .text_preview_layout
                    .as_ref()
                    .is_some_and(|(layout, _)| layout.text() == Some("No {serial}{csv:Name}"))
        }
    };
    let width = |studio: &Studio| {
        studio
            .text_preview_layout
            .as_ref()
            .unwrap()
            .0
            .advance_width_mm
    };
    settle(cx, &view, "first copy previewed", previewed(0));
    let first_width = view.read_with(cx, |studio, _| width(studio));
    click(cx, "text-copy-next");
    settle(cx, &view, "second copy previewed", previewed(1));
    assert_ne!(first_width, view.read_with(cx, |studio, _| width(studio)));
    click(cx, "text-copy-prev");
    settle(cx, &view, "first copy again", previewed(0));
    click(cx, "text-create-accept");
    let copy = |index: u32| {
        move |studio: &Studio| {
            !studio.text_creation.active
                && studio.selected_standalone_text().is_some_and(|spec| {
                    spec.text == "No {serial}{csv:Name}"
                        && spec.variables.as_ref().is_some_and(|v| {
                            v.index == index
                                && v.serial_digits == 3
                                && v.csv.as_ref().is_some_and(|csv| csv.rows.len() == 2)
                        })
                })
        }
    };
    settle(cx, &view, "variable text", copy(0));
    let outline = |studio: &Studio| match &studio.document.shapes[0] {
        Shape::Text { layout, .. } => layout.outline.clone(),
        _ => unreachable!(),
    };
    let first = view.read_with(cx, |studio, _| outline(studio));
    // On the selected text Next advances the document to the next copy.
    click(cx, "text-copy-next");
    settle(cx, &view, "next copy", copy(1));
    assert_ne!(first, view.read_with(cx, |studio, _| outline(studio)));
    click(cx, "text-copy-next");
    settle(cx, &view, "past the last row is refused", |studio| {
        studio.queued_selection.is_none() && !studio.message.is_empty()
    });
    assert!(view.read_with(cx, |studio, _| copy(1)(studio)));
}
#[gpui::test]
fn warp_panel_confirms_clamps_and_releases_a_warp(cx: &mut TestAppContext) {
    use lasercraft::warp::{Warp, WarpStyle};
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    // On a draft, Confirm shows the warp in the preview; Cancel changes nothing.
    click(cx, "text-warp");
    click(cx, "text-warp-cancel");
    assert!(view.read_with(cx, |studio, _| studio.text_warp.is_none()
        && studio.text_creation.warp.is_none()));
    click(cx, "text-warp");
    click(cx, "text-warp-style-8");
    click(cx, "text-warp-confirm");
    let flag = Warp {
        style: WarpStyle::Flag,
        ..Warp::default()
    };
    assert_eq!(
        view.read_with(cx, |studio, _| studio.text_creation.warp),
        Some(flag)
    );
    click(cx, "text-create-accept");
    let warped = |warp: Option<Warp>| {
        move |studio: &Studio| {
            !studio.text_creation.active
                && studio
                    .selected_standalone_text()
                    .is_some_and(|spec| spec.warp == warp)
        }
    };
    settle(cx, &view, "warped text", warped(Some(flag)));
    // On selected text it applies at once; typing beyond 100 % clamps.
    click(cx, "text-warp");
    click(cx, "text-warp-vertical");
    click(cx, "text-warp-value");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("-200");
    click(cx, "text-warp-confirm");
    settle(
        cx,
        &view,
        "clamped warp",
        warped(Some(Warp {
            direction: lasercraft::warp::WarpDirection::Vertical,
            value: -100.,
            ..flag
        })),
    );
    click(cx, "text-warp");
    click(cx, "text-warp-release");
    settle(cx, &view, "released", warped(None));
    // A curved text straightens when it warps.
    view.update(cx, |studio, _| {
        let spec = studio.selected_standalone_text().unwrap().clone();
        let curved = serde_json::json!({
            "id": studio.selected,
            "spec": lasercraft::text::TextSpec { curve: 90., ..spec },
            "expected_selection_epoch": studio.selection.observed.epoch,
        });
        studio.dispatch_selection("set_text", curved, super::Transition::Composed);
    });
    settle(cx, &view, "curved", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| spec.curve == 90.)
    });
    click(cx, "text-warp");
    click(cx, "text-warp-confirm");
    settle(cx, &view, "warped straight", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| spec.warp.is_some() && spec.curve == 0.)
    });
}
#[gpui::test]
fn custom_warp_drags_an_envelope_handle_and_confirms(cx: &mut TestAppContext) {
    use lasercraft::warp::WarpStyle;
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    click(cx, "text-create-accept");
    settle(cx, &view, "text", |studio| {
        !studio.text_creation.active && studio.selected_standalone_text().is_some()
    });
    let before = view.read_with(cx, |studio, _| studio.document.clone());
    click(cx, "text-warp");
    click(cx, "text-warp-tab-custom");
    // Dragging the top edge's handle up bends the preview, not the document.
    let from = center(cx, "text-warp-handle-1");
    let to = point(from.x, from.y - px(12.));
    press_and_move(cx, from, to, Modifiers::none());
    view.read_with(cx, |studio, _| {
        assert!(studio.text_warp_preview.is_some());
        assert_eq!(studio.document.shapes, before.shapes);
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!((center(cx, "text-warp-handle-1").y - to.y).abs() < px(1.));
    // Cancel restores the text; the envelope comes back flat.
    click(cx, "text-warp-cancel");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.document.shapes.clone()),
        before.shapes
    );
    click(cx, "text-warp");
    click(cx, "text-warp-tab-custom");
    let from = center(cx, "text-warp-handle-1");
    let to = point(from.x, from.y - px(12.));
    drag(cx, from, to);
    click(cx, "text-warp-confirm");
    settle(cx, &view, "custom warp", |studio| {
        studio
            .selected_standalone_text()
            .and_then(|spec| spec.warp)
            .is_some_and(|warp| warp.style == WarpStyle::Custom && warp.envelope[1][1] < 0.)
    });
    // The text's top arches up, the handle on it; one undo takes it back.
    let top = |studio: &Studio| {
        let outline = studio
            .geometry
            .outlines
            .iter()
            .find(|o| o.id == studio.selected);
        outline.unwrap().bounds.1
    };
    let (rose, top_before) = view.read_with(cx, |studio, _| {
        let before = super::geometry::Geometry::document(&before);
        (
            top(studio),
            before
                .outlines
                .iter()
                .find(|o| o.id == studio.selected)
                .unwrap()
                .bounds
                .1,
        )
    });
    assert!(rose < top_before, "{rose} vs {top_before}");
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "undone", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| spec.warp.is_none())
    });
    // A curved text has no envelope handles: its warp would straighten it,
    // so handles on the curved outline would mislead.
    view.update(cx, |studio, _| {
        let spec = studio.selected_standalone_text().unwrap().clone();
        let curved = serde_json::json!({
            "id": studio.selected,
            "spec": lasercraft::text::TextSpec { curve: 90., ..spec },
            "expected_selection_epoch": studio.selection.observed.epoch,
        });
        studio.dispatch_selection("set_text", curved, super::Transition::Composed);
    });
    settle(cx, &view, "curved", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| spec.curve == 90.)
    });
    click(cx, "text-warp");
    view.update(cx, |studio, _| {
        let (warp, _) = studio.text_warp.as_mut().unwrap();
        warp.style = lasercraft::warp::WarpStyle::Custom;
        assert!(studio.custom_warp_handles().is_none());
    });
}
#[gpui::test]
fn the_artwork_menu_splits_text_and_converts_it_to_a_path(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    cx.simulate_input("Cut it");
    click(cx, "text-create-accept");
    settle(cx, &view, "text selected", |studio| {
        !studio.text_creation.active
            && studio.selected_standalone_text().is_some()
            && studio.text_conversion_enabled()
    });
    let menu = |cx: &mut VisualTestContext, action: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(super::EditorMenu::ArtworkContext, action, window, cx)
            })
        });
    };
    menu(cx, "split-text");
    settle(cx, &view, "split", |studio| {
        studio.document.shapes.len() == 5 && studio.selection.observed.targets.len() == 5
    });
    view.read_with(cx, |studio, _| {
        let letters: String = studio
            .document
            .shapes
            .iter()
            .map(|shape| match shape {
                Shape::Text { spec, .. } => spec.text.clone(),
                _ => panic!("expected letters"),
            })
            .collect();
        assert_eq!(letters, "Cutit");
        assert!(
            !studio.text_conversion_enabled(),
            "five letters are selected"
        );
    });
    // A letter converts to a path in place.
    let (first, (x, y, w, h)) = view.read_with(cx, |studio, _| {
        // The "i": the middle of its box is ink.
        let shape = &studio.document.shapes[3];
        (shape.id(), shape.bounds())
    });
    let empty = bed_point(cx, &view, (250., 250.));
    cx.simulate_click(empty, Modifiers::none());
    settle(cx, &view, "deselected", |studio| {
        studio.selection.observed.targets.is_empty()
    });
    let at = bed_point(cx, &view, ((x + w / 2.) as f32, (y + h / 2.) as f32));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "letter selected", |studio| {
        studio.text_conversion_enabled()
    });
    menu(cx, "convert-to-path");
    settle(
        cx,
        &view,
        "converted",
        |studio| matches!(studio.document.shapes[3], Shape::Outline { id, .. } if id == first),
    );
}
#[gpui::test]
fn curve_bends_a_draft_and_a_selected_text(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    let straight = view.read_with(cx, |studio, _| {
        studio.text_preview_layout.as_ref().unwrap().0.ink_bounds
    });
    click(cx, "text-curve-up");
    click(cx, "text-curve-up");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.text_creation.curve),
        30.
    );
    // The preview bends: its ends rise above the straight text.
    settle(cx, &view, "curved preview", |studio| {
        studio
            .text_preview_layout
            .as_ref()
            .is_some_and(|(layout, _)| layout.ink_bounds.y < straight.y - 1.)
    });
    click(cx, "text-create-accept");
    let curved = |curve: f64| {
        move |studio: &Studio| {
            !studio.text_creation.active
                && studio
                    .selected_standalone_text()
                    .is_some_and(|spec| spec.curve == curve)
        }
    };
    settle(cx, &view, "curved text", curved(30.));
    // On a selected text each step applies at once, down past straight.
    for curve in [15., 0., -15.] {
        click(cx, "text-curve-down");
        settle(cx, &view, "bent down", curved(curve));
    }
}
#[gpui::test]
fn orientation_buttons_stand_text_upright_and_back(cx: &mut TestAppContext) {
    use lasercraft::text::TextOrientation;
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    click(cx, "text-orientation-upright");
    // The preview stacks the letters: taller than wide.
    settle(cx, &view, "upright preview", |studio| {
        studio
            .text_preview_layout
            .as_ref()
            .is_some_and(|(layout, _)| {
                layout.is_vertical() && layout.ink_bounds.height > 3. * layout.ink_bounds.width
            })
    });
    click(cx, "text-create-accept");
    let oriented = |orientation| {
        move |studio: &Studio| {
            !studio.text_creation.active
                && studio
                    .selected_standalone_text()
                    .is_some_and(|spec| spec.orientation == orientation)
        }
    };
    settle(
        cx,
        &view,
        "upright text",
        oriented(TextOrientation::VerticalUpright),
    );
    // On a selected text a choice applies at once.
    click(cx, "text-orientation-sideways");
    settle(
        cx,
        &view,
        "rotated text",
        oriented(TextOrientation::VerticalSideways),
    );
    click(cx, "text-orientation-horizontal");
    settle(
        cx,
        &view,
        "horizontal text",
        oriented(TextOrientation::Horizontal),
    );
}
#[gpui::test]
fn the_artwork_menu_attaches_text_to_a_path_and_detaches_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    click(cx, "text-create-accept");
    settle(cx, &view, "text", |studio| {
        !studio.text_creation.active && studio.selected_standalone_text().is_some()
    });
    draw_rectangle(cx, &view);
    let menu = |cx: &mut VisualTestContext, action: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(super::EditorMenu::ArtworkContext, action, window, cx)
            })
        });
    };
    settle(cx, &view, "rectangle", |studio| {
        studio.document.shapes.len() == 2
    });
    assert!(view.read_with(cx, |studio, _| studio.text_path_pair().is_none()));
    menu(cx, "select-all");
    settle(cx, &view, "both selected", |studio| {
        studio.text_path_pair().is_some()
    });
    menu(cx, "attach-text-to-path");
    settle(cx, &view, "attached", |studio| {
        studio.document.shapes.len() == 1
            && studio
                .selected_standalone_text()
                .is_some_and(|spec| spec.path.is_some())
    });
    // Text on a path follows it and doesn't curve.
    assert!(cx.debug_bounds("text-align-left").is_some());
    assert!(cx.debug_bounds("text-curve-up").is_none());
    click(cx, "text-align-right");
    settle(cx, &view, "still on the path", |studio| {
        !studio.text_creation.active
            && studio
                .selected_standalone_text()
                .is_some_and(|spec| spec.path.is_some())
    });
    assert!(view.read_with(cx, |studio, _| studio.text_detach_enabled()));
    menu(cx, "detach-text-from-path");
    settle(cx, &view, "detached", |studio| {
        matches!(
            studio.document.shapes.as_slice(),
            [Shape::Text { spec, .. }, Shape::Rectangle { .. }] if spec.path.is_none()
        ) && studio.selection.observed.targets.len() == 2
    });
}

/// The panel's text options change the draft without taking the keyboard from
/// the canvas, and a selected text in one undo step each.
#[gpui::test]
fn the_object_tab_edits_text_while_it_is_typed_on_the_canvas(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    // A new text started with something else selected shows its own options.
    draw_rectangle(cx, &view);
    click(cx, "rail-5");
    let at = bed_point(cx, &view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    assert!(cx.debug_bounds("corner-radius").is_none());
    let panel = inspector(cx).unwrap();
    for selector in [
        "text-font-choose",
        "text-draft-1",
        "text-align-right",
        "text-orientation-upright",
        "text-warp",
        "text-var-date",
    ] {
        let option = bounds(cx, selector);
        assert!(
            option.left() >= panel.left() && option.right() <= panel.right(),
            "{selector}: {option:?} {panel:?}"
        );
    }
    cx.simulate_input("La");
    click(cx, "text-case-upper");
    click(cx, "text-align-right");
    cx.simulate_input("ser");
    settle(cx, &view, "typed around the clicks", |studio| {
        studio.text_creation.values[0] == "Laser"
            && studio.text_creation.uppercase
            && studio
                .text_preview_layout
                .as_ref()
                .is_some_and(|(layout, _)| layout.text() == Some("Laser"))
    });
    let away = bed_point(cx, &view, (200., 250.));
    cx.simulate_click(away, Modifiers::none());
    settle(cx, &view, "accepted", |studio| {
        !studio.text_creation.active && studio.selected_standalone_text().is_some()
    });

    // A number of the selected text: click, type, Enter.
    let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
    let type_into = |cx: &mut VisualTestContext, field: usize, value: &str| {
        click(cx, &format!("text-value-{field}"));
        settle(cx, &view, "field open", |studio| {
            studio.text_creation.active && studio.text_creation.origin.is_some()
        });
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
        cx.simulate_keystrokes("enter");
    };
    type_into(cx, 1, "36");
    settle(cx, &view, "size", |studio| {
        !studio.text_creation.active
            && studio
                .selected_standalone_text()
                .is_some_and(|spec| spec.font_size_pt == 36.)
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.metadata.revision),
        revision + 1
    );
    // A refused number keeps the draft and says why, until Cancel.
    type_into(cx, 4, "500");
    settle(cx, &view, "refused", |studio| {
        studio
            .text_draft_feedback()
            .is_some_and(|text| text.contains("letter spacing from -20 to 100"))
    });
    click(cx, "text-create-cancel");
    settle(cx, &view, "cancelled", |studio| {
        !studio.text_creation.active && studio.text_operations.load(super::Ordering::Acquire) == 0
    });
    let spec = selected_spec(cx, &view);
    assert_eq!((spec.letter_spacing, spec.font_size_pt), (0., 36.));

    // Serial and its settings, without opening a draft.
    click(cx, "text-var-serial");
    settle(cx, &view, "serial", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| spec.text == "Laser{serial}" && spec.variables.is_some())
    });
    assert!(cx.debug_bounds("text-value-6").is_some());
}

/// With nothing selected, the Object tab holds what the next object takes:
/// its own options and its colour, kept from one object to the next.
#[gpui::test]
fn the_object_tab_shows_the_options_of_the_tool_in_hand(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let deselect = |cx: &mut VisualTestContext| {
        let handle = view.read_with(cx, |studio, _| studio.handle.clone());
        action(
            &handle,
            "select_targets",
            json!({"targets": [], "change": "replace"}),
        );
        settle(cx, &view, "nothing selected", |studio| {
            studio.selection.observed.targets.is_empty()
        });
    };
    let pick = |cx: &mut VisualTestContext, shape: &str| {
        click(cx, "rail-6");
        click(cx, &format!("shape-menu-{shape}"));
    };
    let draw = |cx: &mut VisualTestContext, top: f32, count: usize| {
        let from = bed_point(cx, &view, (20., top));
        let to = bed_point(cx, &view, (60., top + 25.));
        drag(cx, from, to);
        settle(cx, &view, "drawn", |studio| {
            studio.document.shapes.len() == count && studio.selection.observed.targets.len() == 1
        });
    };
    let sides = |studio: &Studio, index: usize| match studio.document.shapes[index] {
        Shape::RegularPolygon { count, .. } => count,
        _ => 0,
    };

    // Picking the tool opens the tab.
    pick(cx, "polygon");
    cx.run_until_parked();
    assert!(cx.debug_bounds("object-tab-title").is_some());
    assert!(cx.debug_bounds("tool-hint").is_some());
    type_into(cx, &[("new-polygon-sides", "7")]);
    cx.simulate_keystrokes("enter");
    click(cx, "layer-button");
    click(cx, "layer-pick-3");
    draw(cx, 100., 1);
    assert!(cx.debug_bounds("tool-hint").is_none());
    view.read_with(cx, |studio, _| {
        assert_eq!(sides(studio, 0), 7);
        let id = studio.document.shapes[0].id();
        assert_eq!(studio.document.vector_assignment(id).unwrap().layer, 3);
    });

    // Kept for the next one; a refused value keeps the last good one.
    deselect(cx);
    pick(cx, "polygon");
    type_into(cx, &[("new-polygon-sides", "many")]);
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.new_shapes.polygon_sides, 7);
        assert_eq!(studio.message.text.as_str(), "Enter a number");
    });
    draw(cx, 140., 2);
    view.read_with(cx, |studio, _| assert_eq!(sides(studio, 1), 7));

    // Star and rectangle have their own options.
    deselect(cx);
    pick(cx, "star");
    type_into(cx, &[("new-star-points", "8"), ("new-star-inner", "60")]);
    cx.simulate_keystrokes("enter");
    click(cx, "new-layer-automatic");
    draw(cx, 180., 3);
    view.read_with(cx, |studio, _| {
        assert!(matches!(
            studio.document.shapes[2],
            Shape::Star { count: 8, inner_scale, .. } if (inner_scale - 0.6).abs() < 1e-9
        ));
        assert_eq!(studio.new_shapes.layer, None);
    });
    deselect(cx);
    pick(cx, "rectangle");
    type_into(cx, &[("corner-radius", "4")]);
    cx.simulate_keystrokes("enter");
    draw(cx, 220., 4);
    view.read_with(cx, |studio, _| {
        assert!(matches!(
            studio.document.shapes[3],
            Shape::Rectangle { corners, .. } if corners.radius == 4.
        ));
    });
}

/// The Text tool's font, size and colour are chosen before the text is placed.
#[gpui::test]
fn the_text_tool_keeps_its_font_size_and_colour(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-5");
    settle(cx, &view, "fonts", |studio| {
        studio.text_font_inventory.is_some()
    });
    let other = view.read_with(cx, |studio, _| {
        let default = studio.text_font_index().expect("bundled font");
        let fonts = studio.text_fonts();
        fonts
            .iter()
            .position(|font| font.family != fonts[default].family)
    });
    click(cx, "layer-button");
    click(cx, "layer-pick-2");
    click(cx, "new-text-size");
    click(cx, "text-size-36");
    if let Some(other) = other {
        view.update(cx, |studio, _| studio.pick_text_font(other));
    }
    click(cx, "text-font-choose");
    cx.run_until_parked();
    assert!(cx.debug_bounds("text-font-search-row").is_some());
    click(cx, "text-font-choose");
    let place = |cx: &mut VisualTestContext, top: f32, count: usize| {
        let at = bed_point(cx, &view, (40., top));
        cx.simulate_click(at, Modifiers::none());
        settle(cx, &view, "draft", |studio| {
            studio.text_creation.active && !studio.text_creation.busy
        });
        cx.simulate_input("Ab");
        let away = bed_point(cx, &view, (200., 250.));
        cx.simulate_click(away, Modifiers::none());
        settle(cx, &view, "accepted", |studio| {
            studio.document.shapes.len() == count && !studio.text_creation.active
        });
    };
    place(cx, 60., 1);
    click(cx, "rail-5");
    place(cx, 120., 2);
    view.read_with(cx, |studio, _| {
        for shape in &studio.document.shapes {
            let Shape::Text { id, spec, .. } = shape else {
                panic!("text expected")
            };
            assert_eq!(spec.font_size_pt, 36.);
            if let Some(other) = other {
                assert_eq!(spec.font, studio.text_fonts()[other]);
            }
            assert_eq!(studio.document.vector_assignment(*id).unwrap().layer, 2);
        }
    });
}

/// Places a text with the text tool and accepts it, leaving it selected.
fn place_text(cx: &mut VisualTestContext, view: &Entity<Studio>) {
    click(cx, "rail-5");
    let at = bed_point(cx, view, (40., 60.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, view, "draft", |studio| {
        studio.text_creation.active && studio.text_preview_layout.is_some()
    });
    click(cx, "text-create-accept");
    settle(cx, view, "text", |studio| {
        !studio.text_creation.active && studio.selected_standalone_text().is_some()
    });
}
fn selected_spec(cx: &mut VisualTestContext, view: &Entity<Studio>) -> lasercraft::text::TextSpec {
    view.read_with(cx, |studio, _| studio.selected_standalone_text().cloned())
        .expect("a selected text")
}
#[gpui::test]
fn the_curve_handle_bends_text_live_and_commits_one_undo_step(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    place_text(cx, &view);
    let (width, scale) = view.read_with(cx, |studio, _| {
        (
            studio.text_handle().expect("curve handle").2.width,
            drawing_ui::current_layout(&studio.drawing_layout)
                .unwrap()
                .scale,
        )
    });
    // The round handle sits right of the selection box.
    let handle = center(cx, "text-curve-handle");
    let ([x, _, w, _], _) = selection_box(cx, &view);
    assert!(handle.x > bed_point(cx, &view, ((x + w) as f32, 0.)).x);
    // Raising it by a quarter of the text's width bends the ends up by 90°,
    // shown live while the document waits for the release.
    let to = point(handle.x, handle.y - px(width as f32 / 4. * scale));
    press_and_move(cx, handle, to, Modifiers::none());
    settle(cx, &view, "live bend", |studio| {
        studio
            .text_handle_preview
            .as_ref()
            .is_some_and(|(spec, outline)| (spec.curve - 90.).abs() <= 1. && outline.is_some())
    });
    assert_eq!(selected_spec(cx, &view).curve, 0.);
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    settle(cx, &view, "curved", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| (spec.curve - 90.).abs() <= 1.)
    });
    // One undo straightens it.
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "straight again", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| spec.curve == 0.)
    });
}
#[gpui::test]
fn text_on_a_path_slides_along_it_by_its_anchor_and_flips_side(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    place_text(cx, &view);
    draw_rectangle(cx, &view);
    settle(cx, &view, "rectangle", |studio| {
        studio.document.shapes.len() == 2
    });
    let menu = |cx: &mut VisualTestContext, action: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(super::EditorMenu::ArtworkContext, action, window, cx)
            })
        });
    };
    menu(cx, "select-all");
    settle(cx, &view, "both selected", |studio| {
        studio.text_path_pair().is_some()
    });
    menu(cx, "attach-text-to-path");
    settle(cx, &view, "attached", |studio| {
        studio
            .selected_standalone_text()
            .is_some_and(|spec| spec.path.is_some())
    });
    // On a path the text has an anchor handle instead of a curve handle.
    click(cx, "rail-0");
    assert!(cx.debug_bounds("text-curve-handle").is_none());
    let anchor = |studio: &Studio| {
        studio
            .selected_standalone_text()
            .and_then(|spec| spec.path.as_ref().map(|path| (path.anchor, path.flip)))
    };
    // Dragging the handle to the rectangle's top-right corner puts the
    // text's middle there, as one undo step.
    let from = center(cx, "text-path-anchor");
    let to = bed_point(cx, &view, (60., 130.));
    drag(cx, from, to);
    settle(cx, &view, "slid", |studio| {
        anchor(studio).is_some_and(|(at, _)| at != 0.5)
    });
    let middle = view.read_with(cx, |studio, _| studio.text_handle().unwrap().1);
    assert!(
        (middle.0 - 60.).abs() < 0.5 && (middle.1 - 130.).abs() < 0.5,
        "{middle:?}"
    );
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "back to the middle", |studio| {
        anchor(studio) == Some((0.5, false))
    });
    // Flip side lays it on the other side; again flips it back.
    click(cx, "text-path-flip");
    settle(cx, &view, "flipped", |studio| {
        anchor(studio) == Some((0.5, true))
    });
    click(cx, "text-path-flip");
    settle(cx, &view, "unflipped", |studio| {
        anchor(studio) == Some((0.5, false))
    });
    click(cx, "text-path-detach");
    settle(cx, &view, "detached", |studio| {
        studio.document.shapes.len() == 2 && studio.text_path_pair().is_some()
    });
    click(cx, "text-path-attach");
    settle(cx, &view, "attached again", |studio| {
        studio.document.shapes.len() == 1 && anchor(studio).is_some()
    });
}

/// Bounds and angle of the current selection.
fn selection_box(cx: &mut VisualTestContext, view: &Entity<Studio>) -> ([f64; 4], f64) {
    view.read_with(cx, |studio, _| {
        let targets = &studio.selection.observed.targets;
        let b = lasercraft::controller::targets_bounds_in(&studio.document, targets).unwrap();
        let angle = lasercraft::controller::targets_rotation_in(&studio.document, targets).unwrap();
        ([b.x, b.y, b.width, b.height], angle)
    })
}

fn transform_field(cx: &mut VisualTestContext, view: &Entity<Studio>, field: usize) -> String {
    view.read_with(cx, |studio, cx| {
        studio.transform_inputs.as_ref().unwrap()[field]
            .read(cx)
            .value()
            .to_string()
    })
}

/// Drags `selector` by `delta` millimetres with `modifiers`, checks the live
/// readout before release, then waits for the one committed edit and undoes
/// it with one Ctrl+Z. Returns the selection box the drag produced.
fn drag_handle(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
    selector: &str,
    delta: (f32, f32),
    modifiers: Modifiers,
    readout: impl Fn(&mut VisualTestContext, [f64; 4]),
) -> ([f64; 4], f64) {
    let before = view.read_with(cx, |studio, _| studio.document.clone());
    let scale = view.read_with(cx, |studio, _| {
        drawing_ui::current_layout(&studio.drawing_layout)
            .unwrap()
            .scale
    });
    let from = center(cx, selector);
    let to = point(from.x + px(delta.0 * scale), from.y + px(delta.1 * scale));
    press_and_move(cx, from, to, modifiers);
    let preview = view.read_with(cx, |studio, _| {
        let b = studio
            .canvas_gesture
            .as_ref()
            .expect("handle grabbed")
            .preview();
        [b.x, b.y, b.width, b.height]
    });
    readout(cx, preview);
    cx.simulate_mouse_up(to, MouseButton::Left, modifiers);
    settle(cx, view, &format!("{selector} applied"), |studio| {
        studio.canvas_gesture.is_none()
            && studio.queued_selection.is_none()
            && studio.document.shapes != before.shapes
    });
    let after = selection_box(cx, view);
    cx.simulate_keystrokes("secondary-z");
    settle(
        cx,
        view,
        &format!("{selector} undone in one step"),
        |studio| studio.document.shapes == before.shapes,
    );
    after
}

/// A rotate-handle drag from the knob, straight above the centre, to a point
/// 20 mm right of the centre and a little below it: just over a quarter turn.
fn quarter_turn(cx: &mut VisualTestContext, view: &Entity<Studio>, height: f64) -> (f32, f32) {
    let scale = view.read_with(cx, |studio, _| {
        drawing_ui::current_layout(&studio.drawing_layout)
            .unwrap()
            .scale
    });
    (
        20.,
        height as f32 / 2. + super::canvas_gesture_ui::ROTATE_HANDLE_OFFSET / scale + 1.,
    )
}

fn assert_box(actual: [f64; 4], expected: [f64; 4], what: &str) {
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() < 1e-3),
        "{what}: {actual:?}, expected {expected:?}"
    );
}

#[gpui::test]
fn every_resize_handle_and_the_rotate_handle_drag_as_one_undo_step(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    // Large enough on screen for the side handles to show.
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.add_rectangle(60., 60., 80., 40.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "rectangle selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    let ([x, y, w, h], _) = selection_box(cx, &view);
    for (hx, hy) in lasercraft::handles::RESIZE_HANDLES {
        let (fx, fy) = (f64::from(hx), f64::from(hy));
        // Outward by 5 mm on each axis the handle moves.
        let delta = (5. * f32::from(hx), 5. * f32::from(hy));
        let expected = [
            x - 5. * fx.min(0.).abs(),
            y - 5. * fy.min(0.).abs(),
            w + 5. * fx.abs(),
            h + 5. * fy.abs(),
        ];
        let (after, _) = drag_handle(
            cx,
            &view,
            &format!("selection-resize-{hx}-{hy}"),
            delta,
            Modifiers::none(),
            |cx, preview| {
                assert_box(preview, expected, "preview");
                // The geometry fields read out the box while dragging.
                let width = transform_field(cx, &view, 2);
                assert!(
                    (width.parse::<f64>().unwrap() - expected[2]).abs() < 0.01,
                    "{width}"
                );
            },
        );
        assert_box(after, expected, &format!("handle {hx},{hy}"));
    }

    // Shift on a corner keeps the aspect ratio: width +10 of 40 wins.
    let (after, _) = drag_handle(
        cx,
        &view,
        "selection-resize-1-1",
        (10., 1.),
        Modifiers::shift(),
        |_, _| {},
    );
    assert_box(after, [x, y, w + 10., h * (w + 10.) / w], "shift corner");
    // Alt resizes from the centre: both sides move.
    let (after, _) = drag_handle(
        cx,
        &view,
        "selection-resize-1-0",
        (5., 0.),
        Modifiers::alt(),
        |_, _| {},
    );
    assert_box(after, [x - 5., y, w + 10., h], "alt side");

    // The rotate handle sits above the top centre: dragging it to the right
    // of the centre is a quarter turn clockwise; Shift snaps to 15° steps.
    let knob = bed_point(cx, &view, ((x + w / 2.) as f32, y as f32));
    let rotate = center(cx, "selection-rotate");
    assert!(rotate.y < knob.y && (rotate.x - knob.x).abs() < px(1.));
    let turn = quarter_turn(cx, &view, h);
    let (_, angle) = drag_handle(
        cx,
        &view,
        "selection-rotate",
        turn,
        Modifiers::shift(),
        |cx, _| assert_eq!(transform_field(cx, &view, 4), "90"),
    );
    assert!((angle - 90.).abs() < 1e-6, "angle {angle}");
}

#[gpui::test]
fn handles_resize_groups_and_text_and_text_keeps_its_size_in_step(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let group = import_svg(
        cx,
        &view,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm"
            viewBox="0 0 300 300"><g fill="none" stroke="black"><g>
            <rect x="0" y="0" width="20" height="10"/>
            <rect x="30" y="0" width="10" height="10"/></g></g></svg>"#,
        (40., 40.),
    );
    assert_eq!(group.len(), 2);
    assert!(view.read_with(cx, |studio, _| matches!(
        studio.selection.observed.targets.as_slice(),
        [lasercraft::composition::SelectionTarget::Group { .. }]
    )));
    let ([x, y, w, h], _) = selection_box(cx, &view);
    let (after, _) = drag_handle(
        cx,
        &view,
        "selection-resize-1-1",
        (10., 5.),
        Modifiers::none(),
        |_, _| {},
    );
    assert_box(after, [x, y, w + 10., h + 5.], "group corner");
    let turn = quarter_turn(cx, &view, h);
    let (_, angle) = drag_handle(
        cx,
        &view,
        "selection-rotate",
        turn,
        Modifiers::shift(),
        |_, _| {},
    );
    assert!((angle - 90.).abs() < 1e-6, "group angle {angle}");

    // Text: a corner keeps the aspect ratio without Shift and the font size
    // follows the scale, as the Size field does.
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = action(
        &handle,
        "add_text",
        json!({
            "spec": {"text": "Hi", "font": {"family": "Lato"}, "font_size_pt": 72},
            "placement": {"center_x_mm": 150, "baseline_y_mm": 150}
        }),
    )["id"]
        .as_u64()
        .unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "text selected", |studio| {
        studio.selection.observed.targets
            == [lasercraft::composition::SelectionTarget::Shape { id }]
    });
    let ([x, y, w, h], _) = selection_box(cx, &view);
    let size = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            studio.document.shapes.iter().find_map(|shape| match shape {
                Shape::Text { id: i, spec, .. } if *i == id => Some(spec.font_size_pt),
                _ => None,
            })
        })
    };
    let before = view.read_with(cx, |studio, _| studio.document.clone());
    let from = center(cx, "selection-resize-1-1");
    let scale = view.read_with(cx, |studio, _| {
        drawing_ui::current_layout(&studio.drawing_layout)
            .unwrap()
            .scale
    });
    drag(cx, from, point(from.x + px(w as f32 / 2. * scale), from.y));
    settle(cx, &view, "text resized", |studio| {
        studio.canvas_gesture.is_none() && studio.document.shapes != before.shapes
    });
    let ([nx, ny, nw, nh], _) = selection_box(cx, &view);
    assert!((nw / w - 1.5).abs() < 1e-3 && (nh / h - 1.5).abs() < 1e-3);
    assert!((nx - x).abs() < 1e-3 && (ny - y).abs() < 1e-3);
    assert_eq!(size(cx), Some(108.));
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "text resize undone", |studio| {
        studio.document.shapes == before.shapes
    });
    assert_eq!(size(cx), Some(72.));
}

#[gpui::test]
fn align_menu_and_shortcuts_arrange_text_ellipses_and_groups(cx: &mut TestAppContext) {
    use lasercraft::composition::{SelectionTarget as T, TargetBounds};
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let text = action(
        &handle,
        "add_text",
        json!({
            "spec": {"text": "AB", "font": {"family": "Lato"}, "font_size_pt": 36},
            "placement": {"center_x_mm": 100, "baseline_y_mm": 80}
        }),
    )["id"]
        .as_u64()
        .unwrap();
    let ellipse = action(
        &handle,
        "add_ellipse",
        json!({"x": 20, "y": 150, "width": 30, "height": 20}),
    )["id"]
        .as_u64()
        .unwrap();
    let a = handle.add_rectangle(200., 40., 20., 10.).unwrap();
    let b = handle.add_rectangle(240., 60., 20., 10.).unwrap();
    let group = action(
        &handle,
        "group_targets",
        json!({"targets": [{"kind": "shape", "id": a}, {"kind": "shape", "id": b}]}),
    )["group_id"]
        .as_u64()
        .unwrap();
    settle(cx, &view, "artwork shown", |studio| {
        studio.document.shapes.len() == 4
    });
    let roots = [
        T::Shape { id: text },
        T::Shape { id: ellipse },
        T::Group { id: group },
    ];
    let bounds = |cx: &mut VisualTestContext, target: T| -> TargetBounds {
        view.read_with(cx, |studio, _| {
            lasercraft::composition::targets_bounds(&studio.document, &[target]).unwrap()
        })
    };
    let centre = |b: TargetBounds| (b.x + b.width / 2., b.y + b.height / 2.);
    let revision = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.metadata.revision);

    // One object: Studio's Ctrl+Shift+Alt+M centres it on the bed.
    let (x, y) = shape_center(cx, &view, ellipse);
    let at = bed_point(cx, &view, (x, y));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "ellipse selected", |studio| {
        studio.selection.observed.targets == [roots[1]]
    });
    cx.simulate_keystrokes("secondary-shift-alt-m");
    settle(cx, &view, "ellipse centred on the bed", |studio| {
        let b = lasercraft::composition::targets_bounds(&studio.document, &[roots[1]]).unwrap();
        (b.x + b.width / 2. - 150.).abs() < 1e-9 && (b.y + b.height / 2. - 150.).abs() < 1e-9
    });

    // Shift-click a text letter and a group member, then Align ▸ Align top.
    for id in [text, a] {
        let (x, y) = shape_center(cx, &view, id);
        let at = bed_point(cx, &view, (x, y));
        cx.simulate_click(at, Modifiers::shift());
        cx.run_until_parked();
    }
    settle(cx, &view, "three roots selected", |studio| {
        studio.selection.observed.targets.len() == 3
    });
    let group_before = bounds(cx, roots[2]);
    click(cx, "object-Align");
    click(cx, "editor-menu-align-top");
    settle(cx, &view, "tops aligned", |studio| {
        let tops: Vec<_> = roots
            .iter()
            .map(|t| {
                lasercraft::composition::targets_bounds(&studio.document, &[*t])
                    .unwrap()
                    .y
            })
            .collect();
        tops.iter().all(|y| (y - tops[0]).abs() < 1e-9)
    });
    let top = bounds(cx, roots[2]).y;
    // The group moved as one object.
    assert_eq!(bounds(cx, roots[2]).width, group_before.width);
    assert_eq!(top, group_before.y);
    let aligned = revision(cx);

    // Align ▸ Distribute horizontal centers spaces the centres evenly.
    click(cx, "object-Align");
    click(cx, "editor-menu-distribute-centers");
    settle(cx, &view, "centres distributed", |studio| {
        studio.metadata.revision == aligned + 1
    });
    let mut centres: Vec<_> = roots.iter().map(|t| centre(bounds(cx, *t)).0).collect();
    centres.sort_by(f64::total_cmp);
    assert!((centres[1] - centres[0] - (centres[2] - centres[1])).abs() < 1e-9);
    assert!(roots.iter().all(|t| (bounds(cx, *t).y - top).abs() < 1e-9));

    // One undo step reverts the distribution and keeps the alignment.
    let before_undo = view.read_with(cx, |studio, _| studio.document.clone());
    view.update(cx, |studio, _| studio.undo());
    settle(cx, &view, "distribution undone", |studio| {
        studio.document != before_undo
    });
    assert!(roots.iter().all(|t| (bounds(cx, *t).y - top).abs() < 1e-9));
    assert_ne!(view.read_with(cx, |s, _| s.metadata.revision), aligned + 1);

    // "Align to: bed" makes Align left move every object to the bed's left edge.
    click(cx, "object-Align");
    click(cx, "editor-menu-align-to-bed");
    assert!(view.read_with(cx, |studio, _| studio.align_to_bed));
    click(cx, "object-Align");
    click(cx, "editor-menu-align");
    settle(cx, &view, "objects on the bed's left edge", |studio| {
        roots.iter().all(|t| {
            lasercraft::composition::targets_bounds(&studio.document, &[*t])
                .unwrap()
                .x
                .abs()
                < 1e-8
        })
    });
}

#[cfg(unix)]
#[gpui::test]
fn cut_option_queued_behind_a_busy_engine_applies_without_the_poll_clock(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1100.), px(1500.)));
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "set_targets_processing_mode",
        json!({"targets":[{"kind":"shape","id":id}],"mode":"cut"}),
    );
    settle(cx, &view, "cut mode shown", |studio| {
        studio.document == studio.handle.document()
    });
    let held = view.read_with(cx, |studio, _| crate::tests::hold_selection_session(studio));
    click(cx, "cut-option-kerf");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Waiting for the editor…");
        assert_eq!(studio.queued_edits.len(), 1);
    });
    crate::tests::release_selection_session(held);
    until_published(cx, &view, "queued Cut option never applied", |studio| {
        studio.queued_edits.is_empty()
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Cut options applied");
        let assignment = studio.document.vector_assignment(id).unwrap();
        assert!(assignment.cut.settings.cut_options.kerf_enabled);
    });
}

#[gpui::test]
fn cut_options_toggle_and_step_through_the_engine(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    // A tall window keeps the whole Cut settings panel on screen.
    cx.simulate_resize(size(px(1100.), px(1500.)));
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "set_targets_processing_mode",
        json!({"targets":[{"kind":"shape","id":id}],"mode":"cut"}),
    );
    settle(cx, &view, "cut mode shown", |studio| {
        studio.document == studio.handle.document()
    });
    let options = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            studio
                .handle
                .document()
                .vector_assignment(id)
                .unwrap()
                .cut
                .settings
                .cut_options
        })
    };
    click(cx, "cut-option-kerf");
    settle(cx, &view, "kerf on", |studio| {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .cut
            .settings
            .cut_options
            .kerf_enabled
    });
    click(cx, "cut-option-kerf-mm-plus");
    click(cx, "cut-option-kerf-mm-plus");
    settle(cx, &view, "kerf width", |studio| {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .cut
            .settings
            .cut_options
            .kerf_distance_mm
            == 0.1
    });
    click(cx, "cut-option-overcut");
    click(cx, "cut-option-tabs");
    settle(cx, &view, "tabs on", |studio| {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .cut
            .settings
            .cut_options
            .tabs_enabled
    });
    click(cx, "cut-option-tab-count-plus");
    click(cx, "cut-option-tabs-by-spacing");
    settle(cx, &view, "tab spacing", |studio| {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .cut
            .settings
            .cut_options
            .tab_placement
            == lasercraft::model::TabPlacement::Spacing
    });
    click(cx, "cut-option-tab-spacing-minus");
    settle(cx, &view, "tab spacing stepped", |studio| {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .cut
            .settings
            .cut_options
            .tab_spacing_mm
            == 90.
    });
    let o = options(cx);
    assert!(o.kerf_enabled && o.overcut_enabled && o.tabs_enabled);
    assert_eq!((o.tab_count, o.overcut_mm, o.tab_size_mm), (3, 0.5, 0.5));
    // Turning Kerf offset off keeps its width for next time, as in Studio.
    click(cx, "cut-option-kerf");
    settle(cx, &view, "kerf off", |studio| {
        !studio
            .document
            .vector_assignment(id)
            .unwrap()
            .cut
            .settings
            .cut_options
            .kerf_enabled
    });
    assert_eq!(options(cx).kerf_distance_mm, 0.1);
    assert!(view.read_with(cx, |studio, _| studio.handle.can_undo()));
}

#[gpui::test]
fn score_shows_every_cut_option_but_overcut_and_tabs_and_applies_them(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1100.), px(1500.)));
    draw_rectangle(cx, &view);
    let id = view.read_with(cx, |studio, _| studio.handle.document().shapes[0].id());
    let score = |studio: &Studio| {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .score
            .settings
            .cut_options
    };
    click(cx, "panel-tab-layer");
    assert!(cx.debug_bounds("cut-option-kerf").is_some());
    assert!(cx.debug_bounds("cut-option-overcut").is_none());
    assert!(cx.debug_bounds("cut-option-tabs").is_none());
    click(cx, "cut-option-kerf");
    settle(cx, &view, "score kerf on", |studio| {
        score(studio).kerf_enabled
    });
    click(cx, "cut-option-kerf-mm-plus");
    settle(cx, &view, "score kerf width", |studio| {
        score(studio).kerf_distance_mm == 0.05
    });
    assert!(cx.debug_bounds("cut-option-perforation-cut").is_none());
    click(cx, "cut-option-perforation");
    settle(cx, &view, "score perforation on", |studio| {
        score(studio).perforation_enabled
    });
    click(cx, "cut-option-perforation-cut-plus");
    settle(cx, &view, "perforation cut length", |studio| {
        score(studio).perforation_cut_mm == 2.5
    });
    click(cx, "cut-option-perforation-skip-minus");
    settle(cx, &view, "perforation skip length", |studio| {
        score(studio).perforation_skip_mm == 0.5
    });
    click(cx, "cut-option-shared-edges");
    settle(cx, &view, "score shared edges on", |studio| {
        score(studio).shared_edges_enabled
    });
    click(cx, "cut-option-shared-tolerance-plus");
    settle(cx, &view, "shared edge tolerance", |studio| {
        score(studio).shared_edge_tolerance_mm == 0.15
    });
    // The kerf offset set above keeps the edges apart, and the panel says so.
    assert!(cx.debug_bounds("cut-option-shared-kerf-note").is_some());
    click(cx, "cut-option-kerf");
    settle(cx, &view, "score kerf off", |studio| {
        !score(studio).kerf_enabled
    });
    assert!(cx.debug_bounds("cut-option-shared-kerf-note").is_none());
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Cut options applied");
    });
}

#[gpui::test]
fn engrave_panel_sets_fill_type_engraving_mode_angle_ramp_and_offset_direction(
    cx: &mut TestAppContext,
) {
    use lasercraft::material_context::{FillSettings, FillType, OffsetDirection, ScanMode};
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1100.), px(1500.)));
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    let epoch = handle.editor_snapshot().1.selection_epoch;
    action(
        &handle,
        "set_targets_vector_operation",
        json!({"targets":[{"kind":"shape","id":id}],"operation":"fill","expected_selection_epoch":epoch}),
    );
    settle(cx, &view, "fill shown", |studio| {
        studio.document == studio.handle.document()
    });
    let fill = |studio: &Studio| -> FillSettings {
        studio
            .document
            .vector_assignment(id)
            .unwrap()
            .fill
            .settings
            .clone()
    };
    click(cx, "fill-mode-unidirectional");
    settle(cx, &view, "uni-directional", |studio| {
        fill(studio).scan_mode == ScanMode::OneWay
    });
    click(cx, "fill-scan-angle-plus");
    click(cx, "fill-crosshatch");
    settle(cx, &view, "scan angle and crosshatch", |studio| {
        let f = fill(studio);
        f.scan_angle_degrees == 15. && f.cross_angle
    });
    click(cx, "fill-scan-angle-minus");
    settle(cx, &view, "scan angle back to 0", |studio| {
        fill(studio).scan_angle_degrees == 0.
    });
    click(cx, "fill-ramp");
    settle(cx, &view, "ramp on", |studio| fill(studio).ramp_enabled);
    click(cx, "fill-ramp-length-plus");
    click(cx, "fill-ramp-outer-edge");
    settle(cx, &view, "ramp length and outer edge", |studio| {
        let f = fill(studio);
        f.ramp_length_mm == 0.6 && f.ramp_outer_edge
    });
    // Offset Fill replaces Engraving mode and Ramp with its direction.
    click(cx, "fill-type");
    click(cx, "fill-type-offset");
    settle(cx, &view, "offset fill", |studio| {
        fill(studio).fill_type == FillType::Offset
    });
    assert!(cx.debug_bounds("fill-mode-unidirectional").is_none());
    assert!(cx.debug_bounds("fill-ramp").is_none());
    assert!(cx.debug_bounds("fill-crosshatch").is_none());
    click(cx, "fill-offset-outside-in");
    settle(cx, &view, "outside to inside", |studio| {
        fill(studio).offset_fill_direction == OffsetDirection::OutToIn
    });
    let f = view.read_with(cx, |studio, _| fill(studio));
    assert_eq!(
        f.scan_mode,
        ScanMode::OneWay,
        "Standard Fill options are kept"
    );
    assert!(view.read_with(cx, |studio, _| studio.handle.can_undo()));
}

/// A file dropped on the design is imported like a chosen one.
#[gpui::test]
fn files_dropped_on_the_design_are_imported(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-drop");
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str| dir.join(format!("{}-{name}", std::process::id()));
    let (picture, drawing, notes) = (file("photo.TIFF"), file("drawing.svg"), file("notes.txt"));
    image::RgbImage::from_pixel(30, 20, image::Rgb([200, 30, 10]))
        .save(&picture)
        .unwrap();
    std::fs::write(
        &drawing,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm"><path d="M0 0h9v9z"/></svg>"#,
    )
    .unwrap();
    std::fs::write(&notes, "hello").unwrap();
    let drop = |cx: &mut VisualTestContext, file: &std::path::Path| {
        let position = center(cx, "canvas-area");
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position,
            paths: gpui::ExternalPaths([file.to_owned()].into_iter().collect()),
        });
        cx.simulate_event(gpui::FileDropEvent::Submit { position });
        cx.simulate_event(gpui::FileDropEvent::Ended);
    };
    drop(cx, &picture);
    settle(cx, &view, "picture imported", |s| {
        s.active_bitmap().is_some()
    });
    drop(cx, &drawing);
    settle(cx, &view, "drawing imported", |s| {
        s.document.shapes.len() == 2 && !s.file_busy
    });
    drop(cx, &notes);
    settle(cx, &view, "refused", |s| {
        s.message.contains("BMP, GIF or TIFF file")
    });
    view.read_with(cx, |s, _| assert_eq!(s.document.shapes.len(), 2));
    for file in [picture, drawing, notes] {
        std::fs::remove_file(file).unwrap();
    }
}

/// The Object tab says whether a picture has enough pixels for its size, and
/// opens Crop and Trace.
#[gpui::test]
fn a_picture_enlarged_too_far_warns_in_the_object_tab(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let path =
        std::env::temp_dir().join(format!("lasercraft-ui-coarse-{}.png", std::process::id()));
    image::GrayImage::from_pixel(120, 60, image::Luma([90]))
        .save(&path)
        .unwrap();
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    // 120 pixels over 20 mm: 60 per cm, one for each line.
    let imported = handle.action(
        "import_bitmap_file",
        json!({"path":path,"width_mm":20}),
        false,
    );
    std::fs::remove_file(&path).unwrap();
    assert!(imported.ok, "{imported:?}");
    settle(cx, &view, "selected", |s| s.active_bitmap().is_some());
    bounds(cx, "picture-detail");
    assert!(cx.debug_bounds("picture-too-coarse").is_none());

    let resize = |cx: &mut VisualTestContext, width: f64| {
        let epoch = handle.editor_snapshot().1.selection_epoch;
        let id = handle.document().shapes[0].id();
        action(
            &handle,
            "resize_targets",
            json!({"targets":[{"kind":"shape","id":id}],"width":width,"lock_aspect":true,
                "expected_selection_epoch":epoch}),
        );
        settle(cx, &view, "resized", |s| {
            (s.document.shapes[0].bounds().2 - width).abs() < 1e-6
        });
        cx.run_until_parked();
    };
    // Two lines per pixel is the limit; past it the warning shows.
    resize(cx, 40.);
    bounds(cx, "picture-detail");
    assert!(cx.debug_bounds("picture-too-coarse").is_none());
    resize(cx, 60.);
    let (warning, panel) = (bounds(cx, "picture-too-coarse"), inspector(cx).unwrap());
    assert!(warning.right() <= panel.right());

    click(cx, "picture-crop");
    assert!(cx.debug_bounds("crop-panel").is_some());
    click(cx, "crop-cancel");
    click(cx, "picture-trace");
    assert!(view.read_with(cx, |s, _| s.trace_dialog.is_some()));
}

#[gpui::test]
fn bitmap_panel_sets_mode_density_and_adjustments(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    resize(cx, 1100., 1500.);
    let path =
        std::env::temp_dir().join(format!("lasercraft-ui-bitmap-{}.png", std::process::id()));
    std::fs::write(
        &path,
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
    )
    .unwrap();
    let imported = view.read_with(cx, |studio, _| {
        studio
            .handle
            .action("import_bitmap_file", json!({"path":path}), false)
    });
    std::fs::remove_file(&path).unwrap();
    assert!(imported.ok, "{imported:?}");
    settle(cx, &view, "bitmap selected", |studio| {
        studio.active_bitmap().is_some() && studio.bitmap_draft.is_some()
    });
    let engrave = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            studio
                .handle
                .document()
                .shapes
                .iter()
                .find_map(|shape| match shape {
                    Shape::Bitmap { engrave, .. } => Some(*engrave),
                    _ => None,
                })
        })
        .unwrap()
    };

    // Lines in one direction or both, as for a filled shape.
    use lasercraft::material_context::ScanMode;
    assert_eq!(engrave(cx).scan_mode, ScanMode::Zigzag);
    for (id, mode) in [
        ("bitmap-unidirectional", ScanMode::OneWay),
        ("bitmap-bidirectional", ScanMode::Zigzag),
    ] {
        click(cx, id);
        settle(cx, &view, id, |studio| {
            studio.active_bitmap().unwrap().scan_mode == mode
        });
    }

    // The mode menu lists every mode; picking one applies it.
    click(cx, "bitmap-mode");
    for name in [
        "grayscale",
        "jarvis",
        "bayer",
        "floyd",
        "stucki",
        "atkinson",
        "sierra",
        "threshold",
        "halftone",
        "pass-through",
    ] {
        bounds(cx, &format!("bitmap-mode-{name}"));
    }
    click(cx, "bitmap-mode-floyd");
    settle(cx, &view, "mode applied", |studio| {
        studio.active_bitmap().unwrap().mode == lasercraft::raster::BitmapMode::Floyd
    });

    // Lines per cm is editable for bitmaps (1–300).
    click(cx, "processing-input-3");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("20");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "density applied", |studio| {
        studio.active_bitmap().unwrap().density_lines_cm == 20
    });

    // Adjust steppers and Invert apply at once; Reset clears them.
    click(cx, "bitmap-adjust-plus-0");
    settle(cx, &view, "brightness applied", |studio| {
        studio.active_bitmap().unwrap().adjust.brightness == 10.
    });
    click(cx, "bitmap-adjust-minus-2");
    settle(cx, &view, "gamma applied", |studio| {
        studio.active_bitmap().unwrap().adjust.gamma == 0.9
    });
    click(cx, "bitmap-invert");
    settle(cx, &view, "invert applied", |studio| {
        studio.active_bitmap().unwrap().adjust.invert
    });
    let settings = engrave(cx);
    assert_eq!(settings.mode, lasercraft::raster::BitmapMode::Floyd);
    assert_eq!(settings.density_lines_cm, 20);
    // The canvas previews the processed black-and-white grid.
    view.read_with(cx, |studio, _| {
        let image = studio
            .geometry
            .outlines
            .iter()
            .find_map(|outline| outline.image.clone())
            .expect("bitmap preview");
        assert!(
            image
                .as_bytes(0)
                .unwrap()
                .iter()
                .all(|&v| v == 0 || v == 255)
        );
    });
    click(cx, "bitmap-adjust-reset");
    settle(cx, &view, "adjustments reset", |studio| {
        studio.active_bitmap().unwrap().adjust == Default::default()
    });
    assert_eq!(engrave(cx).mode, lasercraft::raster::BitmapMode::Floyd);

    // The angle of the lines, and its turn at each pass once there are two.
    click(cx, "bitmap-scan-angle-plus");
    settle(cx, &view, "angle applied", |studio| {
        studio.active_bitmap().unwrap().scan_angle_degrees == 15.
    });
    assert!(cx.debug_bounds("bitmap-pass-turn").is_none());
    click(cx, "processing-input-2");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("2");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "passes applied", |studio| {
        studio.active_bitmap().unwrap().passes == 2
    });
    click(cx, "bitmap-pass-turn-plus");
    settle(cx, &view, "turn applied", |studio| {
        studio.active_bitmap().unwrap().pass_turn_degrees == 15.
    });
    // Pass-through says why it has neither.
    click(cx, "bitmap-mode");
    click(cx, "bitmap-mode-pass-through");
    settle(cx, &view, "pass-through applied", |studio| {
        studio.active_bitmap().unwrap().mode == lasercraft::raster::BitmapMode::PassThrough
    });
    bounds(cx, "bitmap-angle-fixed");
    assert!(cx.debug_bounds("bitmap-scan-angle").is_none());
}

/// The black and white points, the effect and its detail size change the
/// picture on the canvas at once, and Reset gives it back.
#[gpui::test]
fn picture_points_blur_and_effects_show_on_the_canvas(cx: &mut TestAppContext) {
    use lasercraft::raster::ImageEffect;
    let (view, cx) = open(cx, Studio::new());
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-image-effects");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-steps.png", std::process::id()));
    image::GrayImage::from_fn(50, 20, |x, _| image::Luma([if x < 25 { 10 } else { 200 }]))
        .save(&file)
        .unwrap();
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(
        &handle,
        "import_bitmap_file",
        json!({"path": file, "width_mm": 50}),
    );
    std::fs::remove_file(&file).unwrap();
    settle(cx, &view, "picture selected", |studio| {
        studio.active_bitmap().is_some() && studio.bitmap_draft.is_some()
    });
    let greys = |studio: &Studio| -> std::collections::BTreeSet<u8> {
        let image = studio.geometry.outlines[0].image.clone().unwrap();
        let bytes = image.as_bytes(0).unwrap();
        bytes.chunks(4).map(|pixel| pixel[0]).collect()
    };
    let adjust = |studio: &Studio| studio.active_bitmap().unwrap().adjust;
    let before = view.read_with(cx, |studio, _| greys(studio));
    assert!(before.contains(&10) && before.contains(&200));
    // The size of the details is asked for only once something uses it.
    assert!(cx.debug_bounds("bitmap-adjust-plus-9").is_none());

    click(cx, "bitmap-adjust-plus-7");
    click(cx, "bitmap-adjust-plus-7");
    settle(cx, &view, "black point applied", |studio| {
        adjust(studio).black_point == 10. && greys(studio).contains(&0)
    });
    click(cx, "bitmap-adjust-minus-8");
    settle(cx, &view, "white point applied", |studio| {
        adjust(studio).white_point == 250.
    });
    click(cx, "bitmap-adjust-reset");
    settle(cx, &view, "points reset", |studio| greys(studio) == before);

    click(cx, "bitmap-adjust-minus-3");
    settle(cx, &view, "blurred", |studio| {
        adjust(studio).sharpen == -10. && greys(studio).len() > before.len()
    });
    click(cx, "bitmap-adjust-plus-9");
    settle(cx, &view, "detail applied", |studio| {
        adjust(studio).detail_mm == 0.1
    });
    click(cx, "bitmap-adjust-reset");
    settle(cx, &view, "blur reset", |studio| greys(studio) == before);

    for (id, effect) in [
        ("sketch", ImageEffect::Sketch),
        ("edges", ImageEffect::Outline),
        ("emboss", ImageEffect::Emboss),
        ("none", ImageEffect::None),
    ] {
        click(cx, &format!("bitmap-effect-{id}"));
        settle(cx, &view, id, |studio| adjust(studio).effect == effect);
        let shown = view.read_with(cx, |studio, _| greys(studio));
        assert_eq!(shown == before, effect == ImageEffect::None, "{id}");
        if effect == ImageEffect::Outline {
            assert_eq!(shown, [0, 255].into());
        }
    }
}

/// Threshold and Halftone show their own options and Pass-through hides what
/// it ignores; the canvas follows each, and says why a turned picture can't
/// pass through.
#[gpui::test]
fn threshold_halftone_and_pass_through_options_show_on_the_canvas(cx: &mut TestAppContext) {
    use lasercraft::raster::BitmapMode;
    let (view, cx) = open(cx, Studio::new());
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-image-modes");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-gradient.png", std::process::id()));
    image::GrayImage::from_fn(50, 20, |x, _| image::Luma([(x * 5) as u8]))
        .save(&file)
        .unwrap();
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = action(
        &handle,
        "import_bitmap_file",
        json!({"path": file, "width_mm": 50}),
    )["id"]
        .clone();
    std::fs::remove_file(&file).unwrap();
    settle(cx, &view, "picture selected", |studio| {
        studio.active_bitmap().is_some() && studio.bitmap_draft.is_some()
    });
    // The canvas picture's size and how many of its pixels are black.
    let canvas = |studio: &Studio| {
        let image = studio.geometry.outlines[0].image.clone()?;
        let black = image.as_bytes(0)?.chunks(4).filter(|p| p[0] == 0).count();
        Some((image.size(0).width.0, image.size(0).height.0, black))
    };
    let pick = |cx: &mut VisualTestContext, name: &str, mode: BitmapMode| {
        click(cx, "bitmap-mode");
        click(cx, &format!("bitmap-mode-{name}"));
        settle(cx, &view, name, |studio| {
            studio.active_bitmap().is_some_and(|b| b.mode == mode)
        });
    };

    pick(cx, "threshold", BitmapMode::Threshold);
    assert!(cx.debug_bounds("bitmap-adjust-plus-5").is_none());
    let (width, height, before) = view.read_with(cx, |studio, _| canvas(studio)).unwrap();
    assert_eq!((width, height), (300, 120), "60 lines per cm");
    click(cx, "bitmap-adjust-minus-4");
    settle(cx, &view, "level applied", |studio| {
        studio.active_bitmap().unwrap().threshold == 123.
    });
    let (_, _, after) = view.read_with(cx, |studio, _| canvas(studio)).unwrap();
    // One gray step of the gradient is six columns.
    assert_eq!(before - after, 6 * 120);

    pick(cx, "halftone", BitmapMode::Halftone);
    assert!(cx.debug_bounds("bitmap-adjust-plus-4").is_none());
    click(cx, "bitmap-adjust-plus-5");
    settle(cx, &view, "spacing applied", |studio| {
        studio.active_bitmap().unwrap().halftone.spacing_mm == 1.1
    });
    click(cx, "bitmap-adjust-minus-6");
    settle(cx, &view, "angle applied", |studio| {
        studio.active_bitmap().unwrap().halftone.angle_degrees == 40.
    });

    pick(cx, "pass-through", BitmapMode::PassThrough);
    bounds(cx, "bitmap-pass-through");
    assert!(cx.debug_bounds("bitmap-invert").is_none());
    assert!(cx.debug_bounds("processing-slider-3").is_none());
    view.read_with(cx, |studio, _| {
        // The picture's own 50 × 20 pixels, one of the columns black.
        assert_eq!(canvas(studio), Some((50, 20, 20)));
        assert_eq!(studio.pass_through_lines(), Ok(10.));
    });
    action(
        &handle,
        "rotate_targets",
        json!({"targets":[{"kind":"shape","id":id}],"degrees":30}),
    );
    settle(cx, &view, "refusal shown", |studio| {
        studio
            .geometry
            .error
            .as_ref()
            .is_some_and(|e| e.contains("upright"))
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(canvas(studio), None);
        assert!(studio.pass_through_lines().unwrap_err().contains("upright"));
    });
}

#[cfg(unix)]
#[gpui::test]
fn material_test_dialog_adds_a_labelled_grid_from_the_selected_settings(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    let epoch = handle.editor_snapshot().1.selection_epoch;
    action(
        &handle,
        "set_vector_operation",
        json!({"shape_id": id, "operation": "cut", "expected_selection_epoch": epoch}),
    );
    settle(cx, &view, "cut selected", |studio| {
        studio
            .document
            .vector_assignment(id)
            .is_ok_and(|b| b.active_operation == lasercraft::material_context::VectorOperation::Cut)
    });
    // From Device ▸ Material test grid the test starts as a Cut test of the selection.
    click(cx, "menubar-device");
    click(cx, "editor-menu-device.material_test");
    view.read_with(cx, |studio, _| {
        let dialog = studio.material_test.as_ref().expect("dialog open");
        assert_eq!(
            dialog.grid.operation,
            lasercraft::material_test::TestOperation::Cut
        );
        assert_eq!(dialog.grid.title, "Cut test");
    });
    // Rows test passes instead of speed; three rows of one to three passes.
    click(cx, "material-test-rows-Passes");
    for (field, value) in [(5, "1"), (6, "3"), (7, "3")] {
        click(cx, &format!("material-test-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
    // With the engine busy, Create waits for the reply instead of failing.
    let held = view.read_with(cx, |studio, _| crate::tests::hold_selection_session(studio));
    click(cx, "material-test-create");
    view.read_with(cx, |studio, _| {
        let dialog = studio.material_test.as_ref().expect("dialog waits");
        assert!(dialog.pending);
        assert_eq!(dialog.error, None);
        assert_eq!(studio.message, "Create is waiting…");
    });
    // A second press while it waits adds nothing more.
    click(cx, "material-test-create");
    crate::tests::release_selection_session(held);
    settle(cx, &view, "grid added", |studio| {
        studio.material_test.is_none() && studio.document.shapes.len() > 1
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Material test added. Once it is burned, select the best square and choose Save as material"
        );
    });
    let document = handle.document();
    // The rectangle, 5 × 3 cells, a title, two axis names and 5 + 3 values.
    assert_eq!(document.shapes.len(), 1 + 15 + 11);
    let passes: Vec<_> = document.processing_settings[1..16]
        .iter()
        .map(|b| (b.active_operation, b.cut.settings.passes))
        .collect();
    assert!(
        passes
            .iter()
            .all(|(op, _)| *op == lasercraft::material_context::VectorOperation::Cut)
    );
    assert_eq!(passes[0].1, 3, "the top row has the most passes");
    assert_eq!(passes[14].1, 1);
    assert_eq!(handle.editor_snapshot().1.selection_targets.len(), 26);

    // A value out of range keeps the dialog open with the reason.
    click(cx, "rail-9");
    click(cx, "applications-material-test");
    click(cx, "material-test-field-2");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("150");
    click(cx, "material-test-create");
    view.read_with(cx, |studio, _| {
        let dialog = studio.material_test.as_ref().expect("dialog stays open");
        assert_eq!(
            dialog.error.as_deref(),
            Some("Power (%) must be between 0 and 100 %")
        );
    });
    click(cx, "material-test-cancel");
    assert!(view.read_with(cx, |studio, _| studio.material_test.is_none()));
    assert_eq!(handle.document().shapes.len(), 27);
}

#[gpui::test]
fn material_test_dialog_adds_fine_detail_and_image_mode_tests(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    click(cx, "rail-9");
    click(cx, "applications-material-test");
    click(cx, "material-test-kind-Fine detail");
    assert!(cx.debug_bounds("material-test-field-0").is_none());
    let enter = |cx: &mut VisualTestContext, field: usize, value: &str| {
        click(cx, &format!("material-test-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    };
    // A value out of range keeps the dialog open with the reason.
    enter(cx, 9, "150");
    click(cx, "material-test-create");
    view.read_with(cx, |studio, _| {
        let dialog = studio.material_test.as_ref().expect("dialog stays open");
        assert_eq!(
            dialog.error.as_deref(),
            Some("Power (%) must be between 1 and 100")
        );
    });
    enter(cx, 9, "30");
    enter(cx, 11, "120");
    click(cx, "material-test-create");
    settle(cx, &view, "fine detail added", |studio| {
        studio.material_test.is_none() && studio.document.shapes.len() == 60
    });
    let document = handle.document();
    let engraved: Vec<_> = (document.processing_settings.iter())
        .filter(|b| b.active_operation == lasercraft::material_context::VectorOperation::Fill)
        .map(|b| {
            (
                b.fill.settings.power_percent,
                b.fill.settings.density_lines_per_cm,
            )
        })
        .collect();
    assert_eq!(engraved, [(30., 120); 28]);
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Material test added. Its labels are scored; Undo removes it"
        );
    });
    action(&handle, "undo", json!({}));
    assert!(handle.document().shapes.is_empty());

    click(cx, "rail-9");
    click(cx, "applications-material-test");
    click(cx, "material-test-kind-Image modes");
    click(cx, "material-test-create");
    settle(cx, &view, "image modes added", |studio| {
        studio.material_test.is_none()
            && studio.document.shapes.len() == 2 * lasercraft::raster::BitmapMode::ALL.len()
    });
}

#[gpui::test]
fn material_test_dialog_adds_a_focus_row_and_a_bitmap_grid(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    click(cx, "rail-9");
    click(cx, "applications-material-test");
    // Columns step the focus offset from -2 to +2 mm; one row at 10 mm/s.
    click(cx, "material-test-columns-Focus");
    for (field, value) in [(1, "-2"), (2, "2"), (3, "5"), (7, "1")] {
        click(cx, &format!("material-test-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
    click(cx, "material-test-create");
    settle(cx, &view, "focus row added", |studio| {
        studio.material_test.is_none() && !studio.document.shapes.is_empty()
    });
    let document = handle.document();
    let offsets: Vec<_> = document.processing_settings[..5]
        .iter()
        .map(|b| b.score.settings.cut_options.focus_offset_mm)
        .collect();
    assert_eq!(offsets, [-2., -1., 0., 1., 2.]);

    // Bitmap: black squares engraved at each power and speed. Focus is for
    // Score and Cut only, so the dialog says so until columns go back to Power.
    click(cx, "rail-9");
    click(cx, "applications-material-test");
    click(cx, "material-test-operation-Bitmap");
    click(cx, "material-test-columns-Focus");
    click(cx, "material-test-create");
    view.read_with(cx, |studio, _| {
        let dialog = studio.material_test.as_ref().expect("dialog stays open");
        assert_eq!(
            dialog.error.as_deref(),
            Some("Engrave and Bitmap tests can't change the focus; use Score or Cut")
        );
    });
    click(cx, "material-test-columns-Power");
    for (field, value) in [(3, "2"), (7, "2")] {
        click(cx, &format!("material-test-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
    click(cx, "material-test-create");
    let before = document.shapes.len();
    settle(cx, &view, "bitmap grid added", |studio| {
        studio.material_test.is_none() && studio.document.shapes.len() > before
    });
    let document = handle.document();
    let images = document.shapes[before..]
        .iter()
        .filter(|s| matches!(s, lasercraft::model::Shape::Bitmap { .. }))
        .count();
    assert_eq!(images, 4);
}

#[gpui::test]
fn material_test_dialog_adds_a_line_spacing_test_for_engraving_only(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    click(cx, "rail-9");
    click(cx, "applications-material-test");
    click(cx, "material-test-rows-Lines per cm");
    for (field, value) in [(3, "1"), (5, "50"), (6, "100"), (7, "2")] {
        click(cx, &format!("material-test-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
    click(cx, "material-test-create");
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.material_test.as_ref().unwrap().error.as_deref(),
            Some("Score and Cut tests have no Lines per cm; use Engrave or Bitmap")
        );
    });
    click(cx, "material-test-operation-Engrave");
    click(cx, "material-test-create");
    settle(cx, &view, "line spacing test added", |studio| {
        studio.material_test.is_none() && !studio.document.shapes.is_empty()
    });
    let density: Vec<_> = handle.document().processing_settings[..2]
        .iter()
        .map(|b| b.fill.settings.density_lines_per_cm)
        .collect();
    assert_eq!(density, [100, 50]);
}

#[gpui::test]
fn applications_smart_nesting_packs_the_selection_and_reports_what_did_not_fit(
    cx: &mut TestAppContext,
) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let a = handle.add_rectangle(200., 100., 40., 20.).unwrap();
    let b = handle.add_rectangle(20., 200., 60., 60.).unwrap();
    let targets = [T::Shape { id: a }, T::Shape { id: b }];
    action(
        &handle,
        "select_targets",
        json!({"targets": targets, "change": "replace"}),
    );
    settle(cx, &view, "selection shown", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    // The button's hint makes room for the menu, and Escape closes the menu
    // without touching the selection.
    click(cx, "rail-9");
    assert!(view.read_with(cx, |studio, _| {
        studio.applications_open && studio.hover_hint.is_none()
    }));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |studio, _| {
        !studio.applications_open && studio.selection.observed.targets.len() == 2
    }));
    click(cx, "rail-9");
    click(cx, "applications-nesting");
    view.read_with(cx, |studio, _| {
        assert!(studio.nesting.is_some() && !studio.applications_open);
        assert_eq!(
            studio.composition_blocker(),
            Some("Close the open dialog first")
        );
    });
    // The dialog is modal: editor shortcuts don't reach the artwork, Escape closes it.
    cx.simulate_keystrokes("delete");
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |studio, _| {
        assert!(studio.nesting.is_none());
        assert_eq!(studio.document.shapes.len(), 2);
    });

    // A 100 × 30 mm area holds the rectangle; the square stays put.
    let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
    click(cx, "rail-9");
    click(cx, "applications-nesting");
    for (field, value) in [(2, "100"), (3, "30")] {
        click(cx, &format!("nesting-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
    click(cx, "nesting-rotate");
    click(cx, "nesting-start");
    settle(cx, &view, "nested", |studio| studio.nesting.is_none());
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Nested 1 object using 27% of the area; 1 object did not fit and stayed where it was"
        );
        assert_eq!(studio.metadata.revision, revision + 1);
        let at = |id| {
            let b = lasercraft::composition::targets_bounds(&studio.document, &[T::Shape { id }])
                .unwrap();
            (b.x, b.y)
        };
        let (x, y) = at(a);
        assert!((x - 0.5).abs() < 1e-5 && (y - 0.5).abs() < 1e-5, "{x} {y}");
        assert_eq!(at(b), (20., 200.));
        assert_eq!(studio.selection.observed.targets, targets);
    });
}

#[gpui::test]
fn smart_nesting_fills_a_selected_shape_with_copies_after_a_preview(cx: &mut TestAppContext) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let part = handle.add_rectangle(200., 200., 20., 10.).unwrap();
    action(
        &handle,
        "add_ellipse",
        json!({"x": 20, "y": 20, "width": 100, "height": 100}),
    );
    let targets = [T::Shape { id: part }, T::Shape { id: 2 }];
    action(
        &handle,
        "select_targets",
        json!({"targets": targets, "change": "replace"}),
    );
    settle(cx, &view, "both selected", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    click(cx, "rail-9");
    click(cx, "applications-nesting");
    click(cx, "nesting-in-shape");
    let note = |studio: &Studio| studio.sheet_preview_note().and_then(Result::ok);
    settle(cx, &view, "one part previewed", |studio| {
        note(studio).is_some_and(|n| n.starts_with("1 part, 3%"))
    });
    // The rectangle as the sheet has no room for the disk.
    click(cx, "nesting-next-sheet");
    settle(
        cx,
        &view,
        "refusal shown",
        |studio| matches!(studio.sheet_preview_note(), Some(Err(e)) if e.contains("None of the parts")),
    );
    click(cx, "nesting-next-sheet");
    type_into(cx, &[("nesting-field-5", "100")]);
    settle(cx, &view, "too many", |studio| {
        note(studio).is_some_and(|n| n.contains("no room for"))
    });
    click(cx, "nesting-fill");
    settle(cx, &view, "fill previewed", |studio| {
        note(studio).is_some_and(|n| !n.contains("no room") && n.contains("% of the sheet used"))
    });
    let parts: usize = view
        .read_with(cx, |studio, _| note(studio))
        .and_then(|n| n.split(' ').next()?.parse().ok())
        .unwrap();
    assert!(parts >= 20, "{parts}");
    let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
    assert_eq!(
        view.read_with(cx, |studio, _| studio.document.shapes.len()),
        2,
        "the preview adds nothing"
    );
    click(cx, "nesting-start");
    settle(cx, &view, "nested", |studio| studio.nesting.is_none());
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.document.shapes.len(), parts + 1);
        assert_eq!(studio.metadata.revision, revision + 1);
        assert!(
            studio
                .message
                .text
                .starts_with(&format!("Nested {parts} objects")),
            "{}",
            studio.message
        );
        for shape in studio.document.shapes.iter().filter(|s| s.id() != 2) {
            let (x, y, w, h) = shape.bounds();
            for (x, y) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
                assert!((x - 70.).hypot(y - 70.) <= 49.501, "{x} {y}");
            }
        }
    });
}

#[gpui::test]
fn smart_nesting_picks_its_area_on_the_canvas_and_packs_outlines_compactly(
    cx: &mut TestAppContext,
) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    // Two right triangles: their 40 mm boxes don't fit a 50 mm area together,
    // their outlines do, one turned into the other's gap.
    for x in [100., 200.] {
        action(
            &handle,
            "add_path",
            json!({"points":[{"x":x,"y":150},{"x":x + 40.,"y":150},{"x":x,"y":190},{"x":x,"y":150}]}),
        );
    }
    let targets = [T::Shape { id: 1 }, T::Shape { id: 2 }];
    action(
        &handle,
        "select_targets",
        json!({"targets": targets, "change": "replace"}),
    );
    settle(cx, &view, "selection shown", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    click(cx, "rail-9");
    click(cx, "applications-nesting");
    let fields = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, cx| {
            let dialog = studio.nesting.as_ref().unwrap();
            dialog.inputs[..4]
                .iter()
                .map(|input| input.read(cx).value().to_string())
                .collect::<Vec<_>>()
        })
    };
    let title = window_title(cx, "nesting-panel").center();
    drag(cx, title, title + point(px(50.), px(-5.)));
    let moved = window_title(cx, "nesting-panel");
    // Escape while picking goes back to the dialog, area unchanged.
    click(cx, "nesting-pick-area");
    assert!(view.read_with(cx, |studio, _| {
        studio.nesting.as_ref().unwrap().picking.is_some()
    }));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |studio, _| {
        let dialog = studio.nesting.as_ref().expect("dialog stays open");
        assert!(dialog.picking.is_none());
    });
    // The dialog comes back where it was moved to.
    assert_eq!(window_title(cx, "nesting-panel"), moved);
    // A drag on the canvas sets the area and brings the dialog back.
    click(cx, "nesting-pick-area");
    let (from, to) = (
        bed_point(cx, &view, (10., 10.)),
        bed_point(cx, &view, (60., 60.)),
    );
    drag(cx, from, to);
    view.read_with(cx, |studio, _| {
        assert!(studio.nesting.as_ref().unwrap().picking.is_none());
        assert_eq!(studio.document.shapes.len(), 2);
    });
    assert_eq!(fields(cx), ["10", "10", "50", "50"]);
    click(cx, "nesting-rotate");
    click(cx, "nesting-compact");
    click(cx, "nesting-start");
    settle(cx, &view, "nested", |studio| studio.nesting.is_none());
    view.read_with(cx, |studio, _| {
        assert!(
            studio.message.starts_with("Nested 2 objects"),
            "{}",
            studio.message
        );
        for id in [1, 2] {
            let b = lasercraft::composition::targets_bounds(&studio.document, &[T::Shape { id }])
                .unwrap();
            assert!(b.x >= 10.5 - 1e-6 && b.x + b.width <= 59.5 + 1e-6, "{b:?}");
            assert!(b.y >= 10.5 - 1e-6 && b.y + b.height <= 59.5 + 1e-6, "{b:?}");
        }
    });
    // Whole bed puts the area back.
    click(cx, "rail-9");
    click(cx, "applications-nesting");
    click(cx, "nesting-pick-area");
    drag(cx, from, to);
    click(cx, "nesting-whole-bed");
    let bed = view.read_with(cx, |studio, _| {
        (studio.document.width_mm, studio.document.height_mm)
    });
    assert_eq!(
        fields(cx),
        ["0", "0", &bed.0.to_string(), &bed.1.to_string()]
    );
}

#[gpui::test]
fn applications_menu_generates_a_selected_box(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-9");
    click(cx, "applications-box");
    assert!(view.read_with(cx, |studio, _| studio.generator.is_some()
        && !studio.applications_open));
    // Fingers thinner than the material keep the dialog open with the reason.
    click(cx, "generator-field-4");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("2");
    click(cx, "generator-create");
    view.read_with(cx, |studio, _| {
        let dialog = studio.generator.as_ref().expect("dialog stays open");
        assert_eq!(
            dialog.error.as_deref(),
            Some("Finger width must be at least the material thickness")
        );
    });
    // Blank is automatic; an open box has five panels.
    click(cx, "generator-field-4");
    cx.simulate_keystrokes("secondary-a backspace");
    click(cx, "generator-lid-open");
    click(cx, "generator-create");
    settle(cx, &view, "box added", |studio| {
        studio.generator.is_none() && studio.document.shapes.len() == 5
    });
    let handle = view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Box added, set to Cut; Undo removes it");
        studio.handle.clone()
    });
    let document = handle.document();
    assert_eq!(document.groups.len(), 1);
    assert_eq!(
        handle.editor_snapshot().1.selection_targets,
        vec![lasercraft::composition::SelectionTarget::Group {
            id: document.groups[0].id
        }]
    );
}

/// The hinge takes the selected rectangle's size and place, shows the slits
/// as it is typed, and refuses a gap that leaves no material.
#[gpui::test]
fn living_hinge_fills_the_selected_rectangle(cx: &mut TestAppContext) {
    use lasercraft::composition::{SelectionTarget, targets_bounds};
    use lasercraft::generators::Generator;
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let (panel, drawn) = view.read_with(cx, |studio, _| {
        let id = studio.document.shapes[0].id();
        let targets = [SelectionTarget::Shape { id }];
        (id, targets_bounds(&studio.document, &targets).unwrap())
    });
    click(cx, "rail-9");
    // The last row of the menu is inside the 740 px window.
    assert!(bounds(cx, "applications-hinge").bottom() <= px(740.));
    click(cx, "applications-hinge");
    bounds(cx, "generator-rectangle");
    bounds(cx, "generator-preview");
    view.read_with(cx, |studio, _| {
        let Some(Generator::Hinge(p)) = studio.generator.as_ref().map(|d| &d.generator) else {
            panic!("the hinge dialog is open");
        };
        assert_eq!((p.width_mm, p.height_mm), (drawn.width, drawn.height));
    });
    let type_into = |cx: &mut VisualTestContext, field: usize, text: &str| {
        click(cx, &format!("generator-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(text);
        cx.run_until_parked();
    };
    // No material between slits: no preview, and nothing is added.
    type_into(cx, 2, "10");
    type_into(cx, 3, "0");
    assert!(cx.debug_bounds("generator-preview").is_none());
    click(cx, "generator-create");
    view.read_with(cx, |studio, _| {
        let dialog = studio.generator.as_ref().expect("dialog stays open");
        let error = dialog.error.as_deref().unwrap_or_default();
        assert!(
            error.starts_with("The gap must be at least 0.5 mm"),
            "{error}"
        );
        assert_eq!(studio.document.shapes.len(), 1);
    });
    type_into(cx, 3, "2");
    click(cx, "generator-hinge-sideways");
    bounds(cx, "generator-preview");
    click(cx, "generator-create");
    settle(cx, &view, "hinge added", |studio| {
        studio.generator.is_none() && studio.document.shapes.len() == 2
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Living hinge added, set to Cut; Undo removes it"
        );
        let mut ids = studio.document.shapes.iter().map(|shape| shape.id());
        let id = ids.find(|id| *id != panel).unwrap();
        assert_eq!(
            studio.document.vector_operation(id),
            Some(VectorOperation::Cut)
        );
        let b = targets_bounds(&studio.document, &[SelectionTarget::Shape { id }]).unwrap();
        // Side to side, the slits reach both edges of the rectangle.
        assert!((b.x - drawn.x).abs() < 0.01 && (b.width - drawn.width).abs() < 0.01);
        let middle = |y: f64, height: f64| y + height / 2.;
        assert!((middle(b.y, b.height) - middle(drawn.y, drawn.height)).abs() < 0.01);
    });
}

/// With a narrow marked area selected, the joint fit test is placed inside
/// it, laid out to fit at the default finger width; one too small for it
/// keeps the dialog open with the reason.
#[gpui::test]
fn joint_fit_test_fits_the_selected_marked_area(cx: &mut TestAppContext) {
    use crate::marking_ui::{Area, Point, Shape};
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let mark = |cx: &mut VisualTestContext, to: (f64, f64)| {
        view.update(cx, |studio, cx| {
            studio.marking.areas = vec![Area {
                id: "scrap".into(),
                shape: Shape::Rectangle,
                points: vec![Point { x: 150., y: 40. }, Point { x: to.0, y: to.1 }],
                circle: None,
            }];
            studio.marking.selected_area = Some("scrap".into());
            cx.notify();
        });
    };
    // Too small: 40 × 40 mm.
    mark(cx, (190., 80.));
    click(cx, "rail-9");
    click(cx, "applications-fit-test");
    bounds(cx, "generator-marked-area");
    click(cx, "generator-create");
    view.read_with(cx, |studio, _| {
        let dialog = studio.generator.as_ref().expect("dialog stays open");
        let error = dialog.error.as_deref().unwrap_or_default();
        assert!(
            error.starts_with("The joint fit test doesn't fit the 40 × 40 mm area"),
            "{error}"
        );
        assert!(studio.document.shapes.is_empty());
    });
    // The 8 Dec scrap: 81 × 202 mm, too narrow for the pairs side by side.
    mark(cx, (231., 242.));
    click(cx, "generator-create");
    settle(cx, &view, "fit test added", |studio| {
        studio.generator.is_none() && studio.document.shapes.len() == 11
    });
    view.read_with(cx, |studio, _| {
        let targets: Vec<_> = studio
            .document
            .shapes
            .iter()
            .map(|shape| T::Shape { id: shape.id() })
            .collect();
        let b = lasercraft::composition::targets_bounds(&studio.document, &targets).unwrap();
        assert!(b.x >= 150. - 1e-6 && b.x + b.width <= 231. + 1e-6, "{b:?}");
        assert!(b.y >= 40. - 1e-6 && b.y + b.height <= 242. + 1e-6, "{b:?}");
    });
}

#[gpui::test]
fn box_dialog_adds_dividers_sheet_by_sheet_ready_to_cut(cx: &mut TestAppContext) {
    use lasercraft::generators::{BoxParams, Generator, Lid};
    let (view, cx) = open(cx, Studio::new());
    let type_into = |cx: &mut VisualTestContext, field: usize, text: &str| {
        click(cx, &format!("generator-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(text);
    };
    click(cx, "rail-9");
    click(cx, "applications-box");
    // A shoe-cleaner-sized open box with a divider each way: too big for
    // one bed, so Create adds the first sheet of parts.
    for (field, text) in [(0, "250"), (1, "150"), (2, "100"), (6, "1"), (7, "1")] {
        type_into(cx, field, text);
    }
    click(cx, "generator-lid-open");
    let params = BoxParams {
        width_mm: 250.,
        depth_mm: 150.,
        height_mm: 100.,
        lid: Lid::Open,
        width_dividers: 1,
        depth_dividers: 1,
        ..BoxParams::default()
    };
    let (first, sheets) = Generator::Box(params.clone()).parts((300., 300.)).unwrap();
    assert!(sheets > 1);
    click(cx, "generator-create");
    settle(cx, &view, "first sheet added", |studio| {
        studio.generator.is_none() && studio.document.shapes.len() == first.len()
    });
    let handle = view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            format!(
                "Box sheet 1 of {sheets} added, set to Cut. For the next one, add a sheet and \
                 open Box again"
            )
        );
        studio.handle.clone()
    });
    let document = handle.document();
    assert!(document.processing_settings.iter().all(|binding| {
        binding.active_operation == lasercraft::material_context::VectorOperation::Cut
    }));
    let names: Vec<_> = document
        .object_names
        .iter()
        .map(|n| n.name.as_str())
        .collect();
    assert!(
        names.contains(&first[0].name.as_str()) && names.contains(&"Box"),
        "{names:?}"
    );
    // Box opens again with the same box, on the next sheet.
    click(cx, "rail-9");
    click(cx, "applications-box");
    view.read_with(cx, |studio, _| {
        let dialog = studio.generator.as_ref().expect("dialog open");
        assert_eq!(
            dialog.generator,
            Generator::Box(BoxParams { sheet: 2, ..params })
        );
    });
    // Too many dividers for the width keep the dialog open with the reason.
    type_into(cx, 6, "40");
    click(cx, "generator-create");
    view.read_with(cx, |studio, _| {
        let error = studio.generator.as_ref().unwrap().error.clone().unwrap();
        assert!(error.contains("dividers leave compartments"), "{error}");
    });
}

#[gpui::test]
fn box_dialog_adds_sliding_hinged_and_hexagon_boxes(cx: &mut TestAppContext) {
    use lasercraft::generators::{BoxParams, Generator, HexagonParams, Lid};
    let (view, cx) = open(cx, Studio::new());
    let names = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            let names = studio.handle.document().object_names;
            names.into_iter().map(|n| n.name).collect::<Vec<_>>()
        })
    };
    let mut shapes = 0;
    for (menu, lid, generator, parts, lid_part) in [
        (
            "applications-box",
            "generator-lid-sliding",
            Generator::Box(BoxParams {
                lid: Lid::Sliding,
                ..BoxParams::default()
            }),
            6,
            "Lid",
        ),
        (
            "applications-box",
            "generator-lid-hinged",
            Generator::Box(BoxParams {
                lid: Lid::Hinged,
                ..BoxParams::default()
            }),
            8,
            "Lid side",
        ),
        (
            "applications-hexagon",
            "generator-lid-closed",
            Generator::Hexagon(HexagonParams::default()),
            8,
            "Side",
        ),
    ] {
        click(cx, "rail-9");
        click(cx, menu);
        click(cx, lid);
        view.read_with(cx, |studio, _| {
            assert_eq!(studio.generator.as_ref().unwrap().generator, generator);
        });
        click(cx, "generator-create");
        shapes += parts;
        settle(cx, &view, "box added", |studio| {
            studio.generator.is_none() && studio.document.shapes.len() == shapes
        });
        let title = generator.title();
        view.read_with(cx, |studio, _| {
            assert_eq!(
                studio.message,
                format!("{title} added, set to Cut; Undo removes it")
            );
            assert!(
                studio
                    .handle
                    .document()
                    .processing_settings
                    .iter()
                    .all(|b| {
                        b.active_operation == lasercraft::material_context::VectorOperation::Cut
                    })
            );
        });
        let names = names(cx);
        assert!(names.iter().any(|n| n == lid_part) && names.iter().any(|n| n == title));
    }
    // A hexagon box offers only a lid or an open top.
    click(cx, "rail-9");
    click(cx, "applications-hexagon");
    click(cx, "generator-lid-open");
    view.read_with(cx, |studio, _| {
        let generator = &studio.generator.as_ref().unwrap().generator;
        assert!(matches!(generator, Generator::Hexagon(p) if p.lid == Lid::Open));
    });
    assert!(cx.debug_bounds("generator-lid-sliding").is_none());
}

#[gpui::test]
fn joint_fit_test_adds_scored_labels_and_cut_pairs(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-9");
    click(cx, "applications-fit-test");
    view.read_with(cx, |studio, _| {
        let dialog = studio.generator.as_ref().expect("dialog open");
        assert_eq!(dialog.generator.title(), "Joint fit test");
    });
    // Three pairs from 0.1 mm in steps of 0.05 mm.
    for (field, text) in [(2, "0.1"), (4, "3")] {
        click(cx, &format!("generator-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(text);
    }
    click(cx, "generator-create");
    settle(cx, &view, "fit test added", |studio| {
        studio.generator.is_none() && studio.document.shapes.len() == 7
    });
    let handle = view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Joint fit test added: pieces set to Cut, labels to Score. Cut it in scrap and use \
             the kerf of the pair that fits snugly"
        );
        studio.handle.clone()
    });
    let document = handle.document();
    let name = |id: u64| {
        document
            .object_names
            .iter()
            .find(|n| n.target == lasercraft::model::GroupMember::Shape { id })
            .map(|n| n.name.clone())
            .unwrap()
    };
    let operations: Vec<_> = document
        .processing_settings
        .iter()
        .map(|b| (name(b.shape_id), b.active_operation))
        .collect();
    assert_eq!(operations.len(), 7);
    for (name, operation) in &operations {
        let label = name == "Kerf labels";
        assert_eq!(
            *operation,
            if label {
                VectorOperation::Score
            } else {
                VectorOperation::Cut
            },
            "{name}"
        );
    }
    assert!(
        operations.iter().any(|(name, _)| name == "Kerf 0.20 slots"),
        "{operations:?}"
    );
}

#[gpui::test]
fn trace_image_adds_a_selected_path_over_the_image(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    // A black ring on white.
    let ring = image::RgbaImage::from_fn(80, 60, |x, y| {
        let d = (f64::from(x) + 0.5 - 40.).hypot(f64::from(y) + 0.5 - 30.);
        image::Rgba(if (15.0..=29.0).contains(&d) {
            [0, 0, 0, 255]
        } else {
            [255; 4]
        })
    });
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-trace");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-ring.png", std::process::id()));
    ring.save(&file).unwrap();
    let reply = view.read_with(cx, |studio, _| {
        studio.handle.action(
            "import_bitmap_file",
            json!({"path": file, "width_mm": 40}),
            false,
        )
    });
    assert!(reply.ok, "{reply:?}");
    let reply = view.read_with(cx, |studio, _| {
        studio.handle.action(
            "select_targets",
            json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
            false,
        )
    });
    assert!(reply.ok, "{reply:?}");
    settle(cx, &view, "image selected", |studio| studio.trace_enabled());
    cx.update(|window, cx| {
        view.update(cx, |studio, cx| {
            studio.activate_editor_menu(
                super::EditorMenu::ArtworkContext,
                "trace-image",
                window,
                cx,
            )
        })
    });
    settle(cx, &view, "dialog open", |studio| {
        studio.trace_dialog.is_some()
    });
    moves_by_its_title(cx, &view, "trace-dialog");
    // The dialog is modal: editor shortcuts don't reach the image behind it,
    // and Escape closes the dialog without deselecting the image.
    cx.simulate_keystrokes("delete");
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    view.read_with(cx, |studio, _| {
        assert!(studio.trace_dialog.is_some());
        assert!(matches!(
            studio.document.shapes.as_slice(),
            [Shape::Bitmap { id: 1, .. }]
        ));
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    view.read_with(cx, |studio, _| {
        assert!(studio.trace_dialog.is_none());
        assert!(studio.trace_enabled(), "the image stays selected");
    });
    cx.update(|window, cx| {
        view.update(cx, |studio, cx| {
            studio.activate_editor_menu(
                super::EditorMenu::ArtworkContext,
                "trace-image",
                window,
                cx,
            )
        })
    });
    settle(cx, &view, "dialog reopened", |studio| {
        studio.trace_dialog.is_some()
    });
    click(cx, "trace-centerline");
    click(cx, "trace-threshold-up");
    view.read_with(cx, |studio, _| {
        let options = studio.trace_dialog.unwrap().options;
        assert_eq!(options.mode, lasercraft::trace::TraceMode::Centerline);
        assert_eq!(options.threshold, 144);
    });
    click(cx, "trace-confirm");
    settle(cx, &view, "traced", |studio| {
        studio.trace_dialog.is_none()
            && matches!(
                studio.document.shapes.as_slice(),
                [Shape::Bitmap { .. }, Shape::Outline { id: 2, .. }]
            )
            && studio.selection.observed.targets
                == [lasercraft::composition::SelectionTarget::Shape { id: 2 }]
    });
    // The dialog belongs to its project: switching projects closes it.
    let reply = view.read_with(cx, |studio, _| {
        studio.handle.action(
            "select_targets",
            json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
            false,
        )
    });
    assert!(reply.ok, "{reply:?}");
    settle(cx, &view, "image selected again", |studio| {
        studio.trace_enabled()
    });
    cx.update(|_, cx| view.update(cx, |studio, _| studio.open_trace_dialog()));
    assert!(view.read_with(cx, |studio, _| studio.trace_dialog.is_some()));
    let reply = view.read_with(cx, |studio, _| {
        studio.handle.action("new_project", json!({}), false)
    });
    assert!(reply.ok, "{reply:?}");
    settle(
        cx,
        &view,
        "dialog closed with the project change",
        |studio| studio.trace_dialog.is_none() && studio.document.shapes.is_empty(),
    );
    let _ = std::fs::remove_file(file);
}

#[gpui::test]
fn crop_image_and_clipping_masks_from_the_edit_menu(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let black = image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 0, 0, 255]));
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-crop");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-black.png", std::process::id()));
    black.save(&file).unwrap();
    let act = |cx: &mut VisualTestContext, name: &str, arguments: serde_json::Value| {
        let reply = view.read_with(cx, |studio, _| studio.handle.action(name, arguments, false));
        assert!(reply.ok, "{reply:?}");
    };
    let menu = |cx: &mut VisualTestContext, action: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(super::EditorMenu::ArtworkContext, action, window, cx)
            })
        })
    };
    let pixels = |studio: &Studio| match studio.document.shapes.first() {
        Some(Shape::Bitmap { asset, .. }) => (asset.info.pixel_width, asset.info.pixel_height),
        _ => (0, 0),
    };
    act(
        cx,
        "import_bitmap_file",
        json!({"path": file, "width_mm": 40}),
    );
    act(
        cx,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
    );
    settle(cx, &view, "image selected", |studio| studio.trace_enabled());
    menu(cx, "crop-image");
    settle(cx, &view, "crop panel open", |studio| {
        studio.crop_dialog.is_some()
    });
    // The fields take typing.
    click(cx, "crop-width");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("30");
    view.read_with(cx, |studio, cx| {
        assert_eq!(studio.crop_rect(cx).unwrap().width, 30);
    });
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("40");
    click(cx, "crop-panel");
    // The panel blocks editor shortcuts; the canvas outlines what is kept.
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    view.read_with(cx, |studio, cx| {
        assert_eq!(studio.document.shapes.len(), 1);
        let outline = studio.crop_preview(cx).expect("crop outline");
        assert!((outline.bounds.2 - 40.).abs() < 1e-9);
    });
    click(cx, "crop-ratio-1:1");
    view.read_with(cx, |studio, cx| {
        let outline = studio.crop_preview(cx).expect("crop outline");
        assert!((outline.bounds.2 - 20.).abs() < 1e-9 && (outline.bounds.3 - 20.).abs() < 1e-9);
    });
    click(cx, "crop-confirm");
    settle(cx, &view, "cropped", |studio| {
        studio.crop_dialog.is_none() && pixels(studio) == (20, 20)
    });

    // Make a clipping mask of a circle over the image, then release it.
    let (x, y, _, _) = view.read_with(cx, |studio, _| studio.document.shapes[0].bounds());
    act(
        cx,
        "add_ellipse",
        json!({"x": x, "y": y, "width": 20, "height": 20}),
    );
    act(
        cx,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":1},{"kind":"shape","id":2}],"change":"replace"}),
    );
    settle(cx, &view, "both selected", |studio| {
        studio.make_clip_mask_enabled()
    });
    menu(cx, "make-clipping-mask");
    settle(cx, &view, "mask made", |studio| {
        studio
            .document
            .clip_mask_of(1)
            .is_some_and(|clip| clip.mask == 2)
            && studio.release_clip_mask_enabled()
            && !studio.make_clip_mask_enabled()
    });
    // The Object tab changes the side it keeps, in one undo step each, and
    // releases it.
    let outside = |studio: &Studio| studio.document.clip_masks.first().map(|clip| clip.outside);
    assert_eq!(view.read_with(cx, |studio, _| outside(studio)), Some(false));
    click(cx, "mask-keep-outside");
    settle(cx, &view, "outside kept", |studio| {
        outside(studio) == Some(true)
    });
    click(cx, "mask-keep-inside");
    settle(cx, &view, "inside kept", |studio| {
        outside(studio) == Some(false)
    });
    click(cx, "mask-release");
    settle(cx, &view, "released from the tab", |studio| {
        studio.document.clip_masks.is_empty() && studio.make_clip_mask_enabled()
    });
    menu(cx, "make-outside-mask");
    settle(cx, &view, "inside masked", |studio| {
        outside(studio) == Some(true)
    });
    menu(cx, "release-clipping-mask");
    settle(cx, &view, "mask released", |studio| {
        studio.document.clip_masks.is_empty()
    });

    // The crop panel belongs to its project: switching projects closes it.
    act(
        cx,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
    );
    settle(cx, &view, "image selected again", |studio| {
        studio.trace_enabled()
    });
    menu(cx, "crop-image");
    assert!(view.read_with(cx, |studio, _| studio.crop_dialog.is_some()));
    act(cx, "new_project", json!({}));
    settle(
        cx,
        &view,
        "panel closed with the project change",
        |studio| studio.crop_dialog.is_none() && studio.document.shapes.is_empty(),
    );
    let _ = std::fs::remove_file(file);
}

/// Every window its title moves. One that opens over the drawing goes here,
/// with a call of `moves_by_its_title`.
const MOVING_WINDOWS: [&str; 37] = [
    "array-panel",
    "bed-photo-corners",
    "bed-photo-panel",
    "cheat-sheet",
    "close-project",
    "construction-panel",
    "crop-panel",
    "device-dialog",
    "device-firmware",
    "device-ip",
    "device-settings",
    "discard-changes",
    "export-panel",
    "foreign-project",
    "framing-review",
    "generator-panel",
    "ink-cap-question",
    "ink-test-window",
    "marking-window",
    "material-browser",
    "material-test-panel",
    "my-machine",
    "nesting-panel",
    "object-rename",
    "print-cut-panel",
    "process-tip",
    "processing-cancel",
    "recipe-form",
    "recovery-dialog",
    "rename-project",
    "sheet-dialog",
    "shortcuts-panel",
    "slots-panel",
    "templates-panel",
    "trace-dialog",
    "upload-review",
    "warp-panel",
];

/// Where the title row of the moving window `id` is; it spans the window.
fn window_title(cx: &mut VisualTestContext, id: &str) -> Bounds<Pixels> {
    cx.run_until_parked();
    cx.debug_bounds(Box::leak(format!("{id}-title").into_boxed_str()))
        .unwrap_or_else(|| panic!("{id} is not open, or has no title"))
}

/// Drags the open window `id` by its title and back. It follows the pointer,
/// the keyboard stays where it was and the design is not touched.
fn moves_by_its_title(cx: &mut VisualTestContext, view: &Entity<Studio>, id: &str) {
    let state = |cx: &mut VisualTestContext| {
        let focus = cx.update(|window, cx| window.focused(cx));
        let studio = view.read_with(cx, |studio, _| {
            (
                studio.handle.document(),
                studio.selection.observed.targets.clone(),
                (studio.pan_x, studio.pan_y, studio.zoom),
                studio.scene,
            )
        });
        (focus, studio)
    };
    let (usual, before) = (window_title(cx, id), state(cx));
    let grip = usual.origin + point(px(12.), usual.size.height / 2.);
    let by = point(px(31.), px(23.));
    drag(cx, grip, grip + by);
    let moved = window_title(cx, id);
    assert_eq!(moved.origin, usual.origin + by, "{id}");
    assert_eq!(moved.size, usual.size, "{id}");
    drag(cx, grip + by, grip);
    assert_eq!(window_title(cx, id), usual, "{id}");
    assert_eq!(state(cx), before, "{id}");
}

/// A window made to move without a test, or a dimmed backdrop whose window
/// does not move, shows here.
#[test]
fn every_moving_window_is_tested() {
    fn sources(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|kind| kind == "rs") {
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let mut files = Vec::new();
    sources(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut made = std::collections::BTreeSet::new();
    for (name, text) in &files {
        if matches!(name.as_str(), "moving_window_ui.rs" | "ui_tests.rs") {
            continue;
        }
        for rest in text.split("MovingWindow::new(\"").skip(1) {
            made.insert(rest.split('"').next().unwrap());
        }
        for backdrop in ["bg(rgba(0x111827", "bg(rgba(0x1a1a1e", "bg(rgba(0x000000"] {
            assert!(
                !text.contains(backdrop) || text.contains("MovingWindow::"),
                "the window of {name} stays fixed"
            );
        }
    }
    assert_eq!(made.into_iter().collect::<Vec<_>>(), MOVING_WINDOWS);
    let tests: String = include_str!("ui_tests.rs").split_whitespace().collect();
    for id in MOVING_WINDOWS {
        assert!(
            tests.contains(&format!("moves_by_its_title(cx,&view,\"{id}\")"))
                || tests.contains(&format!("show(cx,\"{id}\"")),
            "{id} is not moved by any test"
        );
    }
}

/// The windows that open without a machine or a job; those that need one are
/// moved in the tests of their own journeys.
#[gpui::test]
fn windows_over_the_drawing_move_by_their_title(cx: &mut TestAppContext) {
    use super::{array_ui::ArrayKind, ink_ui::InkTestStep};
    type Open = fn(&mut Studio, &mut gpui::Window, &mut gpui::Context<Studio>);
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    settle(cx, &view, "rectangle selected", |studio| {
        studio.selection.observed.targets.len() == 1 && studio.metadata.dirty
    });
    let show = |cx: &mut VisualTestContext, id: &str, open: Open, close: Open| {
        view.update_in(cx, |studio, window, cx| {
            open(studio, window, cx);
            cx.notify();
        });
        moves_by_its_title(cx, &view, id);
        // Also in view in the smallest window, before it is moved.
        resize(cx, 800., 560.);
        let title = window_title(cx, id);
        assert!(
            title.top() >= px(0.) && title.left() >= px(0.),
            "{id} {title:?}"
        );
        resize(cx, 1100., 740.);
        view.update_in(cx, |studio, window, cx| {
            close(studio, window, cx);
            cx.notify();
        });
        cx.run_until_parked();
        let title: &'static str = Box::leak(format!("{id}-title").into_boxed_str());
        assert!(cx.debug_bounds(title).is_none(), "{id} is still open");
    };
    // Over the canvas.
    show(
        cx,
        "slots-panel",
        |s, w, cx| s.open_slots_dialog(w, cx),
        |s, _, _| s.slots_dialog = None,
    );
    show(
        cx,
        "warp-panel",
        |s, w, cx| s.open_warp_panel(w, cx),
        |s, _, _| s.shape_warp = None,
    );
    show(
        cx,
        "array-panel",
        |s, w, cx| s.open_array_dialog(ArrayKind::Grid, w, cx),
        |s, _, _| s.array_dialog = None,
    );
    show(
        cx,
        "export-panel",
        |s, w, cx| s.open_export_dialog(w, cx),
        |s, _, _| s.export_dialog = None,
    );
    show(
        cx,
        "print-cut-panel",
        |s, _, _| s.open_print_cut(),
        |s, _, _| s.print_cut = None,
    );
    show(
        cx,
        "construction-panel",
        |s, w, cx| s.toggle_construction_panel(w, cx),
        |s, _, _| s.construction_panel = None,
    );
    // Over the whole window.
    show(
        cx,
        "templates-panel",
        |s, w, cx| s.open_templates(w, cx),
        |s, _, _| s.templates_open = false,
    );
    show(
        cx,
        "generator-panel",
        |s, w, cx| {
            s.open_generator(
                lasercraft::generators::Generator::Box(Default::default()),
                w,
                cx,
            )
        },
        |s, _, _| s.generator = None,
    );
    show(
        cx,
        "material-test-panel",
        |s, w, cx| s.open_material_test(false, w, cx),
        |s, _, _| s.material_test = None,
    );
    show(
        cx,
        "nesting-panel",
        |s, w, cx| s.open_nesting(w, cx),
        |s, _, _| s.nesting = None,
    );
    show(
        cx,
        "shortcuts-panel",
        |s, w, cx| s.open_shortcuts(w, cx),
        |s, _, _| s.shortcuts_panel = None,
    );
    show(
        cx,
        "cheat-sheet",
        |s, _, _| s.cheat_sheet_open = true,
        |s, _, _| s.cheat_sheet_open = false,
    );
    show(
        cx,
        "recipe-form",
        |s, w, cx| s.open_recipe_form(None, w, cx),
        |s, _, _| s.recipe_form = None,
    );
    show(
        cx,
        "material-browser",
        |s, _, cx| s.open_materials(cx),
        |s, _, _| s.material.close(),
    );
    show(
        cx,
        "my-machine",
        |s, w, cx| s.open_my_machine(w, cx),
        |s, _, _| s.my_machine = None,
    );
    show(
        cx,
        "ink-test-window",
        |s, _, _| s.ink_test = Some(InkTestStep::Missing),
        |s, _, _| s.ink_test = None,
    );
    show(
        cx,
        "rename-project",
        |s, w, cx| s.start_rename(w, cx),
        |s, w, cx| s.cancel_rename(w, cx),
    );
    show(
        cx,
        "close-project",
        |s, _, _| s.close_project_prompt = true,
        |s, _, _| s.close_project_prompt = false,
    );
    show(
        cx,
        "discard-changes",
        |s, _, _| {
            s.pending_replacement = Some(super::PendingReplacement {
                action: super::FileAction::New,
                path: None,
                guard: s.guard(),
            })
        },
        |s, _, _| s.pending_replacement = None,
    );
    show(
        cx,
        "process-tip",
        |s, _, _| s.process_tip_open = Some((String::new(), 0)),
        |s, _, _| s.process_tip_open = None,
    );
    show(
        cx,
        "marking-window",
        |s, _, _| s.open_marking(),
        |s, _, cx| s.close_marking(cx),
    );
    show(
        cx,
        "device-dialog",
        |s, w, cx| s.open_devices(w, cx),
        |s, w, cx| s.close_devices(w, cx),
    );
    show(
        cx,
        "device-ip",
        |s, w, cx| s.open_ip_connection_to("".into(), w, cx),
        |s, w, cx| s.close_devices(w, cx),
    );
    show(
        cx,
        "upload-review",
        |s, _, _| s.open_upload_review(),
        |s, _, _| s.scene = Scene::Editor,
    );
    show(
        cx,
        "framing-review",
        |s, _, _| s.scene = Scene::Framing,
        |s, _, _| s.scene = Scene::Editor,
    );

    // From a menu: the name of a sheet, then of an object.
    let menu = |cx: &mut VisualTestContext, on: &str, item: &str| {
        let at = center(cx, on);
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        click(cx, item);
    };
    menu(cx, "sheet-tab-0", "sheet-menu-rename");
    settle(cx, &view, "sheet name open", |studio| {
        studio.sheets.input.is_some()
    });
    moves_by_its_title(cx, &view, "sheet-dialog");
    press(cx, "escape");
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let row = format!(
        "object-name-{:?}",
        lasercraft::composition::SelectionTarget::Shape { id }
    );
    menu(cx, &row, "object-menu-0");
    moves_by_its_title(cx, &view, "object-rename");
}

/// The Crop window moves out of the way while the crop goes on. Nothing under
/// it is drawn, selected or moved, and its title can't be lost.
#[gpui::test]
fn the_crop_window_moves_by_its_title(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-crop");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-moved.png", std::process::id()));
    image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 0, 0, 255]))
        .save(&file)
        .unwrap();
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(
        &handle,
        "import_bitmap_file",
        json!({"path": file, "width_mm": 40}),
    );
    std::fs::remove_file(&file).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
    );
    settle(cx, &view, "image selected", |studio| studio.trace_enabled());
    let open_crop = |cx: &mut VisualTestContext| {
        view.update_in(cx, |studio, window, cx| {
            studio.open_crop_dialog(window, cx);
            cx.notify();
        });
        window_title(cx, "crop-panel")
    };
    let usual = open_crop(cx);
    // A press that does not move the pointer changes nothing.
    cx.simulate_click(usual.center(), Modifiers::none());
    assert_eq!(window_title(cx, "crop-panel"), usual);
    moves_by_its_title(cx, &view, "crop-panel");

    // The field being typed in keeps its text and the keyboard.
    click(cx, "crop-width");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("3");
    let by = point(px(90.), px(70.));
    press_and_move(cx, usual.center(), usual.center() + by, Modifiers::none());
    assert_eq!(window_title(cx, "crop-panel").origin, usual.origin + by);
    cx.simulate_mouse_up(usual.center() + by, MouseButton::Left, Modifiers::none());
    cx.simulate_input("0");
    let width = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, cx| studio.crop_rect(cx).unwrap().width)
    };
    assert_eq!(width(cx), 30);
    // Released: the pointer no longer takes the window along.
    cx.simulate_mouse_move(usual.center(), None, Modifiers::none());
    assert_eq!(window_title(cx, "crop-panel").origin, usual.origin + by);

    // Past each edge, in windows of two sizes, the title can be taken again.
    let reachable = |cx: &mut VisualTestContext| {
        let (title, canvas) = (window_title(cx, "crop-panel"), bounds(cx, "canvas-area"));
        let shown = title.intersect(&canvas);
        assert!(shown.size.width >= px(150.), "{title:?} in {canvas:?}");
        assert_eq!(
            shown.size.height, title.size.height,
            "{title:?} in {canvas:?}"
        );
        shown
    };
    let document = handle.document();
    for to in [
        point(px(-900.), px(0.)),
        point(px(3000.), px(0.)),
        point(px(0.), px(-900.)),
        point(px(0.), px(3000.)),
        point(px(3000.), px(3000.)),
    ] {
        let at = reachable(cx).center();
        drag(cx, at, at + to);
        reachable(cx);
    }
    let corner = window_title(cx, "crop-panel");
    resize(cx, 800., 560.);
    let at = reachable(cx).center();
    resize(cx, 1100., 740.);
    assert_eq!(window_title(cx, "crop-panel"), corner);
    resize(cx, 800., 560.);
    let (small, back) = (window_title(cx, "crop-panel"), point(px(40.), px(60.)));
    drag(cx, at, at - back);
    assert_eq!(window_title(cx, "crop-panel").origin, small.origin - back);
    reachable(cx);
    resize(cx, 1100., 740.);
    assert_eq!(handle.document(), document);

    // Opened again, it is back; the crop is the one asked for.
    press(cx, "escape");
    assert!(cx.debug_bounds("crop-panel").is_none());
    assert_eq!(open_crop(cx), usual);
    drag(cx, usual.center(), usual.center() + by);
    click(cx, "crop-width");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("30");
    click(cx, "crop-confirm");
    settle(cx, &view, "cropped", |studio| {
        studio.crop_dialog.is_none()
            && matches!(&studio.document.shapes[0], Shape::Bitmap { asset, .. }
                if (asset.info.pixel_width, asset.info.pixel_height) == (30, 20))
    });
}

/// The marking window uncovers Move head, keeps its place when its content
/// changes and goes on blocking what is behind it.
#[gpui::test]
fn the_marking_window_moves_off_move_head_and_still_blocks(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    resize(cx, 1280., 800.);
    let tab = center(cx, "panel-tab-layer");
    let arrow = center(cx, "jog-left");
    let bed = bed_point(cx, &view, (40., 140.));
    view.update(cx, |studio, cx| {
        studio.open_marking();
        cx.notify();
    });
    let usual = window_title(cx, "marking-window");
    let covers = |title: Bounds<Pixels>| title.left() < arrow.x && arrow.x < title.right();
    // The widest it gets, as while marking.
    view.update(cx, |studio, cx| {
        studio.marking.modal = super::MarkingModal::Capture;
        cx.notify();
    });
    let wide = window_title(cx, "marking-window");
    assert!(covers(wide));
    let held = wide.right() - px(150.);
    drag(
        cx,
        point(held, wide.center().y),
        point(held - px(400.), wide.center().y + px(10.)),
    );
    let moved = window_title(cx, "marking-window");
    assert!(!covers(moved), "{moved:?} still over {arrow:?}");
    view.update(cx, |studio, cx| {
        studio.marking.open_picker();
        cx.notify();
    });
    let picker = window_title(cx, "marking-window");
    assert_eq!(picker.origin, usual.origin + (moved.origin - wide.origin));

    // Behind it nothing answers, where it was or beside it.
    let state = |studio: &Studio| {
        (
            studio.handle.document(),
            studio.selection.observed.targets.clone(),
            studio.drawing.tool,
        )
    };
    let before = view.read_with(cx, |studio, _| state(studio));
    let message = view.read_with(cx, |studio, _| studio.message.text.clone());
    for at in [bed, tab, point(px(1100.), px(600.))] {
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }
    view.read_with(cx, |studio, _| assert_eq!(studio.message.text, message));
    // The arrows alone answer, here with why they can't move the head.
    cx.simulate_click(arrow, Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message.text, "Connect the device first");
    });
    cx.simulate_keystrokes("delete");
    view.read_with(cx, |studio, _| {
        assert_eq!(state(studio), before);
        assert!(studio.marking.modal == super::MarkingModal::Picker);
    });
    // The close button is a button: pulling on it does not move the window.
    let close = point(picker.right() - px(36.), picker.center().y);
    press_and_move(cx, close, close + point(px(0.), px(60.)), Modifiers::none());
    assert_eq!(window_title(cx, "marking-window"), picker);
    cx.simulate_mouse_up(close, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("marking-window-title").is_none());
}

/// Marking is paused from its window, the head moves with the arrows beside
/// it, and marking goes on with the point already marked.
#[gpui::test]
fn the_arrows_move_the_head_while_marking_is_paused(cx: &mut TestAppContext) {
    let (simulator, owner, output) = connected_simulator(HarnessOptions {
        studio_events: true,
    });
    let x = || {
        simulator.operator(json!({"action":"query"})).unwrap()["state"]["position_mm"]["X"]
            .as_f64()
            .unwrap()
    };
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    resize(cx, 1280., 800.);
    settle(cx, &view, "free", |studio| {
        studio.head_move_blocker().is_none()
    });
    view.update(cx, |studio, cx| studio.open_mark_area(cx));
    settle(cx, &view, "guide", |studio| studio.marking.can_start());
    view.update(cx, |studio, cx| studio.marking_control("start", cx));
    let collecting = |studio: &Studio| {
        studio.marking.can_pause()
            && studio
                .marking
                .draft
                .as_ref()
                .is_some_and(|draft| draft.phase == "collecting")
    };
    settle(cx, &view, "collecting", collecting);
    simulator
        .operator(json!({"action":"vendor_mark_point","reported_x":10.,"reported_y":10.}))
        .unwrap();
    let points = |studio: &Studio| studio.marking.draft.as_ref().map(|d| d.temporary.len());
    settle(cx, &view, "point", |studio| points(studio) == Some(1));
    // The machine waits for a point: no move, and the reason is given.
    let reason = "The machine is waiting for a point. Choose Pause and move the head in the marking window first.";
    let start = x();
    view.update(cx, |studio, cx| {
        assert_eq!(studio.head_move_blocker(), Some(reason));
        studio.begin_head_action(super::HeadAction::Jog(10., 0.), cx);
        assert!(!studio.jog_running());
        assert_eq!(studio.message.text, reason);
    });

    // Every button of the widest window fits the smallest usual size.
    resize(cx, 800., 560.);
    for name in ["marking-pause", "marking-cancel", "marking-done"] {
        let at = piece_bounds(cx, name);
        assert!(
            at.right() <= px(800.) && at.bottom() <= px(560.),
            "{name}: {at:?}"
        );
    }
    resize(cx, 1280., 800.);
    piece_click(cx, "marking-pause");
    settle(cx, &view, "paused", |studio| {
        studio.marking.paused() && studio.head_move_blocker().is_none()
    });
    for (width, height) in [(800., 560.), (1280., 800.)] {
        resize(cx, width, height);
        let (window, arrows) = (
            piece_bounds(cx, "marking-paused"),
            piece_bounds(cx, "jog-right"),
        );
        assert!(window.right() < arrows.left(), "{window:?} over {arrows:?}");
    }
    let bed = piece_bounds(cx, "jog-right").center() - point(px(500.), px(300.));
    let before = view.read_with(cx, |studio, _| studio.handle.document());
    cx.simulate_click(bed, Modifiers::none());
    cx.simulate_keystrokes("delete");
    assert!(view.read_with(cx, |studio, _| {
        studio.handle.document() == before && studio.marking.paused()
    }));
    piece_click(cx, "jog-step-10");
    piece_click(cx, "jog-right");
    settle(cx, &view, "moved", |studio| {
        !studio.jog_running() && (x() - start - 10.).abs() < 0.01
    });
    // Tab goes round the arrows and the window, and nowhere else.
    for _ in 0..30 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let studio = view.read(cx);
            assert!(
                studio.head_section_focused(window, cx)
                    || studio
                        .marking_modal_focus()
                        .iter()
                        .any(|target| target.is_focused(window))
            );
        });
    }
    piece_click(cx, "marking-resume");
    settle(cx, &view, "collecting again", collecting);
    assert_eq!(view.read_with(cx, |studio, _| points(studio)), Some(1));

    // Cancelled from the pause, after a confirmation.
    piece_click(cx, "marking-pause");
    settle(cx, &view, "paused again", |studio| {
        studio.marking.paused() && studio.marking.pending.is_none()
    });
    piece_click(cx, "marking-cancel");
    piece_click(cx, "marking-discard-confirm");
    settle(cx, &view, "closed", |studio| {
        studio.marking.modal == super::MarkingModal::Closed && studio.marking.draft.is_none()
    });
    assert!(simulator.operator(json!({"action":"query"})).unwrap()["state"]["marking"].is_null());
    drop(view);
    drop(simulator);
    let _ = std::fs::remove_dir_all(output);
}

#[gpui::test]
fn rebinding_duplicate_in_the_shortcuts_panel_moves_the_key(cx: &mut TestAppContext) {
    use lasercraft::keymap::{Action, Chord};
    let path = std::env::temp_dir().join(format!(
        "lc-ui-shortcuts-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let owner = lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    draw_rectangle(cx, &view);
    let shapes = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.document.shapes.len());
    let duplicate_keys =
        |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.keymap.keys(Action::Duplicate));
    let open_panel = |cx: &mut VisualTestContext| {
        click(cx, "application-settings");
        click(cx, "editor-menu-shortcuts");
    };
    // Select the rectangle with the canvas focused, then press `keys`.
    let press_on_rectangle = |cx: &mut VisualTestContext, keys: &str| {
        let at = bed_point(cx, &view, (40., 40.));
        cx.simulate_click(at, Modifiers::none());
        settle(cx, &view, "rectangle selected", |s| {
            !s.selection.observed.targets.is_empty()
        });
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    };

    // Escape cancels a capture and leaves the panel open.
    open_panel(cx);
    scroll_into_view(cx, "shortcuts-list", "shortcut-keys-edit.duplicate");
    click(cx, "shortcut-keys-edit.duplicate");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| {
        s.shortcuts_panel.is_some() && !s.shortcuts_capturing()
    }));
    // A taken chord is refused inline and nothing changes.
    click(cx, "shortcut-keys-edit.duplicate");
    cx.simulate_keystrokes("secondary-g");
    bounds(cx, "shortcut-conflict");
    assert!(
        view.read_with(cx, |s, _| s.shortcuts_panel.is_some())
            && duplicate_keys(cx) == [Chord::parse("ctrl-d").unwrap()]
    );
    click(cx, "shortcut-keys-edit.duplicate");
    cx.simulate_keystrokes("secondary-j");
    settle(cx, &view, "Duplicate rebound", |s| {
        s.keymap.keys(Action::Duplicate) == [Chord::parse("ctrl-j").unwrap()]
    });
    click(cx, "shortcuts-close");

    press_on_rectangle(cx, "secondary-d");
    settle(cx, &view, "ctrl-d ignored", |s| {
        s.document.shapes.len() == 1
    });
    press_on_rectangle(cx, "secondary-j");
    settle(cx, &view, "ctrl-j duplicates", |s| {
        s.document.shapes.len() == 2
    });

    // Reset puts Ctrl+D back and frees Ctrl+J, also after a restart.
    open_panel(cx);
    scroll_into_view(cx, "shortcuts-list", "shortcut-reset-edit.duplicate");
    click(cx, "shortcut-reset-edit.duplicate");
    settle(cx, &view, "Duplicate reset", |s| {
        s.keymap.overrides().is_empty()
    });
    // Escape closes the panel.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.shortcuts_panel.is_none()));
    press_on_rectangle(cx, "secondary-j");
    press_on_rectangle(cx, "secondary-d");
    settle(cx, &view, "ctrl-d duplicates again", |s| {
        s.document.shapes.len() == 3
    });
    assert_eq!(shapes(cx), 3);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("keymap.json"));
}

#[gpui::test]
fn the_shortcut_editor_searches_finds_by_key_and_follows_the_keymap_file(cx: &mut TestAppContext) {
    use lasercraft::keymap::{Action, Chord};
    let path = std::env::temp_dir().join(format!(
        "lc-ui-keymap-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let keymap = path.with_extension("keymap.json");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&keymap);
    let owner = lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    cx.simulate_keystrokes("secondary-k secondary-s");
    cx.run_until_parked();
    bounds(cx, "shortcuts-keymap-file");

    // Find by key: press Ctrl+G and only Group is listed; Escape clears it.
    click(cx, "shortcuts-find-key");
    cx.simulate_keystrokes("secondary-g");
    cx.run_until_parked();
    bounds(cx, "shortcut-keys-object.group");
    assert!(cx.debug_bounds("shortcut-keys-edit.duplicate").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.shortcuts_panel.is_some()));

    // The search field has focus: typing filters by name.
    cx.simulate_input("duplicate");
    cx.run_until_parked();
    bounds(cx, "shortcut-keys-edit.duplicate");
    assert!(cx.debug_bounds("shortcut-keys-object.group").is_none());

    // A hand edit to keymap.json applies without a restart.
    cx.executor().advance_clock(Duration::from_millis(1100));
    cx.run_until_parked();
    std::fs::write(&keymap, r#"{"edit.duplicate": ["ctrl-shift-j"]}"#).unwrap();
    settle(cx, &view, "keymap.json applied", |s| {
        s.keymap.keys(Action::Duplicate) == [Chord::parse("ctrl-shift-j").unwrap()]
    });
    // A clashing edit is refused with a message and changes nothing.
    std::fs::write(&keymap, r#"{"edit.duplicate": ["ctrl-g"]}"#).unwrap();
    settle(cx, &view, "clash reported", |s| {
        s.message.starts_with("keymap.json not applied")
    });
    assert_eq!(
        view.read_with(cx, |s, _| s.keymap.keys(Action::Duplicate)),
        [Chord::parse("ctrl-shift-j").unwrap()]
    );
    // Escape closes the panel from the search field.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.shortcuts_panel.is_none()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&keymap);
}

#[gpui::test]
fn panels_toggle_tab_split_float_resize_and_come_back_after_a_restart(cx: &mut TestAppContext) {
    use lasercraft::panels::{Dock, Panel, PanelLayout};
    let path = std::env::temp_dir().join(format!(
        "lc-ui-panels-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let owner = lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    cx.simulate_resize(size(px(1400.), px(860.)));
    cx.run_until_parked();
    let dock_of =
        |cx: &mut VisualTestContext, panel| view.read_with(cx, |s, _| s.panels.dock_of(panel));
    // Default: Objects above History on the left, the row of tabs on the right.
    assert!(bounds(cx, "objects-panel").origin.x < inspector(cx).unwrap().origin.x);
    assert!(bounds(cx, "panel-tab-objects").origin.y < bounds(cx, "panel-tab-history").origin.y);

    // Ctrl+Alt+B brings Object to the front; Ctrl+B closes Objects, and the
    // canvas gets the room.
    click(cx, "activity-run");
    assert!(inspector(cx).is_none());
    cx.simulate_keystrokes("secondary-alt-b");
    cx.run_until_parked();
    inspector(cx).unwrap();
    click(cx, "activity-history");
    let before = bounds(cx, "canvas-area").size.width;
    cx.simulate_keystrokes("secondary-b");
    cx.run_until_parked();
    assert!(cx.debug_bounds("objects-panel").is_none());
    assert!(cx.debug_bounds("dock-left").is_none());
    assert!(bounds(cx, "canvas-area").size.width > before);
    click(cx, "activity-history");
    click(cx, "activity-objects");
    bounds(cx, "objects-panel");

    // Dragging History's tab onto Object's tab bar tabs them together.
    let from = center(cx, "panel-tab-history");
    let to = center(cx, "panel-tab-object");
    panel_drag(cx, from, to);
    assert_eq!(dock_of(cx, Panel::History), Some(Dock::Right));
    assert!(inspector(cx).is_none());
    click(cx, "panel-tab-object");
    inspector(cx).unwrap();

    // Dropped on the empty bottom dock's zone, Objects docks at the bottom.
    let area = bounds(cx, "canvas-area");
    let from = center(cx, "panel-tab-objects");
    let to = point(area.center().x, area.bottom() - px(20.));
    panel_drag(cx, from, to);
    assert_eq!(dock_of(cx, Panel::Objects), Some(Dock::Bottom));
    assert!(cx.debug_bounds("dock-left").is_none());
    assert!(bounds(cx, "dock-bottom").origin.y > area.center().y);

    // Dropped on the canvas, it floats where it was let go; its corner
    // resizes it.
    let area = bounds(cx, "canvas-area");
    let from = center(cx, "panel-tab-objects");
    let to = area.center();
    panel_drag(cx, from, to);
    assert_eq!(dock_of(cx, Panel::Objects), None);
    let card = bounds(cx, "float-objects");
    assert!(card.contains(&to));
    let corner = center(cx, "float-resize-objects");
    panel_drag(cx, corner, corner + point(px(100.), px(40.)));
    let grown = bounds(cx, "float-objects");
    assert!((grown.size.width - card.size.width - px(100.)).abs() < px(2.));
    // Dragged by its title, it keeps the point it was held by.
    let title = center(cx, "panel-tab-objects");
    panel_drag(cx, title, title - point(px(80.), px(60.)));
    let moved = bounds(cx, "float-objects");
    assert!(
        (grown.left() - moved.left() - px(80.)).abs() < px(6.),
        "{grown:?} {moved:?}"
    );
    assert!(
        (grown.top() - moved.top() - px(60.)).abs() < px(6.),
        "{grown:?} {moved:?}"
    );

    // Dragging the right dock's edge widens it.
    let edge = center(cx, "dock-edge-right");
    let width = bounds(cx, "dock-right").size.width;
    panel_drag(cx, edge, edge - point(px(60.), px(0.)));
    assert!((bounds(cx, "dock-right").size.width - width - px(60.)).abs() < px(2.));
    // A window too small for the docks shrinks them, never the canvas below
    // its minimum.
    cx.simulate_resize(size(px(700.), px(600.)));
    cx.run_until_parked();
    assert!(bounds(cx, "canvas-area").size.width >= px(239.));
    cx.simulate_resize(size(px(1400.), px(860.)));
    cx.run_until_parked();
    settle(cx, &view, "layout saved", |s| {
        !s.preference_busy && s.panel_saves.is_empty()
    });

    // A restart keeps the layout; Reset layout puts the default back.
    let saved = view.read_with(cx, |s, _| s.panels.clone());
    let restarted = lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    assert_eq!(restarted.client().editor().preferences.panel_layout, saved);
    drop(restarted);
    view.update_in(cx, |s, window, cx| {
        s.perform_action(lasercraft::keymap::Action::ResetLayout, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |s, _| s.panels.clone()),
        PanelLayout::default()
    );
    assert!(bounds(cx, "objects-panel").origin.x < inspector(cx).unwrap().origin.x);
    let _ = std::fs::remove_file(&path);
}

/// Design and Run each keep their panels, whichever way they are switched,
/// and a switch in the middle of a job changes neither it nor the project.
#[gpui::test]
fn the_design_and_run_workspaces_keep_their_own_panels(cx: &mut TestAppContext) {
    use lasercraft::panels::{Panel, Workspace};
    let path = std::env::temp_dir().join(format!(
        "lc-ui-workspaces-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let owner = lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    let handle = view.read_with(cx, |s, _| s.handle.clone());
    handle.add_rectangle(20., 20., 30., 30.).unwrap();
    settle(cx, &view, "drawn", |s| s.document.shapes.len() == 1);
    let status = lasercraft::transport::upload_session::ProcessingSnapshot {
        attempt_id: 7,
        connection_epoch: 9,
        state: "working".into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: None,
        command: None,
        error: None,
        simulated: true,
        elapsed: None,
        mat_unchecked: false,
    };
    let before = (handle.document(), handle.metadata());

    // Run shows the machine, framing, preview and the job, and nothing to
    // design with.
    click(cx, "activity-history");
    click(cx, "workspace-run");
    let panel = bounds(cx, "run-panel");
    for id in ["run-progress", "process"] {
        assert!(panel.contains(&bounds(cx, id).center()), "{id}");
    }
    assert!(cx.debug_bounds("objects-panel").is_none());
    assert!(inspector(cx).is_none());
    view.update(cx, |s, cx| {
        s.processing_status = Some(status.clone());
        cx.notify();
    });

    // The shortcuts switch too. Several switches at once are saved in order.
    view.update(cx, |s, _| s.hover_hint = Some("left over"));
    cx.simulate_keystrokes("secondary-alt-1");
    assert!(view.read_with(cx, |s, _| s.hover_hint.is_none()));
    cx.simulate_keystrokes("secondary-alt-2");
    cx.simulate_keystrokes("secondary-alt-1");
    settle(cx, &view, "design again", |s| {
        s.workspace == Workspace::Design && s.panel_saves.is_empty() && !s.preference_busy
    });
    view.read_with(cx, |s, _| {
        assert!(!s.panels.is_open(Panel::History), "closed as it was left");
        assert!(s.panels.is_visible(Panel::Objects));
        assert_eq!(s.processing_status, Some(status.clone()));
        let saved = s.handle.editor().preferences.clone();
        assert_eq!(
            (saved.workspace, saved.panel_layout),
            (s.workspace, s.panels.clone())
        );
        assert_eq!(saved.other_layout, s.other_panels);
    });
    assert_eq!((handle.document(), handle.metadata()), before);

    // A switch from outside the window shows as well.
    action(&handle, "set_workspace", json!({"workspace": "run"}));
    settle(cx, &view, "run from the command", |s| {
        s.workspace == Workspace::Run
    });
    cx.run_until_parked();
    bounds(cx, "run-panel");
    // Machine beside it does not show the machine's fields twice.
    view.update(cx, |s, cx| {
        s.set_panel_open(Panel::Machine, true, cx);
        s.drop_panel(
            Panel::Run,
            lasercraft::panels::Target::Split {
                dock: lasercraft::panels::Dock::Left,
                index: 0,
            },
            cx,
        );
        cx.notify();
    });
    cx.run_until_parked();
    bounds(cx, "run-panel");
    bounds(cx, "machine-in-run");
    let _ = std::fs::remove_file(&path);
}

#[gpui::test]
fn measures_between_snapped_points_without_editing(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    view.update(cx, |studio, _| {
        studio.handle.add_rectangle(40., 40., 20., 20.).unwrap();
        studio.refresh();
    });
    let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
    // Tool keys act while the canvas has focus.
    let empty = bed_point(cx, &view, (150., 150.));
    cx.simulate_click(empty, Modifiers::none());
    cx.simulate_keystrokes("m");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.drawing.tool),
        Tool::Measure
    );
    // B lands within the snap radius of the rectangle's top-left corner.
    let from = bed_point(cx, &view, (10., 20.));
    let to = bed_point(cx, &view, (40.3, 40.2));
    drag(cx, from, to);
    view.read_with(cx, |studio, _| {
        let m = studio.measurement.expect("measured");
        assert!(!m.following);
        assert_eq!((m.to.x, m.to.y), (40., 40.));
        assert_eq!(
            m.label(studio.display_units),
            "36.06 mm  ΔX 30  ΔY 20  -33.7°"
        );
    });
    bounds(cx, "measure-label");
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |studio, _| {
        assert!(studio.measurement.is_none());
        assert_eq!(studio.drawing.tool, Tool::Measure);
        assert_eq!(studio.metadata.revision, revision);
        assert_eq!(studio.document.shapes.len(), 1);
    });
    assert!(cx.debug_bounds("measure-label").is_none());
    // Switching tools also clears a measurement.
    click(cx, "rail-12");
    drag(cx, from, to);
    assert!(view.read_with(cx, |studio, _| studio.measurement.is_some()));
    click(cx, "rail-0");
    view.read_with(cx, |studio, _| {
        assert!(studio.measurement.is_none());
        assert_eq!(studio.drawing.tool, Tool::Select);
    });
}
#[gpui::test]
fn combine_menu_and_shortcuts_join_the_selected_shapes(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    handle.add_rectangle(63.93, 81.55, 50.831, 50.831).unwrap();
    handle.add_rectangle(91.04, 108.66, 50.831, 50.831).unwrap();
    settle(cx, &view, "two squares", |studio| {
        studio.document.shapes.len() == 2
    });
    let select_both = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("secondary-a");
        settle(cx, &view, "both selected", |studio| {
            studio.combine_enabled()
        });
    };
    let outline = |segments: usize| {
        move |studio: &Studio| {
            matches!(
                studio.document.shapes.as_slice(),
                [Shape::Outline { outline, .. }] if outline.contours[0].segments.len() == segments
            )
        }
    };
    select_both(cx);
    click(cx, "object-Combine");
    click(cx, "editor-menu-combine-union");
    settle(cx, &view, "united", outline(8));
    assert!(
        cx.debug_bounds("object-Combine").is_none(),
        "one shape left"
    );
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "undone", |studio| {
        studio.document.shapes.len() == 2
    });
    select_both(cx);
    cx.simulate_keystrokes("shift-alt-s");
    settle(cx, &view, "subtracted", outline(6));
}
#[gpui::test]
fn trim_tool_highlights_and_removes_the_piece_between_crossings(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    handle.add_rectangle(60., 60., 40., 40.).unwrap();
    let at = |x, y| lasercraft::model::Point { x, y };
    handle.add_path(vec![at(40., 80.), at(120., 80.)]).unwrap();
    settle(cx, &view, "a square and a line", |studio| {
        studio.document.shapes.len() == 2
    });
    click(cx, "trim-tool");
    assert!(view.read_with(cx, |studio, _| studio.drawing.tool == Tool::Trim));
    let top = bed_point(cx, &view, (80., 60.));
    cx.simulate_mouse_move(top, None, Modifiers::none());
    cx.run_until_parked();
    let hovered = view.read_with(cx, |studio, _| studio.trim_hover.clone());
    let hover = hovered.expect("the square's top half is highlighted");
    assert_eq!(hover.target, 1);
    let ys: Vec<f64> = hover.piece.iter().flatten().map(|p| p.1).collect();
    assert!(
        ys.iter().all(|&y| (60. - 1e-6..=80. + 1e-6).contains(&y)),
        "{ys:?}"
    );
    cx.simulate_click(top, Modifiers::none());
    settle(cx, &view, "the square opened", |studio| {
        matches!(
            studio.document.shapes.first(),
            Some(Shape::Outline { outline, .. }) if !outline.contours[0].closed
        )
    });
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "undone in one step", |studio| {
        matches!(
            studio.document.shapes.first(),
            Some(Shape::Rectangle { .. })
        )
    });
}

#[gpui::test]
fn offset_panel_adds_external_and_inner_paths(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    handle.add_rectangle(60., 80., 50., 50.).unwrap();
    settle(cx, &view, "square", |studio| {
        studio.document.shapes.len() == 1
    });
    cx.simulate_keystrokes("secondary-a");
    settle(cx, &view, "selected", |studio| studio.offset_enabled());
    click(cx, "object-Offset");
    assert!(view.read_with(cx, |studio, _| studio.offset_dialog
        == Some(lasercraft::path_ops::OffsetSettings::default())));
    click(cx, "offset-inner");
    click(cx, "offset-corner-miter");
    click(cx, "offset-more");
    click(cx, "offset-confirm");
    settle(cx, &view, "offset", |studio| {
        studio.document.shapes.len() == 3 && studio.selection.observed.targets.len() == 2
    });
    let widths: Vec<f64> = view.read_with(cx, |studio, _| {
        studio.document.shapes[1..]
            .iter()
            .map(|s| s.bounds().2)
            .collect()
    });
    assert!(
        (widths[0] - 55.).abs() < 1e-6 && (widths[1] - 45.).abs() < 1e-6,
        "{widths:?}"
    );
    assert!(view.read_with(cx, |studio, _| studio.offset_dialog.is_none()));
}

#[gpui::test]
fn object_rows_lock_and_hide_and_menus_select_same_and_delete_duplicates(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let mut c = lasercraft::Controller::new();
    for x in [40., 40.] {
        c.add_ellipse(x, 40., 20., 20.).unwrap();
    }
    c.add_rectangle(100., 100., 30., 30.).unwrap();
    let document = serde_json::to_value(c.document()).unwrap();
    view.read_with(cx, |studio, _| {
        action(&studio.handle, "load_json", json!({ "document": document }))
    });
    settle(cx, &view, "loaded", |studio| {
        studio.document.shapes.len() == 3
    });
    // A locked rectangle stays in the list but a canvas click no longer picks it.
    click(cx, "object-locked-Shape { id: 3 }");
    settle(cx, &view, "locked", |studio| studio.document.is_locked(3));
    let at = bed_point(cx, &view, (115., 115.));
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |studio, _| {
        assert!(studio.selection.observed.targets.is_empty())
    });
    let menu = |cx: &mut VisualTestContext, menu: super::EditorMenu, action: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(menu, action, window, cx)
            })
        });
    };
    let at = bed_point(cx, &view, (50., 50.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "ellipse selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    menu(cx, super::EditorMenu::SelectSame, "same-kind");
    settle(cx, &view, "both ellipses", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    menu(cx, super::EditorMenu::ArtworkContext, "delete-duplicates");
    settle(cx, &view, "duplicate deleted", |studio| {
        studio.document.shapes.len() == 2
    });
    click(cx, "object-visible-Shape { id: 1 }");
    settle(cx, &view, "hidden", |studio| studio.document.is_hidden(1));
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio
                .document
                .output_shapes(lasercraft::output::OutputScope::PRIMARY)
                .count(),
            1
        )
    });
    // Studio's Show / Hide shortcut toggles the selected ellipse back.
    cx.simulate_keystrokes("secondary-alt-h");
    settle(cx, &view, "shown", |studio| !studio.document.is_hidden(1));
}
#[gpui::test]
fn compound_button_joins_shapes_and_releases_the_compound(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    handle.add_rectangle(40., 40., 60., 60.).unwrap();
    handle.add_rectangle(60., 60., 20., 20.).unwrap();
    settle(cx, &view, "two squares", |studio| {
        studio.document.shapes.len() == 2
    });
    cx.simulate_keystrokes("secondary-a");
    settle(cx, &view, "both selected", |studio| {
        studio.compound_action() == Some("make_compound")
    });
    click(cx, "object-Compound");
    settle(cx, &view, "joined", |studio| {
        matches!(
            studio.document.shapes.as_slice(),
            [Shape::Outline { outline, .. }] if outline.contours.len() == 2
        ) && studio.compound_action() == Some("release_compound")
    });
    click(cx, "object-Compound");
    settle(cx, &view, "released", |studio| {
        studio.document.shapes.len() == 2 && studio.selection.observed.targets.len() == 2
    });
}

#[gpui::test]
fn arrange_menu_arrays_a_group_into_a_grid_and_round_a_circle_with_a_live_preview(
    cx: &mut TestAppContext,
) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let a = handle.add_rectangle(100., 40., 20., 10.).unwrap();
    let b = handle.add_rectangle(125., 40., 10., 10.).unwrap();
    action(
        &handle,
        "group_targets",
        json!({"targets": [{"kind": "shape", "id": a}, {"kind": "shape", "id": b}]}),
    );
    settle(cx, &view, "group shown", |studio| {
        studio.document.groups.len() == 1 && studio.selection.observed.targets.len() == 1
    });
    let preview = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, cx| {
            studio.array_preview(&studio.geometry.outlines, cx).len()
        })
    };

    // Grid array: Studio's 2 × 2 previews three copies of both members;
    // a third column previews five. Cancel adds nothing.
    click(cx, "object-Arrange");
    click(cx, "editor-menu-grid-array");
    assert_eq!(preview(cx), 6);
    click(cx, "array-columns");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("3");
    assert_eq!(preview(cx), 10);
    click(cx, "array-cancel");
    assert!(view.read_with(cx, |studio, _| studio.array_dialog.is_none()));
    assert_eq!(preview(cx), 0);

    // Centre-to-centre spacing of 40 mm, confirmed: one edit, whole array selected.
    let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
    click(cx, "object-Arrange");
    click(cx, "editor-menu-grid-array");
    click(cx, "array-center-to-center");
    click(cx, "array-x-spacing");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("40");
    click(cx, "array-confirm");
    settle(cx, &view, "grid array added", |studio| {
        studio.document.groups.len() == 4 && studio.selection.observed.targets.len() == 4
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.metadata.revision),
        revision + 1
    );
    let left = |cx: &mut VisualTestContext, group: u64| {
        view.read_with(cx, |studio, _| {
            lasercraft::composition::targets_bounds(&studio.document, &[T::Group { id: group }])
                .unwrap()
                .x
        })
    };
    assert_eq!(left(cx, 2), 140.);

    // Circular array of the whole selection: seven turned copies of the block.
    view.update(cx, |studio, _| studio.undo());
    settle(cx, &view, "grid undone", |studio| {
        studio.document.groups.len() == 1 && studio.queued_history.is_none()
    });
    click(cx, "object-Arrange");
    click(cx, "editor-menu-circular-array");
    assert_eq!(preview(cx), 14);
    click(cx, "array-copies");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("4");
    click(cx, "array-rotate");
    assert_eq!(preview(cx), 6);
    click(cx, "array-confirm");
    settle(cx, &view, "circular array added", |studio| {
        studio.document.shapes.len() == 8
    });
    assert!(view.read_with(cx, |studio, _| {
        studio
            .document
            .shapes
            .iter()
            .all(|shape| shape.rotation_degrees() == 0.)
    }));
}

#[gpui::test]
fn objects_are_arrayed_along_a_selected_path(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let square = handle.add_rectangle(20., 20., 10., 10.).unwrap();
    action(
        &handle,
        "add_ellipse",
        json!({"x": 100, "y": 100, "width": 60, "height": 60}),
    );
    let circle = handle.document().shapes[1].id();
    let select = |ids: &[u64]| {
        let targets: Vec<_> = (ids.iter())
            .map(|id| json!({"kind": "shape", "id": id}))
            .collect();
        action(
            &handle,
            "select_targets",
            json!({"targets": targets, "change": "replace"}),
        );
    };
    let selected = |cx: &mut VisualTestContext, count: usize| {
        settle(cx, &view, "selected", |studio| {
            studio.selection.observed.targets.len() == count
        });
    };
    // With nothing to follow the entry says so and opens nothing.
    select(&[square]);
    selected(cx, 1);
    assert!(view.read_with(cx, |studio, _| !studio.path_array_enabled()));
    select(&[square, circle]);
    selected(cx, 2);
    let preview = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, cx| {
            studio.array_preview(&studio.geometry.outlines, cx).len()
        })
    };
    click(cx, "object-Arrange");
    click(cx, "editor-menu-path-array");
    // The front-most shape is the path: eight squares round the circle.
    assert_eq!(preview(cx), 8);
    type_into(cx, &[("array-copies", "5")]);
    assert_eq!(preview(cx), 5);
    // The square's 40 mm outline instead holds two circles 15 mm apart.
    click(cx, "array-next-path");
    click(cx, "array-by-spacing");
    type_into(cx, &[("array-spacing", "15")]);
    assert_eq!(preview(cx), 2);
    // A spacing that can't work previews nothing.
    type_into(cx, &[("array-spacing", "0")]);
    assert_eq!(preview(cx), 0);
    // Back round the circle, upright.
    click(cx, "array-next-path");
    click(cx, "array-by-number");
    click(cx, "array-rotate");
    assert_eq!(preview(cx), 5);
    click(cx, "array-confirm");
    settle(cx, &view, "path array added", |studio| {
        studio.document.shapes.len() == 7 && studio.array_dialog.is_none()
    });
    view.read_with(cx, |studio, _| {
        // The square and its copies are selected, not the path.
        assert_eq!(studio.selection.observed.targets.len(), 6);
        for shape in &studio.document.shapes[2..] {
            assert_eq!(shape.rotation_degrees(), 0.);
            let (x, y, w, h) = shape.bounds();
            let radius = (x + w / 2. - 130.).hypot(y + h / 2. - 130.);
            assert!((radius - 30.).abs() < 0.05, "{radius}");
        }
    });
}

#[gpui::test]
fn the_selection_mirrors_across_its_line(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let square = handle.add_rectangle(20., 20., 10., 10.).unwrap();
    action(
        &handle,
        "create_line",
        json!({"start": {"x": 50, "y": 10}, "end_point": {"x": 0, "y": 60},
            "expected_selection_epoch": view.read_with(cx, |s, _| s.selection.observed.epoch)}),
    );
    settle(cx, &view, "line drawn", |studio| {
        studio.document.shapes.len() == 2
    });
    // Alone, the line has nothing to mirror.
    assert!(view.read_with(cx, |studio, _| !studio.mirror_enabled()));
    let targets = json!([{"kind": "shape", "id": square}, {"kind": "shape", "id": 2}]);
    let select = |cx: &mut VisualTestContext| {
        action(
            &handle,
            "select_targets",
            json!({"targets": targets, "change": "replace"}),
        );
        settle(cx, &view, "both selected", |studio| {
            studio.selection.observed.targets.len() == 2 && studio.mirror_enabled()
        });
    };
    select(cx);
    click(cx, "object-Arrange");
    click(cx, "editor-menu-mirror-copy");
    settle(cx, &view, "copy mirrored", |studio| {
        studio.document.shapes.len() == 3
            && studio.document.shapes[2].bounds() == (70., 20., 10., 10.)
            && studio.document.shapes[0].bounds() == (20., 20., 10., 10.)
    });
    select(cx);
    click(cx, "object-Arrange");
    click(cx, "editor-menu-mirror-move");
    settle(cx, &view, "square mirrored", |studio| {
        studio.document.shapes.len() == 3
            && studio.document.shapes[0].bounds() == (70., 20., 10., 10.)
    });
}

#[gpui::test]
fn text_gets_stencil_bridges_and_bolder_outlines_from_the_object_menu(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(
        &handle,
        "add_text",
        json!({"spec":{"text":"O","font":{"family":"Lato"},"font_size_pt":144},
            "placement":{"center_x_mm":100,"baseline_y_mm":100}}),
    );
    settle(cx, &view, "text selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    let menu = |cx: &mut VisualTestContext, action: &'static str| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(super::EditorMenu::BarObject, action, window, cx)
            })
        });
        cx.run_until_parked();
    };
    let contours = |studio: &Studio| match &studio.document.shapes[0] {
        Shape::Outline { outline, .. } => outline.contours.len(),
        _ => 0,
    };
    menu(cx, "stencil-bridges");
    // The panel says beforehand that the text becomes an outline.
    center(cx, "outline-text-notice");
    click(cx, "outline-horizontal");
    type_into(cx, &[("outline-size", "2")]);
    click(cx, "outline-confirm");
    settle(cx, &view, "bridged", |studio| contours(studio) == 2);
    view.read_with(cx, |studio, _| {
        assert!(studio.message.text.contains("now an outline"));
        assert!(studio.outline_panel.is_none());
    });
    // Nothing left to bridge: the reason shows and nothing changes.
    menu(cx, "stencil-bridges");
    click(cx, "outline-confirm");
    settle(cx, &view, "refused", |studio| {
        studio.message.text.contains("no holes") && contours(studio) == 2
    });
    let width = |studio: &Studio| studio.document.shapes[0].bounds().2;
    let before = view.read_with(cx, |studio, _| width(studio));
    menu(cx, "bolden-thin");
    click(cx, "outline-thinner");
    type_into(cx, &[("outline-size", "0.5")]);
    click(cx, "outline-confirm");
    settle(cx, &view, "thinner", |studio| {
        // 0.5 mm off each side, and a little more where the bridges end.
        (0.99..1.2).contains(&(before - width(studio)))
    });
}

#[gpui::test]
fn slots_light_up_and_resize_from_the_dialog(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    // A plate with a 3 mm wide hole drawn as a shape of its own.
    let plate = handle.add_rectangle(100., 40., 80., 50.).unwrap();
    let slot = handle.add_rectangle(120., 60., 20., 3.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":plate},{"kind":"shape","id":slot}],
            "change":"replace"}),
    );
    settle(cx, &view, "both selected", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    cx.update(|window, cx| {
        view.update(cx, |studio, cx| {
            let menu = super::EditorMenu::BarObject;
            studio.activate_editor_menu(menu, "resize-slots", window, cx)
        })
    });
    cx.run_until_parked();
    let matches = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| studio.slot_matches().map(|m| m.len()))
    };
    assert_eq!(matches(cx), Ok(1));
    // Escape leaves the panel, not the selection.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |studio, _| {
        studio.slots_dialog.is_none() && studio.selection.observed.targets.len() == 2
    }));
    cx.update(|window, cx| {
        view.update(cx, |studio, cx| {
            studio.open_outline_panel(true, window, cx);
            assert!(studio.outline_panel.is_some());
            // One such panel at a time.
            studio.open_slots_dialog(window, cx);
            assert!(studio.outline_panel.is_none());
        })
    });
    cx.run_until_parked();
    let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
    type_into(cx, &[("slots-width", "5")]);
    assert_eq!(matches(cx), Ok(0));
    click(cx, "slots-confirm");
    type_into(cx, &[("slots-width", "3")]);
    // Wider than the plate can hold: nothing to press.
    type_into(cx, &[("slots-new-width", "0")]);
    click(cx, "slots-confirm");
    assert!(view.read_with(cx, |studio, _| {
        studio.slots_dialog.is_some() && studio.metadata.revision == revision
    }));
    type_into(cx, &[("slots-new-width", "3.4")]);
    click(cx, "slots-side-right");
    click(cx, "slots-confirm");
    settle(cx, &view, "resized", |studio| {
        let (x, y, w, h) = studio.document.shapes[1].bounds();
        studio.slots_dialog.is_none()
            && (x - 120.).abs() + (y - 60.).abs() + (w - 20.).abs() + (h - 3.4).abs() < 1e-6
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.document.shapes[0].bounds()),
        (100., 40., 80., 50.)
    );
}

#[gpui::test]
fn shapes_and_images_warp_with_a_live_preview_and_release(cx: &mut TestAppContext) {
    use lasercraft::shape_warp::ShapeWarp;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    // Clear of the panel, which lies over the top left of the canvas.
    handle.add_rectangle(200., 200., 40., 30.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
    );
    settle(cx, &view, "rectangle", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    let before = view.read_with(cx, |studio, _| studio.document.clone());
    let menu = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |studio, cx| {
                studio.activate_editor_menu(super::EditorMenu::BarObject, "warp", window, cx)
            })
        });
        cx.run_until_parked();
    };
    let previewed = |studio: &Studio| studio.warp_preview().first().map(|o| o.bounds);
    menu(cx);
    type_into(cx, &[("warp-value", "0"), ("warp-v", "100")]);
    // The bottom edge grows by half: seen on the canvas, not yet done.
    settle(cx, &view, "preset previewed", |studio| {
        previewed(studio).is_some_and(|b| b.2 > 50.)
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.document.clone()),
        before
    );
    click(cx, "warp-tab-perspective");
    settle(cx, &view, "flat again", |studio| {
        previewed(studio).is_some_and(|b| (b.2 - 40.).abs() < 1e-6)
    });
    let from = center(cx, "text-warp-handle-0");
    let to = point(from.x + px(15.), from.y);
    drag(cx, from, to);
    assert!((center(cx, "text-warp-handle-0").x - to.x).abs() < px(1.));
    click(cx, "warp-confirm");
    settle(cx, &view, "warped", |studio| {
        studio.shape_warp.is_none()
            && matches!(studio.document.shapes[0], Shape::Outline { .. })
            && matches!(
                studio.document.warped_shapes.as_slice(),
                [w] if matches!(w.warp, ShapeWarp::Perspective(p) if p.corners[0][0] > 0.)
            )
    });
    // The panel opens again on the warp it made, and can take it back.
    menu(cx);
    assert!(view.read_with(cx, |studio, _| studio.custom_warp_handles().is_some()));
    click(cx, "warp-release");
    settle(cx, &view, "released", |studio| {
        studio.document.shapes == before.shapes && studio.document.warped_shapes.is_empty()
    });
    // An image has corners only; a change of selection closes the panel.
    let image = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-trace");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-warp.png", std::process::id()));
    image.save(&file).unwrap();
    action(
        &handle,
        "import_bitmap_file",
        json!({"path": file, "width_mm": 40}),
    );
    settle(cx, &view, "image selected", |studio| {
        studio.document.shapes.len() == 2 && studio.selected == 2
    });
    menu(cx);
    settle(cx, &view, "image previewed", |studio| {
        studio
            .warp_preview()
            .first()
            .is_some_and(|o| o.image.is_some())
    });
    assert!(cx.debug_bounds("warp-tab-preset").is_none());
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
    );
    settle(cx, &view, "closed", |studio| studio.shape_warp.is_none());
}

#[gpui::test]
fn an_array_is_edited_and_released_from_the_object_tab(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    handle.add_rectangle(150., 150., 10., 10.).unwrap();
    let one = json!([{"kind":"shape","id":1}]);
    action(
        &handle,
        "select_targets",
        json!({"targets":one,"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| studio.selected == 1);
    assert!(cx.debug_bounds("array-edit").is_none());
    let layout = json!({"kind":"grid","columns":3,"rows":1,"x_spacing":5,"y_spacing":5});
    action(
        &handle,
        "array_targets",
        json!({"targets":one,"layout":layout}),
    );
    settle(cx, &view, "array", |studio| {
        studio.document.shapes.len() == 3 && studio.selection.observed.targets.len() == 3
    });
    // The dialog opens on what the array has; its preview takes the place of
    // the copies.
    click(cx, "array-edit");
    let preview = |cx: &mut VisualTestContext| {
        view.update(cx, |studio, cx| {
            let outlines = studio.geometry.outlines.clone();
            (
                studio.array_preview(&outlines, cx).len(),
                studio.relaid_copies(),
            )
        })
    };
    assert_eq!(preview(cx), (2, vec![2, 3]));
    type_into(cx, &[("array-columns", "4"), ("array-x-spacing", "2")]);
    assert_eq!(preview(cx), (3, vec![2, 3]));
    assert_eq!(
        view.read_with(cx, |studio, _| studio.document.shapes.len()),
        3
    );
    click(cx, "array-confirm");
    settle(cx, &view, "edited", |studio| {
        studio.document.shapes.len() == 4
            && studio.array_dialog.is_none()
            && studio.document.shapes[3].bounds() == (186., 150., 10., 10.)
    });
    // One copy is enough to find the array.
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":3}],"change":"replace"}),
    );
    settle(cx, &view, "copy selected", |studio| studio.selected == 3);
    click(cx, "array-release");
    settle(cx, &view, "released", |studio| {
        studio.document.arrays.is_empty() && studio.document.shapes.len() == 4
    });
    assert!(cx.debug_bounds("array-edit").is_none());
}

#[gpui::test]
fn corner_radius_and_style_shape_the_selected_rectangle_and_the_next_one(cx: &mut TestAppContext) {
    use lasercraft::corners::{CornerStyle, RectangleCorners};
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    draw_rectangle(cx, &view);
    let corners = |studio: &Studio, index: usize| match studio.document.shapes.get(index) {
        Some(Shape::Rectangle { corners, .. }) => Some(*corners),
        _ => None,
    };
    click(cx, "corner-radius");
    // Half the shorter side is the most a rectangle takes, and it says so.
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("500");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "radius limited", |studio| {
        let Shape::Rectangle { width, height, .. } = studio.document.shapes[0] else {
            return false;
        };
        corners(studio, 0).is_some_and(|c| c.radius == width.min(height) / 2.)
            && studio.message.text.contains("too large: limited to")
    });
    click(cx, "corner-radius");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("6");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "radius applied", |studio| {
        corners(studio, 0).is_some_and(|c| c.radius == 6.)
    });
    click(cx, "corner-style-chamfer");
    let chamfer = RectangleCorners {
        radius: 6.,
        style: CornerStyle::Chamfer,
        ..Default::default()
    };
    settle(cx, &view, "style applied", |studio| {
        corners(studio, 0) == Some(chamfer)
    });
    // One corner left sharp; the last one can't be.
    click(cx, "corner-top-right");
    let chamfer = RectangleCorners {
        keep_sharp: [false, true, false, false],
        ..chamfer
    };
    settle(cx, &view, "corner left sharp", |studio| {
        corners(studio, 0) == Some(chamfer)
    });
    // The Rectangle tool draws the next rectangle with the same corners.
    click(cx, "rail-6");
    click(cx, "shape-menu-rectangle");
    let from = bed_point(cx, &view, (120., 120.));
    let to = bed_point(cx, &view, (170., 150.));
    drag(cx, from, to);
    settle(cx, &view, "second rectangle", |studio| {
        corners(studio, 1) == Some(chamfer)
    });
}

/// A Studio whose preferences are saved under the build directory, so the
/// snapping toggle can be stored.
fn studio_with_preferences() -> Studio {
    let path = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))
        .join(format!(
            "ui-preferences-{}-{:016x}.json",
            std::process::id(),
            rand::random::<u64>()
        ));
    Studio::new_with_handle(false, SessionOwner::new_with_preferences(path).unwrap())
}

#[gpui::test]
fn dragging_near_another_object_snaps_unless_ctrl_is_held(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let moving = handle.add_rectangle(20., 100., 20., 20.).unwrap();
    handle.add_rectangle(91.04, 30., 30., 10.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":moving}],"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    let scale = view.read_with(cx, |studio, _| {
        drawing_ui::current_layout(&studio.drawing_layout)
            .unwrap()
            .scale
    });
    // Drag so the left edge stops 3 px short of the other rectangle's.
    let shy = 71.04 - 3. / scale;
    let from = bed_point(cx, &view, (30., 110.));
    let to = point(from.x + px(shy * scale), from.y);
    let mut drag_with = |ctrl: bool| {
        let before = view.read_with(cx, |studio, _| studio.document.clone());
        cx.simulate_mouse_move(from, None, Modifiers::none());
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        let held = if ctrl {
            Modifiers::control()
        } else {
            Modifiers::none()
        };
        cx.simulate_mouse_move(to, MouseButton::Left, held);
        cx.run_until_parked();
        let lines = view.read_with(cx, |studio, _| {
            studio.canvas_gesture.as_ref().unwrap().snap.lines.len()
        });
        cx.simulate_mouse_up(to, MouseButton::Left, held);
        settle(cx, &view, "moved", |studio| {
            studio.canvas_gesture.is_none() && studio.document.shapes != before.shapes
        });
        let (b, _) = selection_box(cx, &view);
        cx.simulate_keystrokes("secondary-z");
        settle(cx, &view, "undone", |studio| {
            studio.document.shapes == before.shapes
        });
        (b[0], lines)
    };
    let (x, lines) = drag_with(false);
    assert!((x - 91.04).abs() < 1e-6, "snapped to {x}");
    assert_eq!(lines, 1, "one smart guide while dragging");
    let (x, lines) = drag_with(true);
    assert!((x - 91.04).abs() > 0.5 && lines == 0, "Ctrl kept {x}");
}

#[gpui::test]
fn ctrl_r_and_the_tick_box_toggle_snapping(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    let snapping = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| studio.snap_aids.snapping.objects)
    };
    assert!(snapping(cx), "on by default");
    cx.simulate_keystrokes("secondary-r");
    settle(cx, &view, "snapping off", |studio| {
        !studio.snap_aids.snapping.objects && !studio.preference_busy
    });
    click(cx, "snap-toggle");
    settle(cx, &view, "snapping on", |studio| {
        studio.snap_aids.snapping.objects && !studio.preference_busy
    });
}

#[gpui::test]
fn construction_lines_are_dragged_from_a_ruler_typed_and_snapped_to(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let line = |studio: &Studio, at: usize| studio.document.construction.lines[at];
    let settled = |cx: &mut VisualTestContext, lines: usize| {
        settle(cx, &view, "construction lines", |studio| {
            studio.document.construction.lines.len() == lines && studio.queued_edits.is_empty()
        });
    };
    let ruler = center(cx, "ruler-top");
    let to = bed_point(cx, &view, (200., 60.));
    drag(cx, point(to.x, ruler.y), to);
    settled(cx, 1);
    let first = view.read_with(cx, |studio, _| line(studio, 0));
    assert_eq!(first.angle_degrees, 0.);
    assert!((first.y - 60.).abs() < 0.5, "{first:?}");
    // It is not an object, and what is drawn near it lands on it.
    assert!(view.read_with(cx, |studio, _| studio.document.shapes.is_empty()));
    let snapped = view.update(cx, |studio, _| {
        studio.snap_pointer((f32::from(to.x), f32::from(to.y) + 2.), false)
    });
    assert!((snapped.1 - f32::from(to.y)).abs() < 0.01, "{snapped:?}");

    // Dragged on the bed, it moves.
    let lower = bed_point(cx, &view, (210., 90.));
    drag(cx, to, lower);
    settle(cx, &view, "line moved", |studio| {
        (line(studio, 0).y - 90.).abs() < 0.5 && studio.queued_edits.is_empty()
    });

    // With an object selected, which typing in the panel must not touch.
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = action(
        &handle,
        "add_rectangle",
        json!({"x":240.,"y":240.,"width":30.,"height":30.}),
    )["id"]
        .as_u64()
        .unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "selected", |s| {
        !s.selection.observed.targets.is_empty()
    });

    // Another at an angle, typed in the panel.
    cx.update(|window, cx| {
        view.update(cx, |studio, cx| {
            studio.perform_action(lasercraft::keymap::Action::ConstructionLines, window, cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
    click(cx, "construction-add-angled");
    settled(cx, 2);
    for (field, value) in ["30", "80", "40"].iter().enumerate() {
        click(
            cx,
            [
                "construction-field-0",
                "construction-field-1",
                "construction-field-2",
            ][field],
        );
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_keystrokes("backspace");
        cx.simulate_input(value);
    }
    cx.simulate_keystrokes("enter");
    assert_eq!(handle.document().shapes.len(), 1);
    settle(cx, &view, "typed line", |studio| {
        let l = line(studio, 1);
        (l.angle_degrees, l.x, l.y) == (30., 80., 40.)
    });

    // Locked: a drag leaves the line where it is.
    click(cx, "construction-lock");
    settle(cx, &view, "locked", |studio| {
        studio.document.construction.locked && studio.queued_edits.is_empty()
    });
    drag(cx, lower, to);
    assert!((view.read_with(cx, |studio, _| line(studio, 0)).y - 90.).abs() < 0.5);
    click(cx, "construction-lock");
    settle(cx, &view, "unlocked", |studio| {
        !studio.document.construction.locked && studio.queued_edits.is_empty()
    });
    // Hidden: nothing snaps to it.
    click(cx, "construction-show");
    settle(cx, &view, "hidden", |studio| {
        studio.document.construction.hidden && studio.queued_edits.is_empty()
    });
    let near = (f32::from(lower.x), f32::from(lower.y) + 2.);
    assert_eq!(
        view.update(cx, |studio, _| studio.snap_pointer(near, false)),
        near
    );
    click(cx, "construction-show");
    settle(cx, &view, "shown", |studio| {
        !studio.document.construction.hidden && studio.queued_edits.is_empty()
    });
    click(cx, "construction-remove-1");
    settled(cx, 1);

    // Right-click has the same removal, and Undo brings the line back.
    cx.simulate_mouse_down(lower, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(lower, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    let menu = super::EditorMenu::ConstructionLine;
    assert!(view.read_with(cx, |studio, _| studio.editor_menu == Some(menu)));
    cx.update(|window, cx| {
        view.update(cx, |studio, cx| {
            studio.activate_editor_menu(menu, "remove-line", window, cx)
        })
    });
    settled(cx, 0);
    cx.simulate_keystrokes("ctrl-z");
    settled(cx, 1);
}

/// The selection's size is written beside it, and typing there resizes it.
#[gpui::test]
fn sizes_on_the_drawing_are_clicked_and_typed(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = action(
        &handle,
        "add_rectangle",
        json!({"x":100.,"y":80.,"width":60.,"height":40.}),
    )["id"]
        .as_u64()
        .unwrap();
    settle(cx, &view, "drawn", |s| s.document.shapes.len() == 1);
    assert!(cx.debug_bounds("size-width").is_none());
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "selected", |s| {
        !s.selection.observed.targets.is_empty()
    });
    let size = |s: &Studio| s.document.shapes[0].bounds();
    // Outside the object, so that they hide none of it.
    let edge = bed_point(cx, &view, (160., 120.));
    assert!(cx.debug_bounds("size-width").unwrap().top() > edge.y);
    let corner = bed_point(cx, &view, (100., 80.));
    assert!(cx.debug_bounds("size-height").unwrap().right() < corner.x);

    click(cx, "size-width");
    // Typing in the field is not a shortcut: nothing is deleted or undone.
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("75.5");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "wider", |s| size(s) == (100., 80., 75.5, 40.));
    assert!(cx.debug_bounds("size-field-width").is_none());

    view.update(cx, |studio, _| {
        studio.display_units = lasercraft::app_preferences::DisplayUnits::In;
    });
    click(cx, "size-height");
    cx.simulate_input("2");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "2 inches high", |s| {
        size(s) == (100., 80., 75.5, 50.8)
    });

    // Escape and a size of nothing change nothing.
    let revision = handle.metadata().revision;
    click(cx, "size-width");
    cx.simulate_input("9");
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("size-field-width").is_none());
    click(cx, "size-width");
    cx.simulate_input("0");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(cx, |s, _| assert_eq!(s.message, "Enter a size above 0"));
    assert_eq!(handle.metadata().revision, revision);

    cx.update(|window, cx| {
        view.update(cx, |studio, cx| {
            studio.perform_action(lasercraft::keymap::Action::Dimensions, window, cx);
            cx.notify();
        })
    });
    settle(cx, &view, "sizes off", |s| {
        s.panels.toolbars.hide_dimensions
    });
    assert!(cx.debug_bounds("size-width").is_none());
}

/// The nodes of the first shape, as the node editor addresses them.
fn first_nodes(
    cx: &mut VisualTestContext,
    view: &Entity<Studio>,
) -> Vec<lasercraft::node_edit::NodeContour> {
    view.read_with(cx, |studio, _| {
        lasercraft::node_edit::editable(&studio.handle.document().shapes[0]).unwrap()
    })
}

#[gpui::test]
fn the_pen_draws_a_bezier_and_closes_on_its_first_node(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-6");
    click(cx, "shape-menu-vector");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.drawing.tool),
        Tool::Vector
    );
    let at = |cx: &mut VisualTestContext, mm| bed_point(cx, &view, mm);
    let first = at(cx, (20., 20.));
    cx.simulate_click(first, Modifiers::none());
    // A click-drag makes a curve node whose handle follows the pointer.
    let (curve, handle) = (at(cx, (60., 20.)), at(cx, (60., 35.)));
    drag(cx, curve, handle);
    let corner = at(cx, (60., 60.));
    cx.simulate_click(corner, Modifiers::none());
    cx.run_until_parked();
    let draft = view.read_with(cx, |studio, _| {
        studio
            .pen
            .draft
            .clone()
            .unwrap_or_else(|| panic!("no draft: {}", studio.message))
    });
    assert_eq!(draft.nodes.len(), 3);
    assert!(draft.nodes[1].handle_out.is_some() && draft.nodes[0].handle_out.is_none());
    // Clicking the first node again closes the path and finishes it.
    let near_first = point(first.x + px(2.), first.y + px(1.));
    cx.simulate_click(near_first, Modifiers::none());
    settle(cx, &view, "path created", |studio| {
        studio.pen.draft.is_none() && studio.document.shapes.len() == 1
    });
    let contours = first_nodes(cx, &view);
    assert_eq!(contours.len(), 1);
    assert!(contours[0].closed);
    assert_eq!(contours[0].nodes.len(), 3);
    let out = contours[0].nodes[1].handle_out.unwrap();
    assert!(
        (out.x - 60.).abs() < 1. && (out.y - 35.).abs() < 1.,
        "{out:?}"
    );
    // The pen stays armed; Enter finishes an open path.
    for mm in [(100., 20.), (140., 40.)] {
        let p = at(cx, mm);
        cx.simulate_click(p, Modifiers::none());
    }
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "open path created", |studio| {
        studio.pen.draft.is_none() && studio.document.shapes.len() == 2
    });
}

#[gpui::test]
fn node_editing_moves_inserts_and_deletes_nodes(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    // Wide enough that the whole selection toolbar shows.
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.add_rectangle(20., 20., 40., 20.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    click(cx, "path-edit-nodes");
    view.read_with(cx, |studio, _| {
        assert!(studio.pen.edit.is_some(), "{}", studio.message)
    });
    bounds(cx, "node-toolbar");
    // Drag the top-right corner; the rectangle becomes a path in one undo step.
    let (from, to) = (
        bed_point(cx, &view, (60., 20.)),
        bed_point(cx, &view, (70., 10.)),
    );
    drag(cx, from, to);
    let nodes = first_nodes(cx, &view);
    let moved = nodes[0].nodes[1].point;
    assert!(
        (moved.x - 70.).abs() < 1. && (moved.y - 10.).abs() < 1.,
        "{moved:?}"
    );
    assert!(view.read_with(cx, |studio, _| matches!(
        studio.handle.document().shapes[0],
        Shape::Outline { .. }
    )));
    // The moved node stays selected; Perfect symmetry gives it handles.
    click(cx, "node-type-symmetric");
    let node = first_nodes(cx, &view)[0].nodes[1];
    assert_eq!(node.kind(), lasercraft::node_edit::NodeKind::Symmetric);
    // Insert on the left edge.
    click(cx, "node-tool-insert");
    let edge = bed_point(cx, &view, (20., 30.));
    cx.simulate_click(edge, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(first_nodes(cx, &view)[0].nodes.len(), 5);
    // D picks Delete; clicking the new node removes it.
    cx.simulate_keystrokes("d");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.pen.edit.as_ref().unwrap().tool),
        super::pen_ui::NodeTool::Delete
    );
    cx.simulate_click(edge, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(first_nodes(cx, &view)[0].nodes.len(), 4);
    // Each node edit is its own undo step.
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "delete undone", |studio| {
        lasercraft::node_edit::editable(&studio.document.shapes[0]).unwrap()[0]
            .nodes
            .len()
            == 5
    });
    click(cx, "node-done");
    assert!(view.read_with(cx, |studio, _| studio.pen.edit.is_none()));
}

#[gpui::test]
fn selected_corners_round_and_bevel_with_a_preview(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.add_rectangle(20., 20., 40., 20.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    click(cx, "path-edit-nodes");
    let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
    let preview = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            studio
                .node_corner_preview()
                .map(|cut| cut.map(|contours| contours[0].nodes.len()))
        })
    };
    // Round, then two corners: the preview shows at once, nothing changes yet.
    click(cx, "node-round");
    assert_eq!(preview(cx), None);
    let corner = bed_point(cx, &view, (60., 20.));
    cx.simulate_click(corner, Modifiers::none());
    assert_eq!(preview(cx), Some(Ok(5)));
    let corner = bed_point(cx, &view, (60., 40.));
    cx.simulate_click(corner, Modifiers::shift());
    assert_eq!(preview(cx), Some(Ok(6)));
    // Two radii of 12 mm don't fit on the 20 mm side: refused, unchanged.
    type_into(cx, &[("node-corner-size", "12")]);
    let refused = preview(cx).unwrap().unwrap_err();
    assert!(refused.contains("doesn't fit there"), "{refused}");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |studio, _| studio.metadata.revision),
        revision
    );
    type_into(cx, &[("node-corner-size", "5")]);
    click(cx, "node-corner-apply");
    let nodes = first_nodes(cx, &view);
    assert_eq!(nodes[0].nodes.len(), 6);
    assert_eq!(
        view.read_with(cx, |studio, _| studio.metadata.revision),
        revision + 1
    );
    // The tool stays open for the next corner, bevelled this time.
    click(cx, "node-bevel");
    let corner = bed_point(cx, &view, (20., 20.));
    cx.simulate_click(corner, Modifiers::none());
    assert_eq!(preview(cx), Some(Ok(7)));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let nodes = first_nodes(cx, &view);
    let has = |x: f64, y: f64| {
        (nodes[0].nodes.iter())
            .any(|n| (n.point.x - x).abs() < 1e-6 && (n.point.y - y).abs() < 1e-6)
    };
    assert!(
        has(25., 20.) && has(20., 25.) && !has(20., 20.),
        "{nodes:?}"
    );
    // Escape closes the tool, then the node editor.
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |studio, _| {
        studio.node_corner.is_none() && studio.pen.edit.is_some()
    }));
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |studio, _| studio.pen.edit.is_none()));
}

#[gpui::test]
fn align_menu_centres_and_fits_the_selection_and_the_hand_tool_pans(cx: &mut TestAppContext) {
    use lasercraft::composition::{SelectionTarget as T, targets_bounds};
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let a = handle.add_rectangle(20., 30., 40., 20.).unwrap();
    let b = handle.add_rectangle(80., 40., 20., 20.).unwrap();
    let both = [T::Shape { id: a }, T::Shape { id: b }];
    action(
        &handle,
        "select_targets",
        json!({"targets": both, "change": "replace"}),
    );
    settle(cx, &view, "both selected", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    let whole = |studio: &Studio| targets_bounds(&studio.document, &both).unwrap();

    // Align ▸ Fit to bed: the 80 × 30 block grows to the 300 mm bed width, centred.
    click(cx, "object-Align");
    click(cx, "editor-menu-place-fit");
    settle(cx, &view, "fitted to the bed", |studio| {
        let w = whole(studio);
        (w.width - 300.).abs() < 1e-6
            && (w.height - 112.5).abs() < 1e-6
            && (w.y + w.height / 2. - 150.).abs() < 1e-6
    });
    // Undo, then Align ▸ Center on bed moves the block as one, keeping its size.
    let fitted = view.read_with(cx, |studio, _| studio.document.clone());
    view.update(cx, |studio, _| studio.undo());
    settle(cx, &view, "fit undone", |studio| studio.document != fitted);
    action(
        &handle,
        "select_targets",
        json!({"targets": both, "change": "replace"}),
    );
    settle(cx, &view, "both selected again", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    click(cx, "object-Align");
    click(cx, "editor-menu-place-center");
    settle(cx, &view, "centred on the bed", |studio| {
        let w = whole(studio);
        (w.width - 80.).abs() < 1e-9
            && (w.x + w.width / 2. - 150.).abs() < 1e-9
            && (w.y + w.height / 2. - 150.).abs() < 1e-9
    });

    // The hand button turns on panning: a drag over artwork moves the view only.
    click(cx, "canvas-pan");
    assert!(view.read_with(cx, |studio, _| studio.canvas_pan.tool));
    let (document, selection, pan) = view.read_with(cx, |s, _| {
        (
            s.document.clone(),
            s.selection.observed.targets.clone(),
            (s.pan_x, s.pan_y),
        )
    });
    let from = bed_point(cx, &view, (150., 150.));
    drag(cx, from, point(from.x + px(40.), from.y + px(25.)));
    settle(cx, &view, "view panned", |s| {
        (s.pan_x, s.pan_y) == (pan.0 + 40, pan.1 + 25)
    });
    view.read_with(cx, |s, _| {
        assert_eq!(s.document, document, "panning never edits the design");
        assert_eq!(s.selection.observed.targets, selection);
        assert!(s.canvas_pan.drag.is_none());
    });
    // Escape turns the hand tool off; a middle-button drag pans with any tool.
    press(cx, "escape");
    assert!(!view.read_with(cx, |studio, _| studio.canvas_pan.tool));
    let from = bed_point(cx, &view, (20., 20.));
    let to = point(from.x - px(30.), from.y + px(10.));
    cx.simulate_mouse_down(from, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Middle, Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!((s.pan_x, s.pan_y), (pan.0 + 10, pan.1 + 35));
        assert_eq!(s.document, document);
        assert!(s.canvas_pan.drag.is_none());
    });
}

#[gpui::test]
fn the_layer_picker_moves_objects_and_the_canvas_draws_layer_colours(cx: &mut TestAppContext) {
    use lasercraft::layers::colour;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids = [0; 2].map(|_| handle.add_rectangle(20., 30., 40., 20.).unwrap());
    action(
        &handle,
        "select_targets",
        json!({"targets": [{"kind":"shape","id":ids[1]}], "change": "replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    click(cx, "layer-button");
    click(cx, "layer-pick-3");
    settle(cx, &view, "moved to layer 3", |studio| {
        studio
            .document
            .vector_assignment(ids[1])
            .is_ok_and(|a| a.layer == 3 && a.follow_layer)
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.canvas_colour(ids[0], false), colour(1));
        assert_eq!(studio.canvas_colour(ids[1], false), 0xff7f56);
        // The selected object draws in the selection blue.
        assert_eq!(studio.canvas_colour(ids[1], true), crate::palette().accent);
        let layers: Vec<_> = studio.document.cut_list().iter().map(|r| r.layer).collect();
        assert_eq!(layers, [1, 3]);
    });
}

#[gpui::test]
fn a_layer_set_to_info_keeps_its_labels_off_the_laser(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids = [0; 2].map(|_| handle.add_rectangle(20., 30., 40., 20.).unwrap());
    action(
        &handle,
        "set_targets_layer",
        json!({"targets": [{"kind":"shape","id":ids[1]}], "layer": 2}),
    );
    settle(cx, &view, "two layers", |studio| {
        studio.document.cut_list().len() == 2
    });
    click(cx, "layer-row-2");
    settle(cx, &view, "layer 2 selected", |studio| {
        studio.selected_layer() == Some(2)
    });
    // Info is the last choice beside Score, Engrave and Cut.
    click(cx, "mode-3");
    settle(cx, &view, "layer 2 is Info", |studio| {
        studio
            .document
            .layer(2)
            .is_some_and(|l| l.settings.active_operation == VectorOperation::Info)
            && studio.document.is_info(ids[1])
    });
    assert!(cx.debug_bounds("info-operation-note").is_some());
    view.read_with(cx, |studio, _| {
        let output: Vec<u64> = studio
            .document
            .output_shapes(lasercraft::output::OutputScope::PRIMARY)
            .map(|s| s.id())
            .collect();
        assert_eq!(output, [ids[0]]);
    });
    // Artwork drawn next does not start as Info: only what you mark is a note.
    let next = handle.add_rectangle(80., 30., 10., 10.).unwrap();
    settle(cx, &view, "new rectangle", |studio| {
        studio.document.shapes.iter().any(|s| s.id() == next)
    });
    view.read_with(cx, |studio, _| assert!(!studio.document.is_info(next)));
}

/// Settings kept for a colour start that colour in the next project, and the
/// buttons tell which laser module they are for.
#[gpui::test]
fn a_colour_keeps_its_default_settings_for_the_next_project(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let draw = |cx: &mut VisualTestContext| {
        let args = json!({
            "x": 20, "y": 30, "width": 40, "height": 20, "layer": 3,
            "expected_selection_epoch": handle.editor().vector.selection_epoch,
        });
        action(&handle, "create_rectangle", args);
        settle(cx, &view, "drawn on layer 3", |studio| {
            studio.selection_layer() == Some(3)
        });
    };
    let power = |studio: &Studio| {
        let settings = &studio.document.layer(3).unwrap().settings;
        (
            settings.active_operation,
            settings.cut.settings.power_percent,
        )
    };
    let set = |power: f64| {
        let edit = json!({"layer": 3, "operation": "cut", "cut": {"power_percent": power}});
        action(&handle, "set_layer", edit);
    };
    draw(cx);
    set(64.);
    settle(cx, &view, "cut at 64%", |studio| power(studio).1 == 64.);
    bounds(cx, "layer-name");
    assert!(cx.debug_bounds("layer-default-clear").is_none());
    let revision = handle.metadata().revision;
    click(cx, "layer-default-save");
    settle(cx, &view, "saved", |studio| {
        studio.handle.editor().layer_defaults == [3]
    });
    assert_eq!(
        handle.metadata().revision,
        revision,
        "the project is as it was"
    );
    set(12.);
    settle(cx, &view, "cut at 12%", |studio| power(studio).1 == 12.);
    click(cx, "layer-default-reset");
    settle(cx, &view, "reset to 64%", |studio| power(studio).1 == 64.);

    // The next project starts the colour with it, and forgetting it leaves
    // the project alone.
    action(&handle, "new_project", json!({}));
    settle(cx, &view, "new project", |studio| {
        studio.document.shapes.is_empty()
    });
    draw(cx);
    view.read_with(cx, |studio, _| {
        assert_eq!(power(studio), (VectorOperation::Cut, 64.));
    });
    bounds(cx, "layer-default-saved");
    click(cx, "layer-default-clear");
    settle(cx, &view, "forgotten", |studio| {
        studio.handle.editor().layer_defaults.is_empty()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("layer-default-saved").is_none());
    view.read_with(cx, |studio, _| assert_eq!(power(studio).1, 64.));
}

/// The Layer tab names the linked material and what changed since; its
/// buttons take the material's settings again or forget the link.
#[gpui::test]
fn the_layer_tab_shows_its_material_and_what_changed_since(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    draw_rectangle(cx, &view);
    action(
        &handle,
        "save_user_recipe",
        json!({"details": {"name": "Fine line", "material": "Birch plywood", "thickness_mm": 3},
            "settings": {"operation": "score", "settings": {"power_percent": 33, "speed_mm_s": 80, "passes": 1}}}),
    );
    action(&handle, "apply_user_recipe", json!({"id": 1}));
    let power = |studio: &Studio| {
        (studio.document.layer(1)).map(|entry| entry.settings.score.settings.power_percent)
    };
    settle(cx, &view, "applied", |s| power(s) == Some(33.));
    bounds(cx, "layer-material-same");
    assert!(cx.debug_bounds("layer-material-update").is_none());

    let edit = json!({"layer": 1, "score": {"power_percent": 60}});
    action(&handle, "set_layer", edit);
    settle(cx, &view, "changed", |s| power(s) == Some(60.));
    let changed = bounds(cx, "layer-material-changed");
    assert!(changed.right() <= inspector(cx).unwrap().right());
    click(cx, "layer-material-update");
    settle(cx, &view, "updated", |s| power(s) == Some(33.));

    // Losing the recipe is told at once and changes nothing.
    action(&handle, "delete_user_recipe", json!({"id": 1}));
    assert!(
        view.update(cx, |s, _| s.refresh()),
        "the window is redrawn although the project is as it was"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("layer-material-note").is_none() {
        assert!(Instant::now() < deadline, "the panel never told");
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
    assert!(cx.debug_bounds("layer-material-update").is_none());
    view.read_with(cx, |s, _| assert_eq!(power(s), Some(33.)));
    click(cx, "layer-material-unlink");
    settle(cx, &view, "unlinked", |s| {
        s.document
            .layer(1)
            .is_some_and(|entry| entry.material.is_none())
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("layer-material").is_none());
    view.read_with(cx, |s, _| assert_eq!(power(s), Some(33.)));
}

/// With several operations an update leaves those changed by hand, and the
/// panel names them; with nothing it could update there is no button.
#[gpui::test]
fn updating_a_layer_from_its_material_names_the_operations_left(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    draw_rectangle(cx, &view);
    let line = |operation: &str, power: u8| {
        json!({"operation": operation,
            "settings": {"power_percent": power, "speed_mm_s": 80, "passes": 1}})
    };
    let recipe = |score: u8, cut: u8| {
        json!({"details": {"name": "Clean", "material": "Birch"},
            "settings": line("score", score), "other_settings": [line("cut", cut)]})
    };
    action(&handle, "save_user_recipe", recipe(10, 90));
    action(&handle, "apply_user_recipe", json!({"id": 1}));
    let cut = json!({"layer": 1, "operation": "cut"});
    action(&handle, "add_layer_operation", cut);
    let by_hand = json!({"layer": 1, "number": 2, "cut": {"power_percent": 55}});
    action(&handle, "set_layer", by_hand);
    let powers = |studio: &Studio| {
        let entry = studio.document.layer(1)?;
        let second = entry.more.first()?;
        Some((
            entry.settings.score.settings.power_percent,
            second.settings.cut.settings.power_percent,
        ))
    };
    settle(cx, &view, "cut changed", |s| powers(s) == Some((10., 55.)));
    bounds(cx, "layer-material-changed");
    assert!(cx.debug_bounds("layer-material-update").is_none());

    let mut newer = recipe(20, 95);
    newer["id"] = json!(1);
    action(&handle, "update_user_recipe", newer);
    view.update(cx, |s, _| s.refresh());
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("layer-material-update").is_none() {
        assert!(Instant::now() < deadline, "no update offered");
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
    click(cx, "layer-material-update");
    settle(cx, &view, "score updated", |s| {
        powers(s) == Some((20., 55.))
    });
    cx.run_until_parked();
    let changed = bounds(cx, "layer-material-changed");
    assert!(changed.right() <= inspector(cx).unwrap().right());
    assert!(cx.debug_bounds("layer-material-update").is_none());
    assert!(cx.debug_bounds("layer-material-same").is_none());
}

/// A layer is named in the Layer tab or, after a double click, in the list;
/// the name shows wherever the layer does, one undo step per change.
#[gpui::test]
fn layers_are_renamed_in_the_list_and_the_layer_tab(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids = [0; 2].map(|_| handle.add_rectangle(20., 30., 40., 20.).unwrap());
    action(
        &handle,
        "set_targets_layer",
        json!({"targets": [{"kind":"shape","id":ids[1]}], "layer": 2}),
    );
    settle(cx, &view, "two layers", |studio| {
        studio.document.cut_list().len() == 2
    });
    let named = |cx: &mut VisualTestContext, layer: u8, title: &'static str| {
        settle(cx, &view, title, |studio| {
            studio.document.layer_title(layer) == title
        });
    };
    let type_name = |cx: &mut VisualTestContext, text: &str| {
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(text);
    };
    click(cx, "layer-row-1");
    settle(cx, &view, "layer 1 selected", |studio| {
        studio.selected_layer() == Some(1)
    });
    let before = handle.metadata().revision;
    click(cx, "layer-name");
    type_name(cx, "Engraved logo");
    cx.simulate_keystrokes("enter");
    named(cx, 1, "Engraved logo");
    assert_eq!(handle.metadata().revision, before + 1);

    // Typed for layer 1, then layer 2 is picked: it stays with layer 1.
    click(cx, "layer-name");
    type_name(cx, "Logo");
    click(cx, "layer-row-2");
    named(cx, 1, "Logo");
    settle(cx, &view, "layer 2 selected", |studio| {
        studio.selected_layer() == Some(2)
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.document.layer_title(2)),
        "Layer 2"
    );

    // In the list; keys such as Delete edit the name, not the design.
    let double_click = |cx: &mut VisualTestContext| {
        let position = bounds(cx, "layer-row-2").center();
        for click_count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(gpui::MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count,
            });
        }
        cx.run_until_parked();
        assert!(cx.debug_bounds("layer-row-name").is_some());
    };
    double_click(cx);
    cx.simulate_keystrokes("delete");
    type_name(cx, "Outline");
    cx.simulate_keystrokes("enter");
    named(cx, 2, "Outline");
    cx.run_until_parked();
    assert!(cx.debug_bounds("layer-row-name").is_none());
    assert_eq!(handle.editor().document.shapes.len(), 2);
    double_click(cx);
    type_name(cx, "Not this");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("layer-row-name").is_none());
    assert_eq!(
        view.read_with(cx, |studio, _| studio.document.layer_title(2)),
        "Outline"
    );

    // Preview lists the layers that go out.
    action(&handle, "set_layer", json!({"layer": 1, "output": false}));
    settle(cx, &view, "layer 1 off", |studio| {
        !studio.document.layer_output(1)
    });
    view.update(cx, |studio, cx| {
        studio.enter_preview();
        cx.notify();
    });
    settle(cx, &view, "preview open", |studio| {
        studio.scene == Scene::Preview
    });
    assert!(cx.debug_bounds("preview-layers-1").is_none());
    assert!(cx.debug_bounds("preview-layers-2").is_some());
}

/// The objects of a line: opened, moved with the arrows and the pointer,
/// selected, and given back to the automatic order.
#[gpui::test]
fn the_objects_of_a_line_are_listed_and_moved(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let act = |action: &str, arguments: serde_json::Value| {
        let reply = handle.action(action, arguments, false);
        assert!(reply.ok, "{action}: {reply:?}");
    };
    for x in [20., 100., 180.] {
        act(
            "add_rectangle",
            json!({"x":x,"y":30.,"width":40.,"height":20.}),
        );
    }
    act("add_layer_operation", json!({"layer":1,"operation":"cut"}));
    click(cx, "panel-tab-run_order");
    settle(cx, &view, "two lines", |studio| {
        (studio.run_order.plan.as_ref()).is_some_and(|(_, plan)| plan.lines.len() == 2)
    });
    let order = |studio: &Studio| studio.run_order.objects(1);
    click(cx, "run-order-open-2");
    settle(cx, &view, "objects known", |studio| {
        order(studio).len() == 3
    });
    let start = view.read_with(cx, |studio, _| order(studio));
    click(cx, "run-order-object-down-2-1");
    let moved = [start[1], start[0], start[2]];
    settle(cx, &view, "moved down", |studio| order(studio) == moved);
    // Dragged to the first place.
    let (from, to) = (
        bounds(cx, "run-order-object-2-3").center(),
        bounds(cx, "run-order-object-2-1").center(),
    );
    panel_drag(cx, from, to);
    let dragged = [start[2], start[1], start[0]];
    settle(cx, &view, "dragged up", |studio| order(studio) == dragged);
    click(cx, "run-order-object-2-2");
    settle(cx, &view, "selected", |studio| studio.selected == start[1]);
    // An object is not taken by another line, which says why.
    let (from, to) = (
        bounds(cx, "run-order-object-2-1").center(),
        bounds(cx, "run-order-line-1").center(),
    );
    panel_drag(cx, from, to);
    assert!(view.read_with(cx, |studio, _| {
        studio.message.to_string().contains("stays in its line") && order(studio) == dragged
    }));
    click(cx, "run-order-objects-automatic-2");
    settle(cx, &view, "automatic", |studio| {
        studio.document.object_orders.is_empty() && order(studio) == start
    });
    // A line is dragged onto another.
    let (from, to) = (
        bounds(cx, "run-order-title-2").center(),
        bounds(cx, "run-order-line-1").center(),
    );
    panel_drag(cx, from, to);
    settle(cx, &view, "cut first", |studio| {
        (studio.run_order.plan.as_ref()).is_some_and(|(_, plan)| plan.lines[0].cuts())
    });
}

/// A hole on another layer goes before its outline, Run order says why, and an
/// order by hand has a warning with a button.
#[gpui::test]
fn run_order_cuts_what_is_inside_first(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let act = |action: &str, arguments: serde_json::Value| {
        let reply = handle.action(action, arguments, false);
        assert!(reply.ok, "{action}: {reply:?}");
    };
    for (at, size) in [(20., 100.), (50., 20.)] {
        act(
            "add_rectangle",
            json!({"x":at,"y":at,"width":size,"height":size}),
        );
    }
    act("set_layer", json!({"layer":1,"operation":"cut"}));
    act(
        "set_targets_layer",
        json!({"targets":[{"kind":"shape","id":2}],"layer":2}),
    );
    click(cx, "panel-tab-run_order");
    let layers = |studio: &Studio| -> Vec<u8> {
        (studio.run_order.plan.iter())
            .flat_map(|(_, plan)| plan.lines.iter().map(|line| line.key.layer))
            .collect()
    };
    settle(cx, &view, "hole first", |studio| layers(studio) == [2, 1]);
    // Preview plays the same order.
    let drawn: Vec<u64> = view.read_with(cx, |studio, _| {
        (crate::geometry::Geometry::compiled(&studio.document)
            .outlines
            .iter())
        .map(|outline| outline.id)
        .collect()
    });
    assert_eq!(drawn, [2, 1]);
    bounds(cx, "run-order-reason-1");
    assert!(cx.debug_bounds("run-order-inner-first").is_none());
    click(cx, "run-order-down-1");
    settle(cx, &view, "outline first", |studio| {
        layers(studio) == [1, 2]
    });
    bounds(cx, "run-order-late-2");
    click(cx, "run-order-inner-first");
    settle(cx, &view, "put right", |studio| layers(studio) == [2, 1]);
    assert!(cx.debug_bounds("run-order-late-2").is_none());
    assert!(cx.debug_bounds("run-order-inner-first").is_none());
}

/// "+ New layer" with nothing selected: the empty layer is chosen, edited in
/// the Layer tab, drawn on, and takes what is dropped on it.
#[gpui::test]
fn an_empty_layer_is_made_edited_and_drawn_on(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let rows = |studio: &Studio| -> Vec<(u8, usize)> {
        (studio.document.cut_list().iter())
            .map(|row| (row.layer, row.objects))
            .collect()
    };
    click(cx, "layer-add");
    settle(cx, &view, "first layer", |studio| {
        studio.chosen_layer() == Some(1)
    });
    click(cx, "layer-add");
    settle(cx, &view, "second layer chosen", |studio| {
        rows(studio) == [(1, 0), (2, 0)] && studio.selection_layer() == Some(2)
    });
    bounds(cx, "layer-air-pump");
    click(cx, "layer-air-0-2");
    settle(cx, &view, "air of layer 2", |studio| {
        studio.document.layers[1].air.score == Some(lasercraft::air::AirAssist::Level(2))
    });
    // Drawn on it, without naming it.
    click(cx, "rail-6");
    click(cx, "shape-menu-rectangle");
    let (from, to) = (
        bed_point(cx, &view, (40., 40.)),
        bed_point(cx, &view, (90., 90.)),
    );
    drag(cx, from, to);
    settle(cx, &view, "drawn on layer 2", |studio| {
        rows(studio) == [(1, 0), (2, 1)]
    });
    // Dropped on layer 1, both stay.
    let id = view.read_with(cx, |studio, _| studio.document.shapes[0].id());
    let row = (cx.debug_bounds(Box::leak(
        format!(
            "object-name-{:?}",
            lasercraft::composition::SelectionTarget::Shape { id }
        )
        .into_boxed_str(),
    )))
    .expect("the object's row");
    let to = bounds(cx, "layer-row-1").center();
    panel_drag(cx, row.center(), to);
    settle(cx, &view, "dropped on layer 1", |studio| {
        rows(studio) == [(1, 1), (2, 0)]
    });
    // With a selection, both ways are offered.
    click(cx, "layer-add");
    click(cx, "layer-add-empty");
    settle(cx, &view, "a third, empty", |studio| {
        rows(studio) == [(1, 1), (2, 0), (3, 0)]
    });
    click(cx, "layer-remove-3");
    click(cx, "layer-remove-2");
    settle(cx, &view, "removed", |studio| rows(studio) == [(1, 1)]);
    assert!(cx.debug_bounds("layer-remove-1").is_none());
}

/// The air of each operation in the Layer tab, with no machine: levels can be
/// chosen, a cut without air is warned about, and only laser layers have it.
#[gpui::test]
fn the_layer_tab_sets_the_air_of_each_operation(cx: &mut TestAppContext) {
    use lasercraft::air::AirAssist::{FlowPercent, Level};
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let act = |action: &str, arguments: serde_json::Value| {
        let reply = handle.action(action, arguments, false);
        assert!(reply.ok, "{action}: {reply:?}");
    };
    act(
        "add_rectangle",
        json!({"x":20.,"y":30.,"width":40.,"height":20.}),
    );
    act("add_layer_operation", json!({"layer":1,"operation":"cut"}));
    settle(cx, &view, "drawn", |studio| {
        studio
            .document
            .layers
            .first()
            .is_some_and(|entry| entry.more.len() == 1)
    });
    click(cx, "layer-row-1");
    settle(cx, &view, "layer 1 selected", |studio| {
        studio.selection_layer() == Some(1)
    });
    bounds(cx, "layer-air-pump");
    click(cx, "layer-air-0-1");
    settle(cx, &view, "score at 1", |studio| {
        studio.document.layers[0].air.score == Some(Level(1))
    });
    assert!(cx.debug_bounds("layer-air-off-1").is_none());
    click(cx, "layer-air-1-0");
    settle(cx, &view, "cut without air", |studio| {
        studio.document.layers[0].more[0].air.cut == Some(Level(0))
    });
    bounds(cx, "layer-air-off-1");
    act(
        "set_layer",
        json!({"layer":1,"number":2,"air":{"flow_percent":60}}),
    );
    settle(cx, &view, "percent kept and said", |studio| {
        studio.document.layers[0].more[0].air.cut == Some(FlowPercent(60))
    });
    bounds(cx, "layer-air-other-1");
    click(cx, "layer-air-1-job");
    settle(cx, &view, "as in the job", |studio| {
        studio.document.layers[0].more[0].air.is_default()
    });
    act("set_tool", json!({"layer":1,"tool":"pen"}));
    settle(cx, &view, "a pen", |studio| {
        !studio.document.layer_tool(1).is_laser()
    });
    assert!(cx.debug_bounds("layer-air").is_none());
}

/// The order of the work with no machine, from the main window: the lines and
/// stops, a line moved, back to automatic, what stands in the way of a line.
#[gpui::test]
fn run_order_works_with_the_machine_off(cx: &mut TestAppContext) {
    use lasercraft::panels::Panel;
    use lasercraft::run_order::RunOrderMode;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    click(cx, "panel-tab-run_order");
    settle(cx, &view, "an empty design says so", |studio| {
        studio.run_order.plan.is_some()
    });
    bounds(cx, "run-order-empty");

    let act = |action: &str, arguments: serde_json::Value| {
        let reply = handle.action(action, arguments, false);
        assert!(reply.ok, "{action}: {reply:?}");
        reply.result.unwrap_or_default()
    };
    for (layer, x) in [(1, 20.), (2, 280.), (3, 120.)] {
        let shape = json!({"x":x,"y":30.,"width":40.,"height":20.});
        let id = act("add_rectangle", shape)["id"].clone();
        let targets = json!([{"kind":"shape","id":id}]);
        act(
            "set_targets_layer",
            json!({"targets":targets,"layer":layer}),
        );
    }
    act("set_layer", json!({"layer":1,"operation":"cut"}));
    act("set_tool", json!({"layer":3,"tool":"cutting_blade"}));
    // The link above Process opens it too.
    click(cx, "panel-tab-machine");
    settle(cx, &view, "behind", |studio| {
        !studio.panels.is_visible(Panel::RunOrder)
    });
    click(cx, "run-order-open");
    let order = |studio: &Studio| -> Vec<u8> {
        (studio.run_order.plan.iter())
            .flat_map(|(_, plan)| plan.lines.iter().map(|line| line.key.layer))
            .collect()
    };
    settle(cx, &view, "cuts last", |studio| order(studio) == [2, 1, 3]);
    bounds(cx, "run-order-offline");
    bounds(cx, "run-order-stop-1");
    bounds(cx, "run-order-stop-2");
    assert!(cx.debug_bounds("run-order-automatic").is_none());
    // Over the edge of the bed: said beside the line, and the order stays.
    settle(cx, &view, "the lines are checked", |_| true);
    cx.run_until_parked();
    bounds(cx, "run-order-edge-1");

    click(cx, "run-order-up-2");
    settle(cx, &view, "manual", |studio| {
        order(studio) == [1, 2, 3] && studio.document.run_order_mode() == RunOrderMode::Manual
    });
    bounds(cx, "run-order-early-cut-1");
    // The arrows of the layer list leave it alone.
    act("move_layer", json!({"layer":2,"position":0}));
    settle(cx, &view, "still manual", |studio| {
        studio.document.layers[0].layer == 2 && order(studio) == [1, 2, 3]
    });
    click(cx, "run-order-automatic");
    settle(cx, &view, "automatic", |studio| {
        order(studio) == [2, 1, 3] && studio.document.run_order_mode() == RunOrderMode::Automatic
    });
    act("undo", json!({}));
    settle(cx, &view, "undone", |studio| order(studio) == [1, 2, 3]);

    // A line that can't be made keeps its place, with the reason.
    let shape = json!({"x":20.,"y":80.,"width":1.,"height":1.});
    let id = act("add_rectangle", shape)["id"].clone();
    let targets = json!([{"kind":"shape","id":id}]);
    act("set_targets_layer", json!({"targets":targets,"layer":1}));
    let kerf = json!({"kerf_enabled":true,"kerf_distance_mm":-1.0});
    act("set_layer", json!({"layer":1,"cut":kerf}));
    settle(cx, &view, "the reason is shown", |studio| {
        order(studio) == [1, 2, 3]
            && studio.run_order.plan.as_ref().unwrap().0.2 == studio.metadata.revision
    });
    cx.run_until_parked();
    bounds(cx, "run-order-problem-1");
}

#[gpui::test]
fn a_layer_runs_several_operations_from_the_layer_tab(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation::{Cut, Fill, Score};
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    handle.add_rectangle(20., 30., 40., 20.).unwrap();
    let list = |studio: &Studio| -> Vec<_> {
        (studio.document.layers.iter())
            .flat_map(|entry| {
                std::iter::once((entry.settings.active_operation, entry.first_output))
                    .chain((entry.more.iter()).map(|o| (o.settings.active_operation, o.output)))
            })
            .collect()
    };
    settle(cx, &view, "drawn", |studio| {
        studio.document.shapes.len() == 1
    });
    click(cx, "layer-row-1");
    settle(cx, &view, "layer 1 selected", |studio| {
        studio.selection_layer() == Some(1)
    });
    bounds(cx, "layer-name");
    assert!(cx.debug_bounds("layer-operation-row-1").is_none());
    click(cx, "layer-operation-add-fill");
    settle(cx, &view, "engrave added", |studio| {
        list(studio) == [(Score, true), (Fill, true)]
    });
    click(cx, "layer-operation-add-cut");
    settle(cx, &view, "cut added", |studio| list(studio).len() == 3);
    bounds(cx, "layer-row-1-operation-3");

    // The Cut's own fields; what isn't a number is refused.
    click(cx, "layer-operation-row-3");
    let enter = |cx: &mut VisualTestContext, field: usize, value: &str| {
        click(cx, &format!("layer-operation-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
        cx.simulate_keystrokes("enter");
    };
    enter(cx, 0, "64");
    enter(cx, 2, "3");
    settle(cx, &view, "cut at 64%, three passes", |studio| {
        let cut = &studio.document.layers[0].more[1].settings.cut.settings;
        cut.power_percent == 64. && cut.passes == 3
    });
    enter(cx, 1, "fast");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Enter a number for Speed (mm/s)");
        let first = &studio.document.layers[0].settings;
        assert_ne!(first.cut.settings.power_percent, 64.);
    });
    enter(cx, 1, "0.5");
    let refusal = "The Cut speed of operation 3 of Layer 1 is under 1 mm/s, the slowest allowed for the laser";
    settle(cx, &view, "too slow a cut refused", |studio| {
        studio.message == *"The slowest laser speed is 1 mm/s" || studio.message == *refusal
    });
    view.read_with(cx, |studio, _| {
        let cut = &studio.document.layers[0].more[1].settings.cut.settings;
        assert!(cut.speed_mm_s >= 1.);
    });

    // To the top: the tab then edits it in full.
    click(cx, "layer-operation-up-3");
    settle(cx, &view, "cut second", |studio| {
        list(studio) == [(Score, true), (Cut, true), (Fill, true)]
    });
    click(cx, "layer-operation-output-1");
    settle(cx, &view, "score off", |studio| !list(studio)[0].1);
    view.update(cx, |studio, cx| {
        studio.enter_preview();
        cx.notify();
    });
    settle(cx, &view, "preview", |studio| {
        studio.scene == Scene::Preview
    });
    bounds(cx, "preview-layers-1");
    view.update(cx, |studio, cx| {
        studio.scene = Scene::Editor;
        cx.notify();
    });
    settle(cx, &view, "editor", |studio| studio.scene == Scene::Editor);
    click(cx, "layer-operation-remove-1");
    settle(cx, &view, "score removed", |studio| {
        list(studio) == [(Cut, true), (Fill, true)]
    });
    click(cx, "layer-operation-remove-2");
    settle(cx, &view, "one operation", |studio| {
        list(studio) == [(Cut, true)] && studio.document.layer_output(1)
    });
    assert!(cx.debug_bounds("layer-operation-row-1").is_none());
}

#[gpui::test]
fn the_cut_list_reorders_switches_output_and_edits_a_layer(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids = [0; 2].map(|_| handle.add_rectangle(20., 30., 40., 20.).unwrap());
    action(
        &handle,
        "set_targets_layer",
        json!({"targets": [{"kind":"shape","id":ids[1]}], "layer": 2}),
    );
    settle(cx, &view, "two layers", |studio| {
        studio.document.cut_list().len() == 2
    });
    click(cx, "layer-row-1");
    settle(cx, &view, "layer 1 selected", |studio| {
        studio.selected_layer() == Some(1)
    });
    click(cx, "layer-down-1");
    settle(cx, &view, "layer 2 runs first", |studio| {
        studio.document.cut_list()[0].layer == 2
    });
    click(cx, "layer-output-1");
    settle(cx, &view, "layer 1 output off", |studio| {
        !studio.document.layer_output(1)
    });
    // A layer row selects the layer's objects; the settings panel then edits
    // the layer itself.
    click(cx, "layer-row-2");
    settle(cx, &view, "layer 2 selected", |studio| {
        studio.selected_layer() == Some(2)
    });
    click(cx, "mode-2");
    settle(cx, &view, "layer 2 cuts", |studio| {
        studio
            .document
            .layer(2)
            .is_some_and(|l| l.settings.active_operation == VectorOperation::Cut)
    });
    click(cx, "processing-input-0");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("42");
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "layer 2 power", |studio| {
        studio
            .document
            .layer(2)
            .is_some_and(|l| l.settings.cut.settings.power_percent == 42.)
    });
    view.read_with(cx, |studio, _| {
        let row = studio
            .document
            .cut_list()
            .into_iter()
            .find(|r| r.layer == 2)
            .unwrap();
        assert_eq!(row.own_settings, 0);
        let first = studio.document.vector_assignment(ids[0]).unwrap();
        assert_eq!(first.active_operation, VectorOperation::Score);
    });
    // New layer moves the selection to the first free colour.
    click(cx, "layer-add");
    click(cx, "layer-add-move");
    settle(cx, &view, "layer 3", |studio| {
        studio
            .document
            .vector_assignment(ids[1])
            .is_ok_and(|a| a.layer == 3)
    });
}

/// Three rectangles on layer 1, drawn through the engine.
fn three_on_a_layer(cx: &mut VisualTestContext, view: &Entity<Studio>) -> Vec<u64> {
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids: Vec<u64> = (0..3)
        .map(|i| {
            handle
                .add_rectangle(20. + 50. * i as f64, 30., 40., 20.)
                .unwrap()
        })
        .collect();
    settle(cx, view, "three rectangles", |studio| {
        studio.document.shapes.len() == 3
    });
    ids
}

fn click_object(cx: &mut VisualTestContext, view: &Entity<Studio>, id: u64) {
    let target = lasercraft::composition::SelectionTarget::Shape { id };
    click(cx, &format!("object-name-{target:?}"));
    settle(cx, view, "object selected", |studio| {
        studio.selection.observed.targets == [target]
    });
}

fn show_tab(cx: &mut VisualTestContext, tab: &str) {
    click(cx, &format!("panel-tab-{tab}"));
}

/// The Layer tab changes the whole layer with one object selected, and nothing
/// becomes customised. The Object tab's switch gives one object its own
/// settings, and off takes the layer's again; undo brings them back.
#[gpui::test]
fn the_layer_tab_sets_the_layer_and_the_object_tab_customises_one(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let ids = three_on_a_layer(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(&handle, "set_tool", json!({"tool": "pen", "layer": 1}));
    settle(cx, &view, "a pen", |studio| {
        studio.document.layer_tool(1) == lasercraft::tool::Tool::Pen
    });
    let pressure = |studio: &Studio| -> Vec<u16> {
        (ids.iter())
            .map(|id| {
                let settings = studio.document.vector_assignment(*id).unwrap();
                settings.pen.settings.pressure_g
            })
            .collect()
    };
    let start = view.read_with(cx, |studio, _| pressure(studio)[0]);
    click_object(cx, &view, ids[1]);

    show_tab(cx, "object");
    bounds(cx, "customise-off");
    bounds(cx, "customise-layer-1");
    assert!(cx.debug_bounds("pen-settings").is_none());
    show_tab(cx, "layer");
    click(cx, "pen-pressure-up");
    settle(cx, &view, "the whole layer", |studio| {
        pressure(studio) == [start + 5; 3]
            && studio
                .document
                .processing_settings
                .iter()
                .all(|a| a.follow_layer)
    });
    assert!(cx.debug_bounds("layer-customised").is_none());

    show_tab(cx, "object");
    click(cx, "customise-tool");
    settle(cx, &view, "its own, the same at first", |studio| {
        pressure(studio) == [start + 5; 3]
            && !studio
                .document
                .vector_assignment(ids[1])
                .unwrap()
                .follow_layer
    });
    click(cx, "pen-pressure-up");
    let own = [start + 5, start + 10, start + 5];
    settle(cx, &view, "one object", |studio| pressure(studio) == own);
    bounds(
        cx,
        &format!(
            "object-customised-{:?}",
            lasercraft::composition::SelectionTarget::Shape { id: ids[1] }
        ),
    );

    // The same object selected, the Layer tab still shows and sets the layer.
    show_tab(cx, "layer");
    bounds(cx, "layer-customised");
    click(cx, "pen-pressure-down");
    let after = [start, start + 10, start];
    settle(cx, &view, "the layer alone", |studio| {
        pressure(studio) == after
    });

    show_tab(cx, "object");
    click(cx, "customise-tool");
    settle(cx, &view, "follows again", |studio| {
        pressure(studio) == [start; 3]
            && studio
                .document
                .vector_assignment(ids[1])
                .unwrap()
                .follow_layer
    });
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "undo brings its own back", |studio| {
        pressure(studio) == after
    });
}

/// A laser object can have another action than its layer, and keeps it when
/// the layer changes. What is typed in one tab never lands in the other.
#[gpui::test]
fn a_customised_laser_object_has_its_own_action_and_power(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    let ids = three_on_a_layer(cx, &view);
    let works = |studio: &Studio| -> Vec<(VectorOperation, f64)> {
        (ids.iter())
            .map(|id| {
                let a = studio.document.vector_assignment(*id).unwrap();
                let power = match a.active_operation {
                    VectorOperation::Cut => a.cut.settings.power_percent,
                    _ => a.score.settings.power_percent,
                };
                (a.active_operation, power)
            })
            .collect()
    };
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(
        &handle,
        "set_layer",
        json!({"layer": 1, "operation": "score", "score": {"power_percent": 10}}),
    );
    click_object(cx, &view, ids[0]);
    show_tab(cx, "object");
    click(cx, "customise-tool");
    click(cx, "mode-2");
    settle(cx, &view, "one cut", |studio| {
        let works = works(studio);
        works[0].0 == VectorOperation::Cut && works[1].0 == VectorOperation::Score
    });
    let type_power = |cx: &mut VisualTestContext, value: &str| {
        click(cx, "processing-input-0");
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    };
    type_power(cx, "44");
    // Leaving for the other tab applies it to the object it was typed for.
    show_tab(cx, "layer");
    settle(cx, &view, "the object's power", |studio| {
        works(studio)
            == [
                (VectorOperation::Cut, 44.),
                (VectorOperation::Score, 10.),
                (VectorOperation::Score, 10.),
            ]
    });
    type_power(cx, "22");
    show_tab(cx, "object");
    settle(cx, &view, "the layer's power", |studio| {
        works(studio)
            == [
                (VectorOperation::Cut, 44.),
                (VectorOperation::Score, 22.),
                (VectorOperation::Score, 22.),
            ]
    });
    // The layer engraves now; the object still cuts.
    show_tab(cx, "layer");
    click(cx, "mode-1");
    settle(cx, &view, "the layer's action", |studio| {
        let works = works(studio);
        works[0] == (VectorOperation::Cut, 44.)
            && works[1].0 == VectorOperation::Fill
            && works[2].0 == VectorOperation::Fill
    });
}

/// Several objects: some customised shows a mixed switch that customises all;
/// objects on several layers choose the layer to set.
#[gpui::test]
fn a_mixed_selection_customises_all_and_chooses_its_layer(cx: &mut TestAppContext) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let ids = three_on_a_layer(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let shape = |i: usize| T::Shape { id: ids[i] };
    action(
        &handle,
        "customise_targets",
        json!({"targets": [shape(0)], "customise": true}),
    );
    action(
        &handle,
        "set_targets_layer",
        json!({"targets": [shape(2)], "layer": 2}),
    );
    settle(cx, &view, "two layers", |studio| {
        studio.document.cut_list().len() == 2
    });
    cx.simulate_keystrokes("secondary-a");
    settle(cx, &view, "all selected", |studio| {
        studio.selection.observed.targets.len() == 3
    });
    show_tab(cx, "object");
    bounds(cx, "customise-mixed");
    bounds(cx, "customise-layer-2");
    assert!(cx.debug_bounds("processing-input-0").is_none());
    show_tab(cx, "layer");
    bounds(cx, "choose-layer");
    assert!(cx.debug_bounds("processing-input-0").is_none());
    show_tab(cx, "object");
    click(cx, "customise-tool");
    settle(cx, &view, "all customised", |studio| {
        studio
            .document
            .processing_settings
            .iter()
            .all(|a| !a.follow_layer)
    });
    bounds(cx, "customise-on");
    bounds(cx, "processing-input-0");
    click(cx, "customise-tool");
    settle(cx, &view, "all follow", |studio| {
        studio
            .document
            .processing_settings
            .iter()
            .all(|a| a.follow_layer)
    });
    show_tab(cx, "layer");
    click(cx, "choose-layer-2");
    settle(cx, &view, "layer 2", |studio| {
        studio.selection.observed.targets == [shape(2)]
    });
    bounds(cx, "processing-input-0");

    // Another tool on one of the layers: nothing is offered in common.
    action(
        &handle,
        "set_tool",
        json!({"tool": "fine_blade", "layer": 2}),
    );
    settle(cx, &view, "two tools", |studio| {
        studio.document.layer_tool(2).is_blade()
    });
    cx.simulate_keystrokes("secondary-a");
    settle(cx, &view, "two tools selected", |studio| {
        studio.selection.observed.targets.len() == 3
    });
    show_tab(cx, "object");
    click(cx, "customise-tool");
    settle(cx, &view, "customised with two tools", |studio| {
        studio
            .document
            .processing_settings
            .iter()
            .all(|a| !a.follow_layer)
    });
    bounds(cx, "customise-tools-differ");
    assert!(cx.debug_bounds("blade-settings").is_none());
}

/// What is drawn after customising an object follows its layer, and an open
/// line on a layer that engraves filled areas is the one exception.
#[gpui::test]
fn drawing_after_customising_never_customises_the_new_object(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    let ids = three_on_a_layer(cx, &view);
    click_object(cx, &view, ids[0]);
    show_tab(cx, "object");
    click(cx, "customise-tool");
    click(cx, "mode-2");
    settle(cx, &view, "one cut", |studio| {
        studio
            .document
            .vector_assignment(ids[0])
            .unwrap()
            .active_operation
            == VectorOperation::Cut
    });
    draw_rectangle(cx, &view);
    settle(cx, &view, "drawn", |studio| {
        studio.document.shapes.len() == 4
            && studio.document.processing_settings[3].follow_layer
            && studio.document.cut_list().len() == 1
    });
}

/// The case of a person with a laser cut and two blade cuts: both are named
/// Cut, and each has its own place to click.
#[gpui::test]
fn two_tools_that_cut_are_apart_in_the_tree_and_each_can_be_selected(cx: &mut TestAppContext) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids: Vec<u64> = (0..4)
        .map(|i| {
            handle
                .add_rectangle(20. + 50. * i as f64, 30., 40., 20.)
                .unwrap()
        })
        .collect();
    let shape = |i: usize| T::Shape { id: ids[i] };
    let on_layer = |ids: &[T], layer: u8| {
        action(
            &handle,
            "set_targets_layer",
            json!({"targets": ids, "layer": layer}),
        )
    };
    on_layer(&[shape(1)], 2);
    on_layer(&[shape(2), shape(3)], 4);
    action(
        &handle,
        "set_layer",
        json!({"layer": 2, "operation": "cut"}),
    );
    action(
        &handle,
        "set_tool",
        json!({"tool": "fine_blade", "layer": 4}),
    );
    settle(cx, &view, "laser cut and blade cut", |studio| {
        studio.document.cut_list().len() == 3 && studio.document.layer_tool(4).is_blade()
    });
    let selected = |cx: &mut VisualTestContext, what: &str, wanted: &[T]| {
        settle(cx, &view, what, |studio| {
            let targets = &studio.selection.observed.targets;
            targets.len() == wanted.len() && wanted.iter().all(|t| targets.contains(t))
        });
    };
    // The letter of the blade's Cut takes the blade's objects and no others,
    // and then the laser's takes its own.
    click(cx, "object-work-layer-4-Cut");
    selected(cx, "both blade cuts", &[shape(2), shape(3)]);
    click(cx, "object-work-layer-2-Cut");
    selected(cx, "the laser cut", &[shape(1)]);
    click(cx, "layer-row-4");
    selected(cx, "the blade's layer", &[shape(2), shape(3)]);
    for i in 0..4 {
        click(cx, &format!("object-name-{:?}", shape(i)));
        selected(cx, "one object", &[shape(i)]);
    }
    assert!(cx.debug_bounds("object-name-layer-4-Cut").is_none());
}

/// Folding only tidies the list; the eye hides on the canvas and keeps the
/// objects out of the job, in one undo step.
#[gpui::test]
fn a_layer_folds_in_the_list_and_hides_on_the_canvas_with_two_controls(cx: &mut TestAppContext) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids: Vec<u64> = (0..3)
        .map(|i| {
            handle
                .add_rectangle(20. + 50. * i as f64, 30., 40., 20.)
                .unwrap()
        })
        .collect();
    let shape = |i: usize| T::Shape { id: ids[i] };
    action(
        &handle,
        "set_targets_layer",
        json!({"targets": [shape(1), shape(2)], "layer": 2}),
    );
    settle(cx, &view, "two layers", |studio| {
        studio.document.cut_list().len() == 2
    });
    let name = |i: usize| format!("object-name-{:?}", shape(i));
    let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    let going_out = |studio: &Studio| {
        studio
            .document
            .output_shapes(lasercraft::output::OutputScope::PRIMARY)
            .count()
    };
    let revision = handle.metadata().revision;
    click(cx, "object-expand-layer-2");
    assert!(cx.debug_bounds(leak(name(1))).is_none());
    assert!(cx.debug_bounds(leak(name(0))).is_some());
    assert_eq!(handle.metadata().revision, revision, "only the list folds");
    assert_eq!(view.read_with(cx, |studio, _| going_out(studio)), 3);

    // Picked on the canvas, an object opens its layer.
    let at = bed_point(cx, &view, (90., 40.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "picked on the canvas", |studio| {
        studio.selection.observed.targets == [shape(1)]
    });
    view.update(cx, |_, cx| cx.notify());
    bounds(cx, &name(1));

    click(cx, "object-visible-layer-2");
    settle(cx, &view, "layer hidden", |studio| {
        studio.document.is_hidden(ids[1]) && studio.document.is_hidden(ids[2])
    });
    assert_eq!(handle.metadata().revision, revision + 1);
    assert_eq!(view.read_with(cx, |studio, _| going_out(studio)), 1);
    bounds(cx, "layer-hidden-2");
    assert!(cx.debug_bounds("layer-hidden-1").is_none());
    bounds(cx, &name(1));
    cx.simulate_keystrokes("secondary-z");
    settle(cx, &view, "one undo shows both", |studio| {
        !studio.document.is_hidden(ids[1]) && !studio.document.is_hidden(ids[2])
    });
    // One hidden object is counted on its layer, and the eye hides the rest.
    click(cx, &format!("object-visible-{:?}", shape(2)));
    settle(cx, &view, "one hidden", |studio| {
        studio.document.is_hidden(ids[2]) && !studio.document.is_hidden(ids[1])
    });
    bounds(cx, "layer-hidden-2");
    click(cx, "object-visible-layer-2");
    settle(cx, &view, "all hidden", |studio| {
        studio.document.is_hidden(ids[1])
    });
    click(cx, "object-visible-layer-2");
    settle(cx, &view, "all shown", |studio| {
        studio.document.hidden_shape_ids.is_empty()
    });
}

/// A group on two layers is under both; its switches there change only what
/// is listed, a click takes the group, and moving down passes what is shown.
#[gpui::test]
fn a_group_on_two_layers_is_listed_under_each(cx: &mut TestAppContext) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids: Vec<u64> = (0..3)
        .map(|i| {
            handle
                .add_rectangle(20. + 50. * i as f64, 30., 40., 20.)
                .unwrap()
        })
        .collect();
    let shape = |i: usize| T::Shape { id: ids[i] };
    action(
        &handle,
        "set_targets_layer",
        json!({"targets": [shape(1)], "layer": 2}),
    );
    action(
        &handle,
        "group_targets",
        json!({"targets": [shape(0), shape(1)]}),
    );
    settle(cx, &view, "grouped", |studio| {
        studio.document.groups.len() == 1 && studio.document.cut_list().len() == 2
    });
    let group = T::Group {
        id: view.read_with(cx, |studio, _| studio.document.groups[0].id),
    };
    let listed = view.read_with(cx, |studio, _| {
        (studio.object_rows().iter())
            .filter(|row| row.key.target() == Some(group))
            .map(|row| row.leaves.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(listed, [vec![ids[0]], vec![ids[1]]]);
    // The first listing has the group's plain name: layer 1's.
    click(cx, &format!("object-visible-{group:?}"));
    settle(cx, &view, "the member on layer 1 is hidden", |studio| {
        studio.document.is_hidden(ids[0]) && !studio.document.is_hidden(ids[1])
    });
    bounds(cx, &format!("object-elsewhere-{group:?}"));
    click(cx, &format!("object-name-{:?}", shape(2)));
    settle(cx, &view, "the loose object", |studio| {
        studio.selection.observed.targets == [shape(2)]
    });
    click(cx, &format!("object-name-{group:?}"));
    settle(cx, &view, "the whole group", |studio| {
        studio.selection.observed.targets == [group]
    });
}

/// Ctrl+A takes the whole design, a range what is listed between two rows,
/// and an action row the objects it lists.
#[gpui::test]
fn the_tree_groups_by_action_and_ranges_follow_what_is_shown(cx: &mut TestAppContext) {
    use lasercraft::composition::SelectionTarget as T;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let ids = [0; 3].map(|_| handle.add_rectangle(20., 30., 40., 20.).unwrap());
    let shape = |i: usize| T::Shape { id: ids[i] };
    // One action: no level for it.
    settle(cx, &view, "three objects", |studio| {
        studio.document.shapes.len() == 3
    });
    assert!(cx.debug_bounds("object-name-layer-1-Score").is_none());
    action(
        &handle,
        "set_processing_mode",
        json!({"id": ids[1], "mode": "cut"}),
    );
    settle(cx, &view, "one cut", |studio| {
        (studio.object_rows().iter())
            .filter_map(|row| row.key.target())
            .eq([shape(0), shape(2), shape(1)])
    });
    let selected = |cx: &mut VisualTestContext, what: &str, wanted: &[T]| {
        settle(cx, &view, what, |studio| {
            let targets = &studio.selection.observed.targets;
            targets.len() == wanted.len() && wanted.iter().all(|t| targets.contains(t))
        });
    };
    click(cx, "object-name-layer-1-Cut");
    selected(cx, "the cut", &[shape(1)]);
    click(cx, &format!("object-name-{:?}", shape(0)));
    selected(cx, "the first", &[shape(0)]);
    let at = center(cx, &format!("object-name-{:?}", shape(2)));
    cx.simulate_click(at, Modifiers::shift());
    selected(cx, "a range without the cut", &[shape(0), shape(2)]);
    let at = center(cx, "object-name-layer-1-Cut");
    cx.simulate_click(at, Modifiers::control());
    selected(cx, "Ctrl adds the action", &[shape(0), shape(1), shape(2)]);
    view.update(cx, |studio, _| studio.clear_canvas_selection());
    selected(cx, "none", &[]);
    view.update(cx, |studio, _| {
        studio.composition_action(super::CompositionAction::SelectAll)
    });
    selected(cx, "all", &[shape(0), shape(1), shape(2)]);
    // Arrows fold, unfold and walk; a layer reached keeps the selection.
    click(cx, &format!("object-name-{:?}", shape(1)));
    selected(cx, "the cut again", &[shape(1)]);
    press(cx, "left");
    press(cx, "left");
    view.read_with(cx, |studio, _| {
        let rows = studio.object_rows();
        assert!(rows.iter().all(|row| row.key.target() != Some(shape(1))));
        assert_eq!(studio.selection.observed.targets, [shape(1)]);
    });
    press(cx, "right");
    press(cx, "down");
    selected(cx, "walked back", &[shape(1)]);
}

#[gpui::test]
fn left_rail_explains_every_control_and_star_options_sit_in_the_object_tab(
    cx: &mut TestAppContext,
) {
    let (view, cx) = open(cx, Studio::new());
    // Every rail control explains itself beside the pointer; none is a placeholder.
    // The first pointer move after opening only primes GPUI's hit test.
    cx.simulate_mouse_move(point(px(300.), px(300.)), None, Modifiers::none());
    for i in [0, 1, 2, 5, 6, 7, 8, 9, 12] {
        let at = center(cx, &format!("rail-{i}"));
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
        let hint = view.read_with(cx, |studio, _| studio.hover_hint);
        assert!(
            hint.is_some_and(|hint| !hint.contains("unavailable")),
            "rail-{i}: {hint:?}"
        );
    }
    for slot in ["rail-3", "rail-4", "rail-10", "rail-11"] {
        assert!(cx.debug_bounds(slot).is_none(), "{slot}");
    }

    // The shape menu offers only the tools that exist; Trim has its own rail button.
    click(cx, "rail-6");
    assert!(cx.debug_bounds("shape-menu-vector").is_some());
    assert!(cx.debug_bounds("shape-menu-trim").is_none());
    click(cx, "shape-menu-star");
    let from = bed_point(cx, &view, (20., 30.));
    let to = bed_point(cx, &view, (60., 70.));
    drag(cx, from, to);
    settle(cx, &view, "star drawn and its options shown", |studio| {
        studio.primitive_draft.is_some()
    });
    // Star points and inner size sit in the Object tab, right of the canvas.
    let options = bounds(cx, "primitive-parameters");
    assert!(options.origin.x > bounds(cx, "canvas-area").right() - px(1.));
}

#[gpui::test]
fn history_panel_lists_named_steps_and_jumps_to_one(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    draw_rectangle(cx, &view);
    settle(cx, &view, "two rectangles", |studio| {
        studio.document.shapes.len() == 2
    });
    let labels = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            let (_, history) = studio.history_panel.read.as_ref().unwrap();
            let labels: Vec<_> = history.steps.iter().map(|s| s.label.clone()).collect();
            (labels, history.position)
        })
    };
    let (steps, position) = labels(cx);
    assert_eq!(position, 2);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(steps.iter().all(|label| label == "Rectangle"), "{steps:?}");
    assert!(cx.debug_bounds("history-step-2").is_some());

    // Back to the original: both rectangles go, both steps stay listed.
    click(cx, "history-step-0");
    settle(cx, &view, "history jumped to the start", |studio| {
        studio.document.shapes.is_empty()
    });
    assert_eq!(labels(cx), (steps.clone(), 0));

    // And forward to the first rectangle.
    click(cx, "history-step-1");
    settle(cx, &view, "history redid one step", |studio| {
        studio.document.shapes.len() == 1
    });
    assert_eq!(labels(cx), (steps, 1));
}

/// The newest step is the top row, and the current one stays in sight in a
/// history longer than the panel.
#[gpui::test]
fn history_panel_keeps_the_last_action_in_sight(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let add = |cx: &mut VisualTestContext, count: usize| {
        handle.add_rectangle(20., 20., 10., 10.).unwrap();
        settle(cx, &view, "a step more", |studio| {
            studio.document.shapes.len() == count
                && (studio.history_panel.read.as_ref())
                    .is_some_and(|(_, history)| history.position == count)
        });
        cx.run_until_parked();
    };
    for count in 1..=60 {
        add(cx, count);
    }
    let scroll = view.read_with(cx, |studio, _| studio.history_scroll.clone());
    let in_sight = |cx: &mut VisualTestContext, id: &'static str| {
        let (row, list) = (cx.debug_bounds(id).unwrap(), scroll.bounds());
        row.top() >= list.top() && row.bottom() <= list.bottom()
    };
    assert!(in_sight(cx, "history-step-60"));
    assert!(!in_sight(cx, "history-step-0"), "longer than the panel");
    let newest = cx.debug_bounds("history-step-60").unwrap();
    let before = cx.debug_bounds("history-step-59").unwrap();
    assert!(newest.top() < before.top(), "newest first");

    // Scrolled down to read the oldest steps, the next action comes back up.
    scroll.scroll_to_bottom();
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(!in_sight(cx, "history-step-60"));
    add(cx, 61);
    assert!(in_sight(cx, "history-step-61"));

    // Undoing far back shows the step gone to.
    action(&handle, "set_history_position", json!({"position": 2}));
    settle(cx, &view, "gone back", |studio| {
        studio.document.shapes.len() == 2
            && (studio.history_panel.read.as_ref())
                .is_some_and(|(_, history)| history.position == 2)
    });
    cx.run_until_parked();
    assert!(in_sight(cx, "history-step-2"));
}

/// Clicks on the outline add tabs, clicks on tabs remove them, and Escape or
/// another tool ends placing them.
#[gpui::test]
fn cut_tabs_are_placed_and_removed_on_the_canvas(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(1400.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.add_rectangle(20., 20., 80., 60.).unwrap();
    let targets = json!([{"kind":"shape","id":id}]);
    action(
        &handle,
        "set_targets_processing_mode",
        json!({"targets":targets,"mode":"cut"}),
    );
    action(
        &handle,
        "select_targets",
        json!({"targets":targets,"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
            && studio.document.vector_assignment(id).is_ok()
    });
    click(cx, "panel-tab-layer");
    assert!(cx.debug_bounds("cut-option-tabs-place").is_none());
    click(cx, "cut-option-tabs");
    settle(cx, &view, "tabs on", |studio| {
        studio
            .document
            .vector_assignment(id)
            .is_ok_and(|a| a.cut.settings.cut_options.tabs_enabled)
    });
    click(cx, "cut-option-tabs-holes");
    settle(cx, &view, "no tabs in holes", |studio| {
        let a = studio.document.vector_assignment(id).unwrap();
        a.cut.settings.cut_options.tabs_skip_holes
    });
    click(cx, "cut-option-tabs-place");
    let placed = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            let document = studio.handle.document();
            let shape = document.shapes.iter().find(|s| s.id() == id).unwrap();
            let tabs = &document.vector_assignment(id).unwrap().hand_tabs;
            lasercraft::hand_tabs::positions(shape, tabs)
        })
    };
    let press = |cx: &mut VisualTestContext, at: (f32, f32)| {
        let at = bed_point(cx, &view, at);
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };
    press(cx, (50., 20.));
    press(cx, (100., 50.));
    let tabs = placed(cx);
    assert_eq!(tabs.len(), 2, "{tabs:?}");
    assert!((tabs[0].x - 50.).abs() < 1. && (tabs[0].y - 20.).abs() < 1e-6);
    assert!((tabs[1].x - 100.).abs() < 1e-6 && (tabs[1].y - 50.).abs() < 1.);
    // Inside the object nothing is placed, and the object stays selected.
    press(cx, (60., 50.));
    assert_eq!(placed(cx).len(), 2);
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Click on a closed outline of the selected object"
        );
        assert_eq!(studio.selection.observed.targets.len(), 1);
    });
    press(cx, (50., 20.));
    assert_eq!(placed(cx), [tabs[1]]);
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |studio, _| studio.placing_tabs().is_none()));
    // Placing again, then another tool: the canvas is free for drawing.
    click(cx, "cut-option-tabs-place");
    assert!(view.read_with(cx, |studio, _| {
        studio
            .placing_tabs()
            .is_some_and(|(placing, _)| placing == id)
    }));
    view.update(cx, |studio, _| studio.change_draw_tool(Tool::Rectangle));
    assert!(view.read_with(cx, |studio, _| studio.placing_tabs().is_none()));
    view.update(cx, |studio, _| studio.change_draw_tool(Tool::Select));
    click(cx, "cut-option-tabs-clear");
    settle(cx, &view, "tabs removed", |studio| {
        let a = studio.document.vector_assignment(id).unwrap();
        a.hand_tabs.is_empty()
    });
    action(&handle, "undo", json!({}));
    assert_eq!(placed(cx).len(), 1);
}

/// Opens the node editor on a rectangle, then changes tool or sheet.
fn node_editing_ends(cx: &mut TestAppContext, switch_tool: bool) {
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.add_rectangle(20., 20., 40., 20.).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    click(cx, "path-edit-nodes");
    assert!(view.read_with(cx, |studio, _| studio.pen.edit.is_some()));
    if switch_tool {
        view.update(cx, |studio, _| studio.change_draw_tool(Tool::Rectangle));
        assert!(view.read_with(cx, |studio, _| studio.pen.edit.is_none()));
    } else {
        action(&handle, "add_sheet", json!({}));
        settle(cx, &view, "another sheet", |studio| {
            studio.pen.edit.is_none()
        });
    }
}
#[gpui::test]
fn another_tool_ends_node_editing(cx: &mut TestAppContext) {
    node_editing_ends(cx, true);
}
#[gpui::test]
fn another_sheet_ends_node_editing(cx: &mut TestAppContext) {
    node_editing_ends(cx, false);
}

/// The measured gap becomes a kerf offset on a Cut layer and in an own
/// material, whose other settings stay.
#[gpui::test]
fn the_object_tab_scales_power_and_the_object_list_shows_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let a = handle.add_rectangle(20., 20., 20., 20.).unwrap();
    let b = handle.add_rectangle(60., 20., 20., 20.).unwrap();
    let select = |cx: &mut VisualTestContext, ids: &[u64]| {
        let targets: Vec<_> = ids
            .iter()
            .map(|id| json!({"kind":"shape","id":id}))
            .collect();
        action(
            &handle,
            "select_targets",
            json!({"targets":targets,"change":"replace"}),
        );
        let epoch = handle.editor().vector.selection_epoch;
        settle(cx, &view, "selected", |s| {
            s.selection.observed.targets.len() == ids.len() && s.selection.observed.epoch == epoch
        });
    };
    let scale = |cx: &mut VisualTestContext, value: &str| {
        click(cx, "power-scale");
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, cx| {
            let field = s.power_scale_field.as_ref().unwrap();
            field.input.read(cx).value().to_string()
        })
    };
    let badge: &'static str = format!("object-power-Shape {{ id: {b} }}").leak();
    select(cx, &[b]);
    assert_eq!(shown(cx), "100");
    assert!(cx.debug_bounds(badge).is_none());
    scale(cx, "80%");
    settle(cx, &view, "scaled", |s| s.document.power_scale(b) == 80.);
    assert_eq!(shown(cx), "80");
    bounds(cx, badge);
    // Leaving the field as it is, or typing nonsense, changes nothing.
    let revision = handle.metadata().revision;
    scale(cx, "80");
    scale(cx, "0");
    view.read_with(cx, |s, _| {
        assert_eq!(s.message, "Enter a power scale from 1 to 200%");
    });
    assert_eq!(handle.metadata().revision, revision);
    // Objects that differ show nothing until one value is typed for both.
    select(cx, &[a, b]);
    assert_eq!(shown(cx), "");
    scale(cx, "120");
    settle(cx, &view, "both scaled", |s| {
        [a, b].map(|id| s.document.power_scale(id)) == [120.; 2]
    });
    scale(cx, "100");
    settle(cx, &view, "scale off", |s| {
        s.document.power_scales.is_empty()
    });
    assert!(cx.debug_bounds(badge).is_none());
}

#[gpui::test]
fn a_measured_gap_sets_the_kerf_offset(cx: &mut TestAppContext) {
    use lasercraft::generators::Generator;
    let (view, cx) = open(cx, Studio::new());
    // A laptop's window: the whole dialog must fit.
    cx.simulate_resize(size(px(1280.), px(760.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let score =
        json!({"operation":"score","settings":{"power_percent":12,"speed_mm_s":200,"passes":1}});
    let cut = json!({"operation":"cut","settings":{"power_percent":80,"speed_mm_s":6,"passes":2}});
    for (name, settings, other) in [("Card", &score, json!([])), ("Birch", &score, json!([cut]))] {
        action(
            &handle,
            "save_user_recipe",
            json!({"details":{"name":name,"material":name},"settings":settings,"other_settings":other}),
        );
    }
    click(cx, "rail-9");
    click(cx, "applications-kerf-test");
    click(cx, "generator-create");
    settle(cx, &view, "strips added", |studio| {
        studio.generator.is_none() && studio.document.shapes.len() == 2
    });
    let strips = handle.document().shapes[0].id();
    let id = handle.add_rectangle(20., 20., 20., 20.).unwrap();
    action(
        &handle,
        "set_targets_processing_mode",
        json!({"targets":[{"kind":"shape","id":id}],"mode":"cut"}),
    );
    settle(cx, &view, "square drawn", |studio| {
        studio.document.shapes.len() == 3
            && studio.metadata.revision == studio.handle.metadata().revision
    });
    click(cx, "rail-9");
    click(cx, "applications-kerf-test");
    settle(cx, &view, "materials with a Cut", |studio| {
        let dialog = studio.generator.as_ref().unwrap();
        dialog.kerf.as_ref().unwrap().materials.len() == 1
    });
    assert!(cx.debug_bounds("kerf-result").is_none());
    type_into(cx, &[("kerf-gap", "25")]);
    assert!(cx.debug_bounds("kerf-result").is_none(), "2.5 mm of kerf");
    type_into(cx, &[("kerf-gap", "1.8")]);
    bounds(cx, "kerf-result");
    let layer = handle.document().vector_assignment(id).unwrap().layer;
    action(
        &handle,
        "set_layer",
        json!({"layer":layer,"name":"Outside"}),
    );
    settle(cx, &view, "layer named", |studio| {
        studio.document.layer_title(layer) == "Outside"
            && studio.metadata.revision == studio.handle.metadata().revision
    });
    let notice = |studio: &Studio| {
        let kerf = studio.generator.as_ref()?.kerf.as_ref()?;
        kerf.notice.clone()
    };
    click(cx, &format!("kerf-layer-{layer}"));
    settle(cx, &view, "layer set", |studio| notice(studio).is_some());
    assert_eq!(
        view.read_with(cx, |studio, _| notice(studio)).unwrap(),
        Ok("Kerf offset 0.09 mm set on Outside".into())
    );
    let options = |id| {
        let document = handle.document();
        let cut = &document.vector_assignment(id).unwrap().cut;
        (
            cut.settings.cut_options.kerf_enabled,
            cut.settings.cut_options.kerf_distance_mm,
        )
    };
    assert_eq!(options(id), (true, 0.09));
    assert!(!options(strips).0, "the test itself keeps no offset");
    click(cx, "kerf-material-2");
    let birch = Some(Ok("Kerf offset 0.09 mm set on Birch".into()));
    settle(cx, &view, "material set", |studio| notice(studio) == birch);
    // The confirmation stays while the field's cursor blinks.
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
    assert_eq!(view.read_with(cx, |studio, _| notice(studio)), birch);
    let recipes = action(&handle, "user_recipes", json!({}))["recipes"].clone();
    let birch = recipes
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == 2)
        .unwrap()
        .clone();
    assert_eq!(birch["process"]["settings"]["power_percent"], 12.);
    let saved = &birch["other_processes"][0]["settings"];
    assert_eq!(saved["power_percent"], 80.);
    assert_eq!(saved["passes"], 2);
    assert_eq!(saved["cut_options"]["kerf_enabled"], true);
    assert_eq!(saved["cut_options"]["kerf_distance_mm"], 0.09);
    for part in ["generator-field-0", "kerf-notice", "generator-create"] {
        let shown = bounds(cx, part);
        assert!(
            shown.top() >= px(0.) && shown.bottom() <= px(760.),
            "{part} {shown:?}"
        );
    }
    // A slot test then opens with the whole kerf.
    click(cx, "generator-cancel");
    click(cx, "rail-9");
    click(cx, "applications-slot-test");
    view.read_with(cx, |studio, _| {
        let dialog = studio.generator.as_ref().unwrap();
        let Generator::SlotTest(p) = &dialog.generator else {
            panic!("{:?}", dialog.generator);
        };
        assert_eq!(p.kerf_mm, 0.18);
    });
    click(cx, "generator-create");
    settle(cx, &view, "slots added", |studio| {
        studio.generator.is_none() && studio.document.shapes.len() == 5
    });
}

/// Two test squares, a Cut and an image, end up in one own material with the
/// settings that were burned.
#[gpui::test]
fn test_squares_are_saved_in_one_material(cx: &mut TestAppContext) {
    use lasercraft::material_test::{MaterialTestGrid, TestOperation};
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1600.), px(1400.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let grid = |cx: &mut VisualTestContext, operation| {
        let count = handle.document().shapes.len();
        let mut grid = MaterialTestGrid {
            operation,
            ..Default::default()
        };
        grid.columns.count = 2;
        grid.rows.count = 2;
        let epoch = handle.editor_snapshot().1.selection_epoch;
        let position = json!({"x":20,"y":if count == 0 { 20 } else { 120 }});
        action(
            &handle,
            "create_material_test_grid",
            json!({"grid":grid,"position":position,"expected_selection_epoch":epoch}),
        );
        settle(cx, &view, "grid added", |studio| {
            studio.document.shapes.len() > count
                && studio.selection.observed.targets.len() == studio.document.shapes.len() - count
        });
        handle.document().shapes[count].id()
    };
    let pick = |cx: &mut VisualTestContext, id: u64| {
        action(
            &handle,
            "select_targets",
            json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
        );
        settle(cx, &view, "square selected", |studio| {
            studio.selection.observed.targets
                == [lasercraft::composition::SelectionTarget::Shape { id }]
        });
        click(cx, "panel-tab-object");
        click(cx, "save-recipe");
    };
    let recipes = || action(&handle, "user_recipes", json!({}))["recipes"].clone();

    // Two squares have no single settings to save.
    let first = grid(cx, TestOperation::Cut);
    let two = json!([{"kind":"shape","id":first},{"kind":"shape","id":first + 1}]);
    action(
        &handle,
        "select_targets",
        json!({"targets":two,"change":"replace"}),
    );
    settle(cx, &view, "two squares selected", |studio| {
        studio.selection.observed.targets.len() == 2
    });
    click(cx, "panel-tab-object");
    // One of them has the layer's settings until it is customised too.
    click(cx, "customise-tool");
    settle(cx, &view, "two customised squares", |studio| {
        studio
            .selection_customised()
            .is_some_and(|c| (c.own, c.of) == (2, 2))
    });
    click(cx, "save-recipe");
    view.read_with(cx, |studio, _| {
        assert!(studio.recipe_form.is_none());
        assert_eq!(
            studio.message,
            "The selected objects have different settings; select one object"
        );
    });
    // Top row, right column: 100 % at 300 mm/s.
    pick(cx, first + 1);
    click(cx, "recipe-field-0");
    cx.simulate_input("Birch");
    click(cx, "recipe-field-1");
    cx.simulate_input("Birch");
    click(cx, "recipe-form-save");
    settle(cx, &view, "new material", |studio| {
        studio.recipe_form.is_none()
    });
    let saved = recipes();
    assert_eq!(saved.as_array().unwrap().len(), 1);
    assert_eq!(saved[0]["process"]["operation"], "cut");
    assert_eq!(saved[0]["process"]["settings"]["power_percent"], 100.);
    assert_eq!(saved[0]["process"]["settings"]["speed_mm_s"], 300.);

    // An image square joins that material.
    let image = grid(cx, TestOperation::Bitmap);
    let effect = |studio: &Studio| studio.recipe_form.as_ref().and_then(|f| f.effect());
    let into_birch = |cx: &mut VisualTestContext| {
        settle(cx, &view, "materials listed", |studio| {
            studio
                .recipe_form
                .as_ref()
                .is_some_and(|form| form.materials.len() == 1)
        });
        click(cx, "recipe-into-1");
        assert!(cx.debug_bounds("recipe-field-0").is_none());
        bounds(cx, "recipe-into-effect");
    };
    pick(cx, image + 2);
    into_birch(cx);
    assert_eq!(
        view.read_with(cx, |studio, _| effect(studio)).unwrap(),
        "Adds this process; the material's other processes stay."
    );
    click(cx, "recipe-form-save");
    settle(cx, &view, "image added", |studio| {
        studio.recipe_form.is_none()
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.message.clone()),
        "Saved in Birch"
    );
    // A second Cut square, bottom left, replaces the first one's settings only.
    pick(cx, first + 2);
    into_birch(cx);
    assert_eq!(
        view.read_with(cx, |studio, _| effect(studio)).unwrap(),
        "Replaces Cut · 100 % · 300 mm/s · 1 pass. Its other processes stay."
    );
    click(cx, "recipe-form-save");
    settle(cx, &view, "cut replaced", |studio| {
        studio.recipe_form.is_none()
    });
    let saved = recipes();
    assert_eq!(saved.as_array().unwrap().len(), 1);
    assert_eq!(saved[0]["process"]["settings"]["power_percent"], 10.);
    assert_eq!(saved[0]["process"]["settings"]["speed_mm_s"], 10.);
    let others = saved[0]["other_processes"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["operation"], "bitmap");
    assert_eq!(others[0]["settings"]["power_percent"], 10.);
}

#[gpui::test]
fn saved_recipes_are_saved_starred_edited_applied_and_deleted(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    let targets = json!([{"kind":"shape","id":id}]);
    let cut_power = |studio: &Studio| {
        studio
            .document
            .vector_assignment(id)
            .ok()
            .filter(|b| b.active_operation == lasercraft::material_context::VectorOperation::Cut)
            .map(|b| b.cut.settings.power_percent)
    };
    action(
        &handle,
        "set_targets_processing_mode",
        json!({"targets":targets,"mode":"cut"}),
    );
    let set_power = |power: f64| {
        action(
            &handle,
            "set_targets_process_settings",
            json!({"targets":targets,"mode":"cut","settings":{"power_percent":power,"speed_mm_s":6,"passes":2}}),
        );
    };
    set_power(37.);
    settle(cx, &view, "cut at 37 %", |studio| {
        cut_power(studio) == Some(37.)
    });

    // Escape closes the form without touching the artwork.
    click(cx, "save-recipe");
    assert!(view.read_with(cx, |studio, _| studio.recipe_form.is_some()));
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |studio, _| studio.recipe_form.is_none()));
    assert_eq!(handle.document().shapes.len(), 1);

    // A save is refused once the settings changed after the form opened.
    click(cx, "save-recipe");
    set_power(38.);
    settle(cx, &view, "cut at 38 %", |studio| {
        cut_power(studio) == Some(38.)
    });
    click(cx, "recipe-field-0");
    cx.simulate_input("Stale");
    click(cx, "recipe-form-save");
    settle(cx, &view, "stale save refused", |studio| {
        studio
            .recipe_form
            .as_ref()
            .is_some_and(|form| !form.pending && form.error.is_some())
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio
            .recipe_form
            .as_ref()
            .unwrap()
            .error
            .clone()),
        Some(
            "The artwork changed after this form opened. Cancel, then save the recipe again."
                .into()
        )
    );
    click(cx, "recipe-form-cancel");
    set_power(37.);
    settle(cx, &view, "cut at 37 % again", |studio| {
        studio.recipe_form.is_none() && cut_power(studio) == Some(37.)
    });

    click(cx, "save-recipe");
    for (field, value) in [(0, "Birch cut"), (1, "Birch plywood"), (2, "3")] {
        click(cx, &format!("recipe-field-{field}"));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
    click(cx, "recipe-form-save");
    settle(cx, &view, "recipe saved", |studio| {
        studio.recipe_form.is_none()
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.message.clone()),
        "Recipe saved in My materials"
    );

    set_power(80.);
    settle(cx, &view, "cut at 80 %", |studio| {
        cut_power(studio) == Some(80.)
    });
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "material library open", |studio| {
        studio.material.origin.is_some() && !studio.material.opening
    });
    // The owner's recipes need no catalogue.
    click(cx, "material-my-recipes");
    settle(cx, &view, "my recipes listed", |studio| {
        studio.material.user_recipes.len() == 1
    });
    assert_eq!(
        view.read_with(cx, |studio, _| {
            super::recipe_ui::recipe_subtitle(&studio.material.user_recipes[0])
        }),
        "Birch plywood · 3 mm · Cut · 37 % · 6 mm/s · 2 passes"
    );
    click(cx, "user-recipe-star-1");
    settle(cx, &view, "starred", |studio| {
        studio.material.user_recipes[0]["favourite"] == true
    });
    click(cx, "material-favourites");
    settle(cx, &view, "favourites listed", |studio| {
        studio.material.user_view == Some(true) && studio.material.user_recipes.len() == 1
    });

    click(cx, "user-recipe-edit-1");
    click(cx, "recipe-field-0");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("Birch 3 mm cut");
    click(cx, "recipe-form-save");
    settle(cx, &view, "recipe renamed", |studio| {
        studio.recipe_form.is_none()
            && studio.material.user_recipes[0]["details"]["name"] == "Birch 3 mm cut"
    });

    click(cx, "user-recipe-apply-1");
    settle(cx, &view, "recipe applied", |studio| {
        !studio.material.open && cut_power(studio) == Some(37.)
    });
    assert_eq!(
        view.read_with(cx, |studio, _| studio.message.clone()),
        "Recipe applied"
    );

    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "material library open again", |studio| {
        studio.material.origin.is_some() && !studio.material.opening
    });
    click(cx, "material-my-recipes");
    settle(cx, &view, "my recipes listed again", |studio| {
        studio.material.user_recipes.len() == 1
    });
    click(cx, "user-recipe-delete-1");
    settle(cx, &view, "recipe deleted", |studio| {
        studio.material.user_recipes.is_empty()
    });
    bounds(cx, "user-recipes-empty");
}

#[gpui::test]
fn a_starred_catalogue_variant_opens_selected_without_applying(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    // Birch 1137 gains a second supported cutting setting; star it.
    let mut catalogue: serde_json::Value = serde_json::from_str(include_str!(
        "../crates/model/assets/materials/starter-m1-ultra-20w.json"
    ))
    .unwrap();
    let starred = 1087999;
    let paras = catalogue["materials"][0]["raw_detail"]["machineParas"]
        .as_array_mut()
        .unwrap();
    let mut second = paras.iter().find(|p| p["id"] == 1087248).unwrap().clone();
    second["id"] = json!(starred);
    paras.push(second);
    // Without Score settings, so only Engrave and Cut can be chosen.
    paras.retain(|p| p["processingType"]["code"] != "VECTOR_ENGRAVING");
    let count = paras.len();
    catalogue["provenance"]["recipe_count"] = json!(count);
    let path =
        std::env::temp_dir().join(format!("lasercraft-ui-starred-{}.json", std::process::id()));
    std::fs::write(&path, catalogue.to_string()).unwrap();
    action(&handle, "load_material_catalogue", json!({"path":path}));
    let _ = std::fs::remove_file(&path);
    action(
        &handle,
        "set_recipe_favourite",
        json!({"recipe":{"kind":"catalogue","material_id":1137,"variant_id":starred},"favourite":true}),
    );
    let revision = handle.metadata().revision;
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "material library open", |studio| {
        studio.material.origin.is_some() && !studio.material.opening
    });
    click(cx, "material-favourites");
    settle(cx, &view, "favourites listed", |studio| {
        studio.material.catalogue_favourites.len() == 1
    });
    click(cx, "catalogue-favourite-0");
    settle(cx, &view, "starred setting selected", |studio| {
        studio.material.material_id == Some(1137)
            && !studio.material.busy
            && studio
                .material
                .choices
                .iter()
                .any(|c| c.variant_id == starred)
    });
    view.read_with(cx, |studio, _| {
        assert!(studio.material.open);
        assert!(!studio.material.applying);
        assert_eq!(studio.material.choices.len(), 1);
        assert!(
            studio.material.recipes.iter().any(|r| r["id"] == 1087248),
            "the default cutting setting is listed too"
        );
    });
    settle(cx, &view, "Apply available", |studio| {
        studio
            .material
            .ready_to_apply(studio.material_origin_current())
    });
    assert_eq!(handle.metadata().revision, revision, "nothing applied");
}

#[gpui::test]
fn saved_recipe_apply_is_refused_after_the_document_changes(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    let targets = json!([{"kind":"shape","id":id}]);
    let set_power = |power: f64| {
        action(
            &handle,
            "set_targets_process_settings",
            json!({"targets":targets,"mode":"cut","settings":{"power_percent":power,"speed_mm_s":6,"passes":2}}),
        );
    };
    action(
        &handle,
        "set_targets_processing_mode",
        json!({"targets":targets,"mode":"cut"}),
    );
    set_power(37.);
    action(
        &handle,
        "save_user_recipe",
        json!({"details":{"name":"Birch cut","material":"Birch plywood","thickness_mm":3},"targets":targets}),
    );
    let revision = handle.metadata().revision;
    settle(cx, &view, "settings observed", |studio| {
        studio.metadata.revision == revision
    });
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "material library open", |studio| {
        studio.material.origin.is_some() && !studio.material.opening
    });
    click(cx, "material-my-recipes");
    settle(cx, &view, "my recipes listed", |studio| {
        studio.material.user_recipes.len() == 1
    });
    // Another client edits the artwork while the browser is open.
    set_power(80.);
    let revision = handle.metadata().revision;
    settle(cx, &view, "edit observed", |studio| {
        studio.metadata.revision == revision
    });
    click(cx, "user-recipe-apply-1");
    cx.run_until_parked();
    view.read_with(cx, |studio, _| {
        assert!(studio.material.open && !studio.material.applying);
        assert_eq!(
            studio.material.message,
            "Document or selection changed; close and reopen Material"
        );
    });
    assert_eq!(handle.metadata().revision, revision, "nothing applied");
}

#[gpui::test]
fn the_automatically_selected_catalogue_settings_can_be_starred(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    action(
        &handle,
        "load_material_catalogue",
        json!({"path":concat!(env!("CARGO_MANIFEST_DIR"), "/crates/model/assets/materials/starter-m1-ultra-20w.json")}),
    );
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "materials listed", |studio| {
        !studio.material.opening && !studio.material.busy && !studio.material.materials.is_empty()
    });
    // The selected material's settings are listed with stars.
    click(cx, "material-1137");
    settle(cx, &view, "settings listed", |studio| {
        studio.material.material_id == Some(1137)
            && !studio.material.busy
            && !studio.material.default_variants().is_empty()
    });
    let (index, variant) = view.read_with(cx, |studio, _| {
        let (_, _, index) = studio.material.default_variants()[0];
        (index, studio.material.recipes[index]["id"].clone())
    });
    click(cx, &format!("material-variant-star-{index}"));
    settle(cx, &view, "starred", |studio| {
        studio.material.recipes[index]["favourite"] == true
    });
    click(cx, "material-favourites");
    settle(cx, &view, "favourite listed", |studio| {
        studio.material.catalogue_favourites.len() == 1
            && studio.material.catalogue_favourites[0]["variant_id"] == variant
    });
    bounds(cx, "catalogue-favourite-0");
}

/// Types `values` into the elements with these selectors.
fn type_into(cx: &mut VisualTestContext, values: &[(&str, &str)]) {
    for (selector, value) in values {
        click(cx, selector);
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }
}

/// Add Material saves one material with settings for several processes; it is
/// listed, edited and applied as a whole.
#[gpui::test]
fn a_material_is_added_edited_and_applied(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "material library open", |studio| {
        studio.material.origin.is_some() && !studio.material.opening && !studio.material.busy
    });
    let form_error = |studio: &Studio| studio.recipe_form.as_ref().unwrap().error.clone();
    click(cx, "material-add");
    type_into(
        cx,
        &[("recipe-field-0", "Wood 4 mm"), ("recipe-field-2", "4")],
    );
    click(cx, "recipe-form-save");
    assert_eq!(
        view.read_with(cx, |studio, _| form_error(studio))
            .as_deref(),
        Some("Enter the settings of at least one process")
    );
    type_into(cx, &[("recipe-score-0", "60"), ("recipe-score-1", "90")]);
    click(cx, "recipe-form-save");
    assert_eq!(
        view.read_with(cx, |studio, _| form_error(studio))
            .as_deref(),
        Some("Score: enter a number for Passes")
    );
    type_into(
        cx,
        &[
            ("recipe-score-2", "1"),
            ("recipe-fill-0", "40"),
            ("recipe-fill-1", "180"),
            ("recipe-fill-2", "1"),
            ("recipe-fill-3", "120"),
            ("recipe-cut-0", "95"),
            ("recipe-cut-1", "3"),
            ("recipe-cut-2", "2"),
        ],
    );
    click(cx, "recipe-form-save");
    settle(cx, &view, "material listed", |studio| {
        studio.recipe_form.is_none()
            && studio.material.user_view == Some(false)
            && studio.material.user_recipes.len() == 1
    });

    // Editing shows every process and keeps the ones left alone.
    click(cx, "user-recipe-edit-1");
    type_into(cx, &[("recipe-cut-1", "3.5")]);
    click(cx, "recipe-form-save");
    settle(cx, &view, "material edited", |studio| {
        studio.recipe_form.is_none()
            && studio.material.user_recipes[0]["other_processes"][1]["settings"]["speed_mm_s"]
                == 3.5
    });

    // Clicking the card selects it and shows its settings; Apply uses them.
    let active = handle
        .document()
        .vector_assignment(id)
        .unwrap()
        .active_operation;
    let revision = handle.metadata().revision;
    click(cx, "user-recipe-1");
    view.read_with(cx, |studio, _| {
        let selected = studio.material.selected_user_recipe().unwrap();
        assert_eq!(selected["details"]["name"], "Wood 4 mm");
        assert!(studio.material.open);
    });
    assert_eq!(handle.metadata().revision, revision);
    click(cx, "user-recipe-panel-edit");
    click(cx, "recipe-form-cancel");
    click(cx, "user-recipe-panel-apply");
    settle(cx, &view, "applied", |studio| !studio.material.open);
    let document = handle.document();
    let assignment = document.vector_assignment(id).unwrap();
    let (score, fill, cut) = (
        assignment.score.settings,
        &assignment.fill.settings,
        assignment.cut.settings,
    );
    assert_eq!(assignment.active_operation, active);
    assert_eq!((score.power_percent, score.speed_mm_s), (60., 90.));
    assert_eq!((fill.power_percent, fill.density_lines_per_cm), (40., 120));
    assert_eq!(
        (cut.power_percent, cut.speed_mm_s, cut.passes),
        (95., 3.5, 2)
    );
    action(&handle, "undo", json!({}));
    let document = handle.document();
    let undone = document.vector_assignment(id).unwrap();
    assert_ne!(undone.cut.settings, cut, "one Undo step");
}

/// Without a machine, the Material window keeps the laser module the design
/// already uses. It states the module and offers no choice.
#[gpui::test]
fn material_window_states_the_laser_module_without_a_choice(cx: &mut TestAppContext) {
    use lasercraft::material_context::LaserModule;
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "load_material_catalogue",
        json!({"path":concat!(env!("CARGO_MANIFEST_DIR"), "/crates/model/assets/materials/starter-m1-ultra-20w.json")}),
    );
    let page = action(
        &handle,
        "material_recipes",
        json!({"material_id":1137,"offset":0,"limit":20}),
    );
    let scope = lasercraft::output::OutputScope::PRIMARY;
    let state = action(&handle, "canvas_material_state", json!({"scope":scope}));
    action(
        &handle,
        "apply_canvas_material",
        json!({"scope":scope,"material_choice":{"kind":"catalogue","material_id":1137},
            "explicit_variants":[],"laser_power_code":"10",
            "expected_catalogue_sha256":page["snapshot_sha256"],
            "expected_selection_epoch":state["selection_epoch"],
            "expected_context_fingerprint":state["context_fingerprint"]}),
    );
    let revision = handle.metadata().revision;
    settle(cx, &view, "material observed", |studio| {
        studio.metadata.revision == revision
    });
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "material restored", |studio| {
        studio
            .material
            .ready_to_apply(studio.material_origin_current())
            && studio.material.material_id == Some(1137)
    });
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.material.module, LaserModule::W10);
    });
    bounds(cx, "material-module");
    bounds(cx, "material-library-update");
    // The owner's version starts from the 10 W setting and keeps its changes.
    click(cx, "material-derive");
    type_into(
        cx,
        &[("recipe-field-0", "My birch"), ("recipe-cut-0", "95")],
    );
    click(cx, "recipe-form-save");
    settle(cx, &view, "own version saved", |studio| {
        studio.recipe_form.is_none()
    });
    let saved = action(&handle, "user_recipes", json!({}));
    let saved = &saved["recipes"][0];
    assert_eq!(saved["details"]["name"], "My birch");
    assert_eq!(saved["details"]["thickness_mm"], 3.);
    let numbers = |process: &serde_json::Value| {
        let settings = &process["settings"];
        json!([
            process["operation"],
            settings["power_percent"],
            settings["speed_mm_s"],
            settings["passes"]
        ])
    };
    assert_eq!(
        [
            numbers(&saved["process"]),
            numbers(&saved["other_processes"][0]),
            numbers(&saved["other_processes"][1])
        ],
        [
            json!(["score", 70., 75., 1]),
            json!(["fill", 80., 200., 1]),
            json!(["cut", 95., 4., 2])
        ]
    );
    assert_eq!(
        action(
            &handle,
            "material_recipes",
            json!({"material_id":1137,"offset":0,"limit":20})
        )["recipes"],
        page["recipes"],
        "the xTool settings stay as they were"
    );
    // The new material is shown; back in the list, xTool's can be applied.
    view.update(cx, |studio, cx| {
        let selected = studio.material.selected_user_recipe().unwrap();
        assert_eq!(selected["details"]["name"], "My birch");
        studio.material.user_view = None;
        cx.notify();
    });
    click(cx, "material-apply");
    settle(cx, &view, "applied", |studio| !studio.material.open);
    let document = handle.document();
    let settings = document.vector_assignment(id).unwrap().score.settings;
    assert_eq!((settings.power_percent, settings.speed_mm_s), (70., 75.));
}

/// The Material window says which laser its settings are for and how it is
/// known: never seen, fitted now, or last seen with the machine off.
#[gpui::test]
fn material_window_says_how_the_laser_is_known(cx: &mut TestAppContext) {
    let (machine, port, output) = peer::simulator("ui-last-laser");
    let bridge = peer::unverified_device::UnverifiedDevice::start().unwrap();
    let owner = SessionOwner::new_with_preferences(output.join("preferences.json")).unwrap();
    let handle = owner.client();
    let (view, cx) = open(cx, Studio::new_with_handle_mode(false, owner, true));
    let connect = |driving: u64, cx: &mut VisualTestContext| {
        let head = json!({"driving":driving,"drived":41,"drivingLock":1,"drivingError":0});
        peer::operator(port, json!({"action":"head","value":head}));
        peer::connect(&handle);
        peer::idle(&handle);
        cx.run_until_parked();
    };
    let disconnect = |cx: &mut VisualTestContext| {
        action(&handle, "disconnect_device", json!({}));
        settle(cx, &view, "disconnected", |studio| {
            studio.handle.device().connection.state == ConnectionState::Disconnected
        });
    };
    let says = |text: &str, cx: &mut VisualTestContext| {
        settle(cx, &view, "free", |s| s.selection_blocker().is_none());
        view.update(cx, |studio, cx| studio.open_materials(cx));
        settle(cx, &view, "materials", |studio| {
            studio.material.open && !studio.material.opening && !studio.material.busy
        });
        bounds(cx, "material-module");
        view.update(cx, |studio, _| {
            let said = studio.material_module_text();
            assert!(said.starts_with(text), "{said}");
            studio.material.open = false;
        });
    };
    says(
        "Settings for the 20 W laser. To use those of your laser",
        cx,
    );
    connect(31, cx);
    says("Settings for the 20 W laser. Lasercraft does not know", cx);
    disconnect(cx);
    says("Settings for the 20 W laser. Lasercraft does not know", cx);
    connect(15, cx);
    says("Settings for your 10 W laser.", cx);
    disconnect(cx);
    says("Settings for your 10 W laser, seen the last time", cx);
    connect(31, cx);
    says("Settings for your 10 W laser, seen the last time", cx);
    let notes =
        |cx: &mut VisualTestContext| view.read_with(cx, |studio, _| studio.my_machine_notes());
    assert!(notes(cx).is_empty(), "no list yet");
    action(&handle, "set_my_machine", json!({"items":["laser_20w"]}));
    assert_eq!(
        notes(cx),
        ["On the machine but not ticked in My machine: Inkjet module."]
    );
    says("Settings for your 20 W laser, the one ticked", cx);
    disconnect(cx);
    connect(15, cx);
    says("Settings for your 10 W laser.", cx);
    assert_eq!(
        notes(cx),
        [
            "The machine has the 10 W laser, but 20 W is ticked in My machine. The settings are those of the laser fitted."
        ]
    );
    drop(view);
    drop(bridge);
    drop(machine);
    let _ = std::fs::remove_dir_all(output);
}

/// The attended session: the canvas material was another material while the
/// artwork had a Birch recipe. Material says before Apply, and the editor
/// after it, that the Birch recipe gives way; the measured Distance stays.
#[gpui::test]
fn applying_a_material_says_what_it_changes_and_keeps_the_distance(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "load_material_catalogue",
        json!({"path":concat!(env!("CARGO_MANIFEST_DIR"), "/crates/model/assets/materials/starter-m1-ultra-20w.json")}),
    );
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "materials listed", |studio| {
        !studio.material.opening && !studio.material.busy && !studio.material.materials.is_empty()
    });
    // Selecting shows the settings and changes nothing until Apply.
    let revision = handle.metadata().revision;
    click(cx, "material-900001");
    settle(cx, &view, "MDF selected", |studio| {
        studio.material.material_id == Some(900001)
            && studio
                .material
                .ready_to_apply(studio.material_origin_current())
    });
    assert!(view.read_with(cx, |studio, _| studio.material.open));
    assert_eq!(handle.metadata().revision, revision);
    click(cx, "material-apply");
    settle(cx, &view, "MDF applied", |studio| !studio.material.open);
    // The artwork gets Birch's Cut recipe from the library.
    let page = action(
        &handle,
        "material_recipes",
        json!({"material_id":1137,"offset":0,"limit":20}),
    );
    let cut = page["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| {
            r["key"]["processing_type"] == "VECTOR_CUTTING" && r["key"]["laser_power_code"] == "20"
        })
        .unwrap();
    action(
        &handle,
        "apply_material_recipe",
        json!({"targets":[{"kind":"shape","id":id}],"expected_catalogue_sha256":page["snapshot_sha256"],
            "recipe_key":cut["key"],"variant_id":cut["id"]}),
    );
    let revision = handle.job().preparation_distance.revision;
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":revision}),
    );
    let revision = handle.metadata().revision;
    settle(cx, &view, "recipe observed", |studio| {
        studio.metadata.revision == revision
    });
    let expected = "Cut recipe of 1 object changed from 1/8\"(3mm) Birch Plywood to 1/8\"(3mm) MDF (estimated settings), because a recipe is made for one material.";
    view.update(cx, |studio, cx| studio.open_materials(cx));
    settle(cx, &view, "change previewed", |studio| {
        studio
            .material
            .ready_to_apply(studio.material_origin_current())
            && crate::material_ui::changes(studio.material.preview.as_ref()).as_deref()
                == Some(expected)
    });
    bounds(cx, "material-changes");
    click(cx, "material-apply");
    settle(cx, &view, "applied", |studio| !studio.material.open);
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, format!("Material applied. {expected}"));
    });
    assert_eq!(handle.job().preparation_distance.value_mm, Some(10.));
}

/// Flip from the Reflect menu and with Shift+H / Shift+V: the text keeps its
/// ink box (Studio), focus stays in the editor so the next shortcut works,
/// the flip survives Save and reopen, and Process plans the flipped outline
/// on the same box grid; flipping back plans the original job again.
#[gpui::test]
fn flip_menu_and_shortcuts_keep_the_box_save_and_process(cx: &mut TestAppContext) {
    use lasercraft::{composition::SelectionTarget as T, processing, score::PlanarTranslation};
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let text = action(
        &handle,
        "add_text",
        json!({
            "spec": {"text": "Fg", "font": {"family": "Lato"}, "font_size_pt": 46.05},
            "placement": {"center_x_mm": 120, "baseline_y_mm": 130}
        }),
    )["id"]
        .as_u64()
        .unwrap();
    let targets = [T::Shape { id: text }];
    settle(cx, &view, "text selected", |studio| {
        studio.selection.observed.targets == targets
    });
    let epoch = view.read_with(cx, |studio, _| studio.selection.observed.epoch);
    action(
        &handle,
        "set_targets_vector_operation",
        json!({"targets": targets, "operation": "fill", "expected_selection_epoch": epoch}),
    );
    settle(cx, &view, "fill set", |studio| {
        studio.document.processing_settings.iter().any(|b| {
            b.shape_id == text
                && b.active_operation == lasercraft::material_context::VectorOperation::Fill
        })
    });
    let revision = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.metadata.revision);
    let document = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.document.clone());
    let fill = |document: &lasercraft::model::Document| {
        processing::compile_processing_document(document, PlanarTranslation::document_coordinates())
            .unwrap()
            .fill_items
            .remove(0)
    };
    let original = document(cx);
    let (box0, plan0) = (original.shapes[0].bounds(), fill(&original));
    let assert_same_box = |document: &lasercraft::model::Document| {
        let b = document.shapes[0].bounds();
        for (a, e) in [b.0, b.1, b.2, b.3]
            .into_iter()
            .zip([box0.0, box0.1, box0.2, box0.3])
        {
            assert!((a - e).abs() < 1e-9, "box moved: {a} != {e}");
        }
    };
    let rows = |item: &lasercraft::vector_fill::FillItem| {
        let mut ys: Vec<f64> = item.moves.iter().map(|m| m.destination_mm.y).collect();
        ys.dedup();
        ys
    };
    let flip = |cx: &mut VisualTestContext, how: &dyn Fn(&mut VisualTestContext)| {
        let before = revision(cx);
        how(cx);
        settle(cx, &view, "flipped", |studio| {
            studio.metadata.revision > before
        });
    };

    // Reflect ▸ Flip horizontal mirrors the text inside its unmoved box.
    flip(cx, &|cx| {
        click(cx, "object-Reflect");
        click(cx, "editor-menu-flip-horizontal");
    });
    let flipped = document(cx);
    assert_same_box(&flipped);
    let Shape::Text { transform, .. } = &flipped.shapes[0] else {
        panic!("text stays text")
    };
    assert!(transform.scale_x < 0.);
    // The menu closed and keyboard focus is back in the editor.
    cx.update(|window, cx| {
        let studio = view.read(cx);
        assert!(studio.editor_menu.is_none());
        assert!(
            studio
                .editor_root_focus
                .as_ref()
                .is_some_and(|focus| focus.contains_focused(window, cx))
        );
    });
    // The planned Fill is refilled from the flipped outline on the same
    // grid: same rows from the top, first row left to right.
    let plan_h = fill(&flipped);
    assert_ne!(plan_h.moves, plan0.moves);
    assert_eq!(rows(&plan_h), rows(&plan0));
    let first = &plan_h.moves[1..3];
    assert!(first[0].destination_mm.x < first[1].destination_mm.x);

    // Shift+V right after the menu, from the keymap.
    flip(cx, &|cx| press(cx, "shift-v"));
    let both = document(cx);
    assert_same_box(&both);
    assert_eq!(rows(&fill(&both)), rows(&plan0));

    // Save and reopen keeps the flips and plans the same job.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("flip-{:016x}.lcraft", rand::random::<u64>()));
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(super::FileAction::Save, guard, Some(path.clone()), cx);
    });
    settle(cx, &view, "saved", |studio| {
        !studio.metadata.dirty && !studio.file_busy && studio.pending_file_choice.is_none()
    });
    action(&handle, "new_document", json!({}));
    settle(cx, &view, "cleared", |studio| {
        studio.document.shapes.is_empty()
    });
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(super::FileAction::Open, guard, Some(path.clone()), cx);
    });
    settle(cx, &view, "reopened", |studio| {
        !studio.document.shapes.is_empty()
    });
    std::fs::remove_file(&path).unwrap();
    let reopened = document(cx);
    assert_eq!(reopened.shapes, both.shapes);
    assert_eq!(fill(&reopened), fill(&both));

    // Flipping back with both shortcuts plans the original job again.
    action(
        &handle,
        "select_targets",
        json!({"targets": targets, "change": "replace"}),
    );
    settle(cx, &view, "reselected", |studio| {
        studio.selection.observed.targets == targets
    });
    flip(cx, &|cx| press(cx, "shift-h"));
    flip(cx, &|cx| press(cx, "shift-v"));
    let back = document(cx);
    assert_same_box(&back);
    assert_eq!(fill(&back).moves, plan0.moves);
}

/// Studio's inch mode: the geometry fields, the rulers and the Measure tool
/// show inches and take plain inch numbers, while the document stays in
/// millimetres and saves to the same bytes in either unit.
#[gpui::test]
fn inches_show_and_take_lengths_in_every_geometry_field(cx: &mut TestAppContext) {
    use super::DisplayUnits;
    let (view, cx) = open(cx, studio_with_preferences());
    cx.simulate_resize(size(px(1600.), px(900.)));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let id = handle.add_rectangle(25.4, 50.8, 50.8, 25.4).unwrap();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "selected", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    let project = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))
        .join(format!(
            "ui-units-{}-{:016x}.lcraft",
            std::process::id(),
            rand::random::<u64>()
        ));
    let saved = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        handle.save_file(project.to_str().unwrap()).unwrap();
        std::fs::read(&project).unwrap()
    };
    let switch = |cx: &mut VisualTestContext, units: DisplayUnits| {
        click(cx, "canvas-display-units");
        settle(cx, &view, "unit switched", |studio| {
            studio.display_units == units && !studio.preference_busy
        });
    };
    let text = |cx: &mut VisualTestContext, input: fn(&Studio) -> Entity<super::InputState>| {
        view.read_with(cx, |studio, cx| input(studio).read(cx).value().to_string())
    };
    let type_into = |cx: &mut VisualTestContext, selector: &str, value: &str| {
        click(cx, selector);
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    let bounds_of = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| studio.document.shapes[0].bounds())
    };
    let in_mm = saved(cx);

    switch(cx, DisplayUnits::In);
    assert_eq!(saved(cx), in_mm, "the unit is not part of the project");
    assert!(!String::from_utf8_lossy(&in_mm).contains("display_units"));

    // X, Y, W, H.
    let shown = view.read_with(cx, |studio, _| {
        [0, 1, 2, 3].map(|field| studio.inline_transform_value(field))
    });
    assert_eq!(shown, ["1", "2", "2", "1"]);
    type_into(cx, "transform-input-2", "3");
    settle(cx, &view, "width in inches", |studio| {
        (studio.document.shapes[0].bounds().2 - 76.2).abs() < 1e-6
    });
    type_into(cx, "transform-input-0", "0.5");
    settle(cx, &view, "x in inches", |studio| {
        (studio.document.shapes[0].bounds().0 - 12.7).abs() < 1e-6
    });
    // A unit suffix is not a plain number: nothing changes.
    let before = bounds_of(cx);
    type_into(cx, "transform-input-1", "25.4mm");
    assert_eq!(bounds_of(cx), before);
    cx.simulate_keystrokes("escape");

    // Corner radius.
    assert_eq!(
        text(cx, |s| s.corner_field.as_ref().unwrap().input.clone()),
        "0"
    );
    type_into(cx, "corner-radius", "0.25");
    settle(
        cx,
        &view,
        "radius in inches",
        |studio| matches!(studio.document.shapes[0], Shape::Rectangle { corners, .. } if corners.radius == 6.35),
    );
    assert_eq!(
        text(cx, |s| s.corner_field.as_ref().unwrap().input.clone()),
        "0.25"
    );

    // Offset distance: Studio's 2 mm default shows as 0.079 in.
    click(cx, "object-Offset");
    assert_eq!(
        text(cx, |s| s.offset_field.as_ref().unwrap().input.clone()),
        "0.079"
    );
    type_into(cx, "offset-distance", "0.1");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.offset_dialog.unwrap().distance_mm),
        2.54
    );
    click(cx, "offset-cancel");

    // Grid array spacing: 1 mm shows as 0.039 in; 1 in between edges.
    click(cx, "object-Arrange");
    click(cx, "editor-menu-grid-array");
    let field = |studio: &Studio| studio.array_dialog.as_ref().unwrap().fields[1].clone();
    assert_eq!(text(cx, field), "0.039");
    type_into(cx, "array-x-spacing", "1");
    click(cx, "array-confirm");
    settle(cx, &view, "grid array added", |studio| {
        studio.document.shapes.len() == 4
    });
    let lefts: Vec<f64> = view.read_with(cx, |studio, _| {
        studio
            .document
            .shapes
            .iter()
            .map(|s| s.bounds().0)
            .collect()
    });
    assert!(
        lefts
            .iter()
            .any(|x| (x - (12.7 + 76.2 + 25.4)).abs() < 1e-6),
        "{lefts:?}"
    );
    view.update(cx, |studio, _| studio.undo());
    settle(cx, &view, "array undone", |studio| {
        studio.document.shapes.len() == 1 && studio.queued_history.is_none()
    });

    // Distance: typed in inches, kept in millimetres.
    type_into(cx, "setup-input-0", "0.2");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.upload.setup.distance.0, "5.08");
        assert_eq!(studio.upload.setup.distance_mm(), Ok(5.08));
    });
    let distance = |s: &Studio| s.setup_inputs.as_ref().unwrap()[0].clone();
    assert_eq!(text(cx, distance), "0.2");

    // Rulers count inches at the bed's own scale.
    let top_label = |cx: &mut VisualTestContext, units: DisplayUnits| {
        (1..=300)
            .find_map(|k| {
                let mm = units.parse_length(&k.to_string()).unwrap();
                (mm <= 300.)
                    .then(|| cx.debug_bounds(Box::leak(format!("ruler-top-{k}").into())))
                    .flatten()
                    .map(|label| (mm, label))
            })
            .expect("a ruler label on the bed")
    };
    let (mm, label) = top_label(cx, DisplayUnits::In);
    let at = bed_point(cx, &view, (mm as f32, 0.));
    assert!(
        (label.left() + px(10.) - at.x).abs() < px(2.),
        "{label:?} {at:?}"
    );

    // Measure tool.
    let empty = bed_point(cx, &view, (200., 200.));
    cx.simulate_click(empty, Modifiers::none());
    cx.simulate_keystrokes("m");
    let from = bed_point(cx, &view, (150., 150.));
    let to = bed_point(cx, &view, (150., 250.8));
    drag(cx, from, to);
    let label = view.read_with(cx, |studio, _| {
        studio.measurement.unwrap().label(studio.display_units)
    });
    assert!(label.starts_with("3.969 in  ΔX 0  ΔY 3.969"), "{label}");
    cx.simulate_keystrokes("escape");

    // Back in millimetres the same geometry shows in mm, and saves the same.
    let in_inches = saved(cx);
    switch(cx, DisplayUnits::Mm);
    assert_eq!(saved(cx), in_inches);
    assert_eq!(text(cx, distance), "5.08");
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    settle(cx, &view, "selected again", |studio| {
        studio.selection.observed.targets.len() == 1
    });
    assert_eq!(
        text(cx, |s| s.corner_field.as_ref().unwrap().input.clone()),
        "6.35"
    );
    let shown = view.read_with(cx, |studio, _| {
        [0, 1, 2, 3].map(|field| studio.inline_transform_value(field))
    });
    assert_eq!(shown, ["12.7", "50.8", "76.2", "25.4"]);
    let (mm, label) = top_label(cx, DisplayUnits::Mm);
    let at = bed_point(cx, &view, (mm as f32, 0.));
    assert!(
        (label.left() + px(10.) - at.x).abs() < px(2.),
        "{label:?} {at:?}"
    );
    let _ = std::fs::remove_file(&project);
}

/// The editor rebuilds only the outlines of shapes an edit changed; after
/// every kind of edit its geometry is the full rebuild's.
#[gpui::test]
fn canvas_geometry_after_edits_matches_a_full_rebuild(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, studio_with_preferences());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let a = handle.add_rectangle(20., 20., 30., 20.).unwrap();
    let b = handle.add_rectangle(80., 20., 30., 20.).unwrap();
    let text = action(
        &handle,
        "add_text",
        json!({
            "spec": {"text": "Hi", "font": {"family": "Lato"}, "font_size_pt": 72},
            "placement": {"center_x_mm": 100, "baseline_y_mm": 120}
        }),
    )["id"]
        .as_u64()
        .unwrap();
    let shape = |id: u64| json!([{"kind": "shape", "id": id}]);
    action(
        &handle,
        "select_targets",
        json!({"targets": shape(a), "change": "replace"}),
    );
    let edits = [
        (
            "set_targets_vector_operation",
            json!({"targets": shape(a), "operation": "fill", "expected_selection_epoch": 0}),
        ),
        (
            "patch_targets_fill_settings",
            json!({"targets": shape(a), "patch": {"engraving_style": "outline", "outline_width_mm": 2},
                "expected_selection_epoch": 0}),
        ),
        (
            "set_targets_position",
            json!({"targets": shape(a), "axis": "x", "value": 40}),
        ),
        (
            "set_targets_bounds",
            json!({"targets": shape(b), "x": 80, "y": 20, "width": 50, "height": 10}),
        ),
        (
            "set_text",
            json!({"id": text, "spec": {"text": "Hey", "font": {"family": "Lato"}, "font_size_pt": 72}}),
        ),
        ("delete_targets", json!({"targets": shape(b)})),
        ("undo", json!({})),
        (
            "group_targets",
            json!({"targets": [{"kind": "shape", "id": a}, {"kind": "shape", "id": b}]}),
        ),
    ];
    for (name, mut arguments) in edits {
        let revision = view.read_with(cx, |studio, _| studio.metadata.revision);
        if let Some(epoch) = arguments.get_mut("expected_selection_epoch") {
            *epoch = handle.editor_snapshot().1.selection_epoch.into();
        }
        action(&handle, name, arguments);
        settle(cx, &view, name, |studio| {
            studio.metadata.revision != revision
        });
        view.read_with(cx, |studio, _| {
            let full = super::geometry::Geometry::document(&studio.document);
            let summary = |geometry: &super::geometry::Geometry| {
                let outlines: Vec<_> = geometry
                    .outlines
                    .iter()
                    .map(|o| {
                        (
                            o.id,
                            o.filled,
                            o.contours.clone(),
                            o.bounds,
                            o.image.is_some(),
                        )
                    })
                    .collect();
                (outlines, geometry.error.clone())
            };
            assert_eq!(summary(&studio.geometry), summary(&full), "after {name}");
            assert_eq!(full.outlines.len(), studio.document.shapes.len());
        });
    }
}

/// The canvas draws the busy design at screen resolution: far fewer path
/// vertices when zoomed out, and finer ones when zoomed in.
#[gpui::test]
fn busy_design_paints_fewer_vertices_zoomed_out(cx: &mut TestAppContext) {
    use super::ui_bench::fixtures;
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let svg = String::from_utf8(fixtures::busy_svg(12)).unwrap();
    action(&handle, "import_svg_design", json!({ "svg": svg }));
    for (spec, placement) in fixtures::busy_text(&FontRegistry::bundled()) {
        action(
            &handle,
            "add_text",
            json!({ "spec": spec, "placement": placement }),
        );
    }
    settle(cx, &view, "busy design", |studio| {
        studio.document.shapes.len() > 20 && studio.geometry.outlines.len() > 20
    });
    // Painted vertices and those of the precise geometry at `zoom`.
    // Painted vertices and those of the precise geometry at `zoom`.
    view.read_with(cx, |studio, _| {
        for o in &studio.geometry.outlines[..3] {
            let n: usize = o.contours.iter().map(Vec::len).sum();
            let t = Instant::now();
            let d = super::display_contours(&o.contours, 0.03);
            let m: usize = d.iter().map(Vec::len).sum();
            eprintln!(
                "TIMING id {} contours {} pts {n} -> {m} in {:?}",
                o.id,
                o.contours.len(),
                t.elapsed()
            );
        }
        eprintln!(
            "TIMING ids {:?}",
            studio
                .document
                .shapes
                .iter()
                .map(|s| s.id())
                .take(3)
                .collect::<Vec<_>>()
        );
    });
    let mut painted = |zoom| {
        // The second paint at a zoom keeps its strokes.
        for _ in 0..2 {
            view.update(cx, |studio, cx| {
                studio.zoom = zoom;
                cx.notify();
            });
            cx.run_until_parked();
        }
        view.read_with(cx, |studio, _| {
            let paths = studio.canvas_paths.borrow();
            // gpui 0.3 paths are opaque, so compare the display points the
            // paths are built from against the precise contour points.
            let precise: usize = (studio.geometry.outlines.iter())
                .map(|outline| outline.contours.iter().map(Vec::len).sum::<usize>())
                .sum();
            (paths.painted_vertices(), precise)
        })
    };
    let (out, fit, zoomed) = (painted(25), painted(100), painted(400));
    assert!(
        out.0 < fit.0 && fit.0 < zoomed.0,
        "{out:?} {fit:?} {zoomed:?}"
    );
    assert!(out.0 * 3 < out.1 && fit.0 * 4 < fit.1, "{out:?} {fit:?}");
}

/// A build-directory folder for one test's recovery copies and project files.
fn recovery_folder() -> std::path::PathBuf {
    let dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))
        .join(format!(
            "ui-recovery-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A session with saved preferences and autosave every few milliseconds into `dir/recovery`.
fn autosaving_session(dir: &std::path::Path) -> SessionOwner {
    use lasercraft::recovery::{AutosaveTiming, RecoveryStore};
    let mut owner = SessionOwner::new_with_preferences(dir.join("preferences.json")).unwrap();
    owner
        .enable_recovery(
            RecoveryStore::open(dir.join("recovery")).unwrap(),
            AutosaveTiming {
                quiet: Duration::from_millis(50),
                tick: Duration::from_millis(20),
            },
        )
        .unwrap();
    owner
}

fn recovery_copies(dir: &std::path::Path) -> Vec<lasercraft::recovery::SnapshotInfo> {
    let path = dir.join("recovery");
    // Listing never takes the store; a second reader sees the same files.
    std::fs::read_dir(&path)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension()? == "json")
                .then(|| serde_json::from_slice(&read_while_replaced(&path)).unwrap())
        })
        .collect()
}

/// Windows refuses to open a file while an autosave is renaming over it, so
/// try again briefly instead of failing on that moment.
fn read_while_replaced(path: &std::path::Path) -> Vec<u8> {
    for _ in 0..50 {
        match std::fs::read(path) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            result => return result.unwrap(),
        }
    }
    std::fs::read(path).unwrap()
}

#[gpui::test]
fn an_unsaved_edit_is_copied_for_recovery_until_it_is_saved(cx: &mut TestAppContext) {
    let dir = recovery_folder();
    let (view, cx) = open(cx, Studio::new_with_handle(false, autosaving_session(&dir)));
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let document_id = handle.metadata().document_id;
    // Autosave may first copy an earlier revision of the drawing edit; wait
    // for the copy of the current one.
    settle(cx, &view, "recovery copy written", |_| {
        let revision = handle.metadata().revision;
        recovery_copies(&dir)
            .iter()
            .any(|info| info.id == document_id && info.revision == revision)
    });
    let copy = &recovery_copies(&dir)[0];
    assert_eq!(copy.title, "Untitled project");
    assert_eq!(copy.revision, handle.metadata().revision);
    // Saving clears the copy; the project's own file is the only one written.
    let path = dir.join("saved.lcraft");
    action(&handle, "save_file", json!({"path": path}));
    settle(cx, &view, "copy cleared on save", |_| {
        recovery_copies(&dir).is_empty()
    });

    // Settings ▸ Autosave turns copying off and is kept as a preference.
    click(cx, "application-settings");
    click(cx, "editor-menu-autosave");
    settle(cx, &view, "autosave off", |studio| !studio.autosave_enabled);
    assert!(!handle.preferences().autosave.enabled);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A run that edits a saved project, leaves a recovery copy and then ends
/// without a clean exit. Returns the project's path and its saved bytes.
fn crashed_run(dir: &std::path::Path) -> (std::path::PathBuf, Vec<u8>) {
    let owner = autosaving_session(dir);
    let handle = owner.client();
    handle.add_rectangle(10., 10., 20., 20.).unwrap();
    let path = dir.join("design.lcraft");
    action(&handle, "save_file", json!({"path": path}));
    handle.add_rectangle(50., 10., 20., 20.).unwrap();
    let revision = handle.metadata().revision;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !recovery_copies(dir)
        .iter()
        .any(|info| info.revision == revision)
    {
        assert!(Instant::now() < deadline, "no recovery copy");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Dropping the owner stops autosave but is not a clean exit.
    drop(owner);
    let saved = std::fs::read(&path).unwrap();
    (path, saved)
}

#[gpui::test]
fn after_a_crash_recover_reopens_unsaved_work_without_touching_the_file(cx: &mut TestAppContext) {
    let dir = recovery_folder();
    let (path, saved) = crashed_run(&dir);
    let (view, cx) = open(cx, Studio::new_with_handle(false, autosaving_session(&dir)));
    bounds(cx, "recovery-dialog");
    // The prompt is modal: editor shortcuts do nothing behind it.
    cx.simulate_keystrokes("r");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.drawing.tool),
        Tool::Select
    );
    click(cx, "recovery-recover");
    settle(cx, &view, "copy reopened", |studio| {
        studio.document.shapes.len() == 2
    });
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let metadata = handle.metadata();
    assert!(metadata.dirty, "recovered work is unsaved");
    assert_eq!(metadata.path.as_deref(), path.to_str());
    assert_eq!(handle.project_tabs().len(), 2);
    assert!(cx.debug_bounds("recovery-dialog").is_none());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        saved,
        "the file is untouched"
    );
    // The copy now belongs to the reopened project, so it is not offered again.
    assert!(handle.recovery_prompt().is_empty());
    let copies = recovery_copies(&dir);
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].id, metadata.document_id);
    // Saving writes back to the original file and clears the copy.
    action(&handle, "save_file", json!({"path": path}));
    settle(cx, &view, "copy cleared on save", |_| {
        recovery_copies(&dir).is_empty()
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_the_window_and_discarding_changes_offers_no_recovery_next_time(cx: &mut TestAppContext) {
    let dir = recovery_folder();
    let (view, cx) = open(cx, Studio::new_with_handle(false, autosaving_session(&dir)));
    draw_rectangle(cx, &view);
    let document_id = view.read_with(cx, |studio, _| studio.handle.metadata().document_id);
    settle(cx, &view, "recovery copy written", |_| {
        recovery_copies(&dir)
            .iter()
            .any(|info| info.id == document_id)
    });
    // The close button waits on the unsaved-changes dialog.
    let closed = view.update(cx, |studio, cx| {
        let closed = studio.window_should_close(cx);
        cx.notify();
        closed
    });
    assert!(!closed);
    click(cx, "close-discard");
    settle(cx, &view, "close finished", |studio| {
        !studio.workspace_close_requested
    });
    // A clean exit: nothing is left to recover when the app starts again.
    assert!(recovery_copies(&dir).is_empty());
    let next = autosaving_session(&dir);
    assert!(next.client().recovery_prompt().is_empty());
    drop(next);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn after_a_crash_discard_deletes_the_copies(cx: &mut TestAppContext) {
    let dir = recovery_folder();
    let (path, saved) = crashed_run(&dir);
    let (view, cx) = open(cx, Studio::new_with_handle(false, autosaving_session(&dir)));
    moves_by_its_title(cx, &view, "recovery-dialog");
    click(cx, "recovery-discard");
    settle(cx, &view, "copies discarded", |_| {
        recovery_copies(&dir).is_empty()
    });
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    assert!(handle.recovery_prompt().is_empty());
    assert_eq!(handle.project_tabs().len(), 1);
    assert!(handle.document().shapes.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn command_palette_finds_and_runs_actions_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new_with_fixture(false));
    draw_rectangle(cx, &view);
    let at = bed_point(cx, &view, (40., 40.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "rectangle selected", |s| {
        !s.selection.observed.targets.is_empty()
    });

    // Ctrl+Shift+P opens the palette; typing filters and Enter runs the best match.
    cx.simulate_keystrokes("secondary-shift-p");
    cx.run_until_parked();
    bounds(cx, "palette");
    cx.simulate_input("duplicate");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |s, _| s.palette_matches().first().copied()),
        Some(lasercraft::keymap::Action::Duplicate)
    );
    // Typing in the palette never reaches the canvas shortcuts (d, c, l…).
    assert_eq!(view.read_with(cx, |s, _| s.document.shapes.len()), 1);
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "palette duplicated", |s| {
        s.document.shapes.len() == 2 && s.palette.is_none()
    });

    // Recently run actions come first; arrows move and Escape closes.
    cx.simulate_keystrokes("f1");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |s, _| s.palette_matches().first().copied()),
        Some(lasercraft::keymap::Action::Duplicate)
    );
    cx.simulate_keystrokes("down down up");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.palette.is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.palette.is_none()));
    assert_eq!(view.read_with(cx, |s, _| s.document.shapes.len()), 2);

    // A disabled action says why and stays open.
    cx.simulate_keystrokes("secondary-shift-p");
    cx.run_until_parked();
    cx.simulate_input("release clipping");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.palette.is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // Ctrl+/ toggles the cheat sheet; Escape closes it.
    cx.simulate_keystrokes("secondary-/");
    cx.run_until_parked();
    bounds(cx, "cheat-sheet");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| !s.cheat_sheet_open));

    // The two-step Ctrl+K Ctrl+S opens the shortcut editor.
    cx.simulate_keystrokes("secondary-k secondary-s");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.shortcuts_panel.is_some()));
}

#[gpui::test]
fn menu_bar_opens_by_click_alt_and_f10_and_runs_registry_actions(cx: &mut TestAppContext) {
    use super::EditorMenu;
    let (view, cx) = open(cx, Studio::new_with_fixture(false));
    draw_rectangle(cx, &view);
    let at = bed_point(cx, &view, (40., 40.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "rectangle selected", |s| {
        !s.selection.observed.targets.is_empty()
    });
    let menu = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.editor_menu);

    // Click opens, the same click closes, and every entry shows its chord.
    click(cx, "menubar-edit");
    assert_eq!(menu(cx), Some(EditorMenu::BarEdit));
    let entries = view.read_with(cx, |s, _| s.editor_menu_entries(EditorMenu::BarEdit));
    assert!(
        entries
            .iter()
            .any(|(label, id, on)| label == "Duplicate" && *id == "duplicate" && *on)
    );
    assert_eq!(
        view.read_with(cx, |s, _| s.shortcut_label("duplicate")),
        lasercraft::keymap::Chord::parse("ctrl-d").unwrap().label()
    );
    click(cx, "editor-menu-duplicate");
    settle(cx, &view, "duplicated from the bar", |s| {
        s.document.shapes.len() == 2 && s.editor_menu.is_none()
    });

    // Alt+letter opens a menu; Left/Right walk the bar; Escape closes.
    cx.simulate_keystrokes("alt-o");
    cx.run_until_parked();
    assert_eq!(menu(cx), Some(EditorMenu::BarObject));
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(menu(cx), Some(EditorMenu::BarArrange));
    cx.simulate_keystrokes("left left");
    cx.run_until_parked();
    assert_eq!(menu(cx), Some(EditorMenu::BarEdit));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(menu(cx), None);

    // F10 opens File; checked View toggles say on or off and run.
    cx.simulate_keystrokes("f10");
    cx.run_until_parked();
    assert_eq!(menu(cx), Some(EditorMenu::BarFile));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click(cx, "menubar-view");
    let snapping = view.read_with(cx, |s, _| s.snap_aids.snapping.objects);
    let label = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| {
            s.editor_menu_entries(EditorMenu::BarView)
                .into_iter()
                .find(|(_, id, _)| *id == "snap-objects")
                .unwrap()
                .0
        })
    };
    assert!(label(cx).ends_with(if snapping { ": on" } else { ": off" }));
    click(cx, "editor-menu-view.zoom_in");
    settle(cx, &view, "zoomed in", |s| {
        s.zoom == 110 && s.editor_menu.is_none()
    });
}

#[gpui::test]
fn canvas_context_menu_lists_registry_actions_that_apply(cx: &mut TestAppContext) {
    use super::EditorMenu;
    let (view, cx) = open(cx, Studio::new_with_fixture(false));
    draw_rectangle(cx, &view);
    let right_click = |cx: &mut VisualTestContext, mm: (f32, f32)| {
        let at = bed_point(cx, &view, mm);
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    };
    let ids = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| {
            s.editor_menu_entries(EditorMenu::ArtworkContext)
                .into_iter()
                .map(|(_, id, _)| id)
                .collect::<Vec<_>>()
        })
    };

    // On the rectangle: edit actions with shortcuts, nothing for text or images.
    right_click(cx, (40., 40.));
    assert_eq!(
        view.read_with(cx, |s, _| s.editor_menu),
        Some(EditorMenu::ArtworkContext)
    );
    let on_shape = ids(cx);
    for id in [
        "cut",
        "copy",
        "duplicate",
        "submenu-arrange",
        "toggle-locked",
    ] {
        assert!(on_shape.contains(&id), "{id} in {on_shape:?}");
    }
    for id in ["convert-to-path", "trace-image", "ungroup"] {
        assert!(!on_shape.contains(&id), "{id} in {on_shape:?}");
    }
    assert_eq!(
        view.read_with(cx, |s, _| s.shortcut_label("duplicate")),
        lasercraft::keymap::Chord::parse("ctrl-d").unwrap().label()
    );
    click(cx, "editor-menu-duplicate");
    settle(cx, &view, "duplicated from the context menu", |s| {
        s.document.shapes.len() == 2 && s.editor_menu.is_none()
    });

    // On empty canvas: paste, select all and the view.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let at = bed_point(cx, &view, (250., 250.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "deselected", |s| {
        s.selection.observed.targets.is_empty()
    });
    right_click(cx, (250., 250.));
    let empty = ids(cx);
    assert!(empty.contains(&"select-all") && empty.contains(&"view.zoom_in"));
    assert!(!empty.contains(&"cut"));
}

#[gpui::test]
fn attached_sessions_arrange_the_panels_and_read_the_layout(cx: &mut TestAppContext) {
    use lasercraft::panels::{Dock, Panel, Toolbar, ToolbarPlace};
    let path = std::env::temp_dir().join(format!(
        "lc-ui-panel-cmds-{}-{:?}.json",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_file(&path);
    let owner = lasercraft::session::SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    let handle = view.read_with(cx, |s, _| s.handle.clone());
    let reply = handle.action(
        "move_panel",
        json!({"panel": "history", "target": {"kind": "split", "dock": "bottom", "index": 0}}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    let refused = handle.action("close_panel", json!({"panel": "layer"}), false);
    assert_eq!(refused.code.as_deref(), Some("invalid_arguments"));
    let reply = handle.action("close_panel", json!({"panel": "objects"}), false);
    assert!(reply.ok, "{reply:?}");
    let reply = handle.action(
        "move_toolbar",
        json!({"toolbar": "tools", "place": "float"}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    settle(cx, &view, "window follows the commands", |s| {
        s.panels.dock_of(Panel::History) == Some(Dock::Bottom)
            && !s.panels.is_open(Panel::Objects)
            && s.panels.toolbars.get(Toolbar::Tools) == ToolbarPlace::Float
    });
    cx.run_until_parked();
    bounds(cx, "dock-bottom");
    bounds(cx, "dock-right");
    assert!(cx.debug_bounds("dock-left").is_none());

    let state = handle.action("ui_state", json!({}), false).result.unwrap();
    assert_eq!(state["panels"], json!(["history", "machine"]));
    assert_eq!(
        state["panel_layout"]["bottom"]["groups"][0]["panels"],
        json!(["history"])
    );
    assert_eq!(state["panel_layout"]["toolbars"]["tools"], "float");
    let _ = std::fs::remove_file(&path);
}

#[gpui::test]
fn a_panel_opens_in_its_own_window_and_docks_back_when_it_closes(cx: &mut TestAppContext) {
    use lasercraft::panels::{Dock, Panel};
    let (view, cx) = open(cx, Studio::new_with_fixture(false));
    draw_rectangle(cx, &view);
    let main_windows = cx.windows().len();

    click(cx, "panel-window-history");
    settle(cx, &view, "history window open", |s| {
        s.panel_windows
            .get(&Panel::History)
            .is_some_and(Option::is_some)
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), main_windows + 1);
    assert!(cx.debug_bounds("panel-tab-history").is_none());
    let handle = view.read_with(cx, |s, _| s.panel_windows[&Panel::History].unwrap());

    // The window shows the same history as the docked panel would, and
    // follows edits made in the main window.
    let mut window_cx = VisualTestContext::from_window(handle, cx);
    window_cx.run_until_parked();
    let rows = |w: &mut VisualTestContext| {
        (0..20)
            .filter(|i| w.debug_bounds(format!("history-step-{i}").leak()).is_some())
            .count()
    };
    let before = rows(&mut window_cx);
    assert!(before >= 2, "history rows in the panel window: {before}");
    draw_rectangle(cx, &view);
    window_cx.run_until_parked();
    assert_eq!(rows(&mut window_cx), before + 1);

    // Its Dock button puts it back in the left dock and closes the window.
    click(&mut window_cx, "panel-dock-history");
    settle(cx, &view, "history docked", |s| {
        s.panels.dock_of(Panel::History) == Some(Dock::Left) && s.panel_windows.is_empty()
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), main_windows);
    bounds(cx, "panel-tab-history");

    // Closing the window by its title bar docks the panel too.
    click(cx, "panel-window-objects");
    settle(cx, &view, "objects window open", |s| {
        s.panel_windows
            .get(&Panel::Objects)
            .is_some_and(Option::is_some)
    });
    cx.run_until_parked();
    let handle = view.read_with(cx, |s, _| s.panel_windows[&Panel::Objects].unwrap());
    let mut window_cx = VisualTestContext::from_window(handle, cx);
    window_cx.run_until_parked();

    // The tree's right-click menu opens in the Objects window, not the main one.
    let id = view.read_with(cx, |s, _| s.document.shapes[0].id());
    let toggle: &'static str = format!(
        "object-visible-{:?}",
        lasercraft::composition::SelectionTarget::Shape { id }
    )
    .leak();
    let at = bounds(&mut window_cx, toggle).center();
    window_cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    window_cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    window_cx.run_until_parked();
    bounds(&mut window_cx, "object-menu");
    cx.run_until_parked();
    assert!(cx.debug_bounds("object-menu").is_none());

    // A resized window keeps its new size in the layout.
    window_cx.simulate_resize(size(px(330.), px(500.)));
    settle(cx, &view, "objects window size saved", |s| {
        s.panels
            .windowed()
            .any(|f| f.panel == Panel::Objects && f.width == 330. && f.height == 500.)
    });
    assert!(window_cx.simulate_close());
    settle(cx, &view, "objects docked", |s| {
        s.panels.dock_of(Panel::Objects) == Some(Dock::Left) && s.panel_windows.is_empty()
    });
}

#[gpui::test]
fn layout_presets_fit_small_and_big_windows_and_reset_to_the_default(cx: &mut TestAppContext) {
    use lasercraft::panels::{Dock, Panel, PanelLayout, Preset, Toolbar, ToolbarPlace};
    let (view, cx) = open(cx, Studio::new_with_fixture(false));
    let handle = view.read_with(cx, |s, _| s.handle.clone());
    let run = |cx: &mut VisualTestContext, action: &str| {
        let reply = handle.action("run_action", json!({"action": action}), false);
        assert!(reply.ok, "{action}: {reply:?}");
        cx.run_until_parked();
    };

    // Compact puts Objects and History in one tab group on a narrower left dock.
    run(cx, "view.compact_layout");
    settle(cx, &view, "compact layout", |s| {
        s.panels == Preset::Compact.layout()
    });
    cx.run_until_parked();
    bounds(cx, "panel-tab-objects");
    bounds(cx, "panel-tab-history");
    assert!(cx.debug_bounds("split-left-0").is_none());
    let compact_canvas = bounds(cx, "canvas-area").size.width;
    // The narrower panel still shows whole fields, and the zoom bar does not
    // cover the bed size.
    let status = bounds(cx, "canvas-status");
    assert!(!status.intersects(&bounds(cx, "canvas-bar")), "{status:?}");
    let shape = handle.add_rectangle(20., 20., 70., 45.).unwrap();
    let targets = json!([{"kind":"shape","id":shape}]);
    action(
        &handle,
        "select_targets",
        json!({"targets": targets, "change": "replace"}),
    );
    settle(cx, &view, "selected", |s| {
        s.selection.observed.targets.len() == 1
    });
    let right = inspector(cx).unwrap().right();
    for field in [
        "transform-input-1",
        "transform-input-3",
        "transform-input-6",
    ] {
        let field = bounds(cx, field);
        assert!(field.right() <= right, "{field:?} passes {right:?}");
        assert!(field.size.width >= px(50.));
    }

    // Wide gives the docks more room and the tools a row at the top.
    run(cx, "view.wide_layout");
    settle(cx, &view, "wide layout", |s| {
        s.panels == Preset::Wide.layout()
    });
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(s.panels.toolbars.get(Toolbar::Tools), ToolbarPlace::Top);
        assert_eq!(s.panels.dock_of(Panel::Object), Some(Dock::Right));
    });
    assert!(bounds(cx, "canvas-area").size.width < compact_canvas);

    run(cx, "view.reset_layout");
    settle(cx, &view, "default layout", |s| {
        s.panels == PanelLayout::default()
    });
    assert_eq!(PanelLayout::default(), Preset::Default.layout());
}

#[gpui::test]
fn attached_sessions_read_ui_state_and_run_window_actions(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new_with_fixture(false));
    draw_rectangle(cx, &view);
    let handle = view.read_with(cx, |s, _| s.handle.clone());
    let at = bed_point(cx, &view, (40., 40.));
    cx.simulate_click(at, Modifiers::none());
    settle(cx, &view, "rectangle selected", |s| {
        !s.selection.observed.targets.is_empty()
    });

    // The window publishes what it shows and every action with its status.
    let state = handle.action("ui_state", json!({}), false).result.unwrap();
    assert_eq!(state["scene"], "editor");
    assert_eq!(state["selected_objects"], 1);
    let actions = handle
        .action("list_actions", json!({}), false)
        .result
        .unwrap();
    let duplicate = actions["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "edit.duplicate")
        .unwrap()
        .clone();
    assert_eq!(duplicate["enabled"], true);
    assert_eq!(duplicate["keys"], json!(["ctrl-d"]));

    // run_action runs it in the window; ui_state reports the outcome.
    let reply = handle.action("run_action", json!({"action": "edit.duplicate"}), false);
    assert!(reply.ok, "{reply:?}");
    settle(cx, &view, "duplicated by an attached session", |s| {
        s.document.shapes.len() == 2
    });
    cx.run_until_parked();
    let state = handle.action("ui_state", json!({}), false).result.unwrap();
    assert_eq!(state["last_action"]["action"], "edit.duplicate");
    assert_eq!(state["last_action"]["ok"], true);

    // Opening the palette shows in ui_state.
    let reply = handle.action(
        "run_action",
        json!({"action": "help.command_palette"}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    settle(cx, &view, "palette open", |s| s.palette.is_some());
    cx.run_until_parked();
    let state = handle.action("ui_state", json!({}), false).result.unwrap();
    assert!(
        state["open"]
            .as_array()
            .unwrap()
            .contains(&json!("command_palette"))
    );
}

#[gpui::test]
fn quick_open_finds_objects_layers_and_actions_by_prefix(cx: &mut TestAppContext) {
    use super::palette_ui::PaletteItem;
    let (view, cx) = open(cx, Studio::new_with_fixture(false));
    draw_rectangle(cx, &view);
    let title = view.read_with(cx, |s, _| {
        crate::objects_ui::rows(&s.document)[0].title.clone()
    });
    let items = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.palette_items());

    // Plain text finds objects; Enter selects the match.
    cx.simulate_keystrokes("secondary-p");
    cx.run_until_parked();
    bounds(cx, "palette");
    assert!(matches!(items(cx).first(), Some(PaletteItem::Object(..))));
    cx.simulate_input(&title);
    cx.run_until_parked();
    assert!(matches!(items(cx).first(), Some(PaletteItem::Object(_, t)) if *t == title));
    cx.simulate_keystrokes("enter");
    settle(cx, &view, "object selected from quick-open", |s| {
        s.palette.is_none() && s.selection.observed.targets.len() == 1
    });

    // `#` lists layers and `>` lists actions.
    cx.simulate_keystrokes("secondary-p");
    cx.run_until_parked();
    cx.simulate_input("#");
    cx.run_until_parked();
    let layers = items(cx);
    assert!(!layers.is_empty() && layers.iter().all(|i| matches!(i, PaletteItem::Layer(..))));
    cx.simulate_keystrokes("backspace");
    cx.simulate_input(">dupl");
    cx.run_until_parked();
    assert_eq!(
        items(cx).first(),
        Some(&PaletteItem::Action(lasercraft::keymap::Action::Duplicate))
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.palette.is_none()));
}

/// The template browser finds starters by search and category, refuses
/// options it can't build, adds the design ready to run, remembers it as
/// recently used, and opens generators with their own options.
#[gpui::test]
fn template_browser_searches_adds_and_opens_generators(cx: &mut TestAppContext) {
    use lasercraft::material_context::VectorOperation;
    let (view, cx) = open(cx, Studio::new());
    click(cx, "rail-8");
    settle(cx, &view, "templates open", |studio| studio.templates_open);
    bounds(cx, "template-placemat");
    click(cx, "template-search");
    cx.simulate_input("coaster");
    cx.run_until_parked();
    bounds(cx, "template-coasters-square");
    assert!(cx.debug_bounds("template-placemat").is_none());

    // A value it can't build is refused in the panel.
    click(cx, "template-coasters-square");
    click(cx, "template-field-1");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("80");
    click(cx, "template-add");
    view.read_with(cx, |studio, _| {
        assert!(studio.templates_open);
        let error = studio.template_browser.as_ref().unwrap().error.clone();
        assert_eq!(error.as_deref(), Some("Corner radius (mm) must be 0 to 30"));
    });
    click(cx, "template-field-1");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("8");
    click(cx, "template-add");
    settle(cx, &view, "coasters added", |studio| {
        !studio.templates_open && studio.document.shapes.len() == 8
    });
    view.read_with(cx, |studio, _| {
        let operations: Vec<_> = (studio.document.processing_settings.iter())
            .map(|binding| binding.active_operation)
            .collect();
        assert_eq!(operations.len(), 8);
        assert!(operations.contains(&VectorOperation::Cut));
        assert!(operations.contains(&VectorOperation::Score));
    });

    // Reopened, it shows the coasters as recently used; a generator tile
    // opens the generator's own options.
    click(cx, "rail-8");
    settle(cx, &view, "templates open again", |studio| {
        studio.templates_open
    });
    click(cx, "template-search");
    cx.simulate_keystrokes("secondary-a backspace");
    cx.run_until_parked();
    bounds(cx, "template-recent-coasters-square");
    click(cx, "template-category-boxes");
    assert!(cx.debug_bounds("template-coasters-round").is_none());
    click(cx, "template-box");
    settle(cx, &view, "box options open", |studio| {
        !studio.templates_open && studio.generator.is_some()
    });
}

/// In French, the search finds a template by its French words as well as its
/// English ones.
#[gpui::test]
fn template_search_reads_the_words_on_screen(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!(
        "lc-ui-template-search-{}-{:016x}.json",
        std::process::id(),
        rand::random::<u64>()
    ));
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let reply = handle.action("set_language", json!({"language": "french"}), false);
    assert!(reply.ok, "{:?}", reply.error);
    settle(cx, &view, "French chosen", |studio| {
        studio.language == lasercraft::app_preferences::Language::French
    });
    click(cx, "rail-8");
    settle(cx, &view, "templates open", |studio| studio.templates_open);
    click(cx, "template-search");
    for word in ["maille", "stitch"] {
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(word);
        cx.run_until_parked();
        bounds(cx, "template-stitch-marker-bunny");
        assert!(cx.debug_bounds("template-placemat").is_none(), "{word}");
    }
    let _ = std::fs::remove_file(path);
}

/// The joint fit test tile opens its generator's options, and the recently
/// used row comes back after a restart.
#[gpui::test]
fn template_browser_fit_test_tile_and_recent_row_survive_a_restart(cx: &mut TestAppContext) {
    use lasercraft::generators::Generator;
    let path = std::env::temp_dir().join(format!(
        "lc-ui-recent-templates-{}-{:016x}.json",
        std::process::id(),
        rand::random::<u64>()
    ));
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    click(cx, "rail-8");
    settle(cx, &view, "templates open", |studio| studio.templates_open);
    click(cx, "template-category-tests");
    click(cx, "template-fit-test");
    settle(cx, &view, "fit test options open", |studio| {
        !studio.templates_open
            && matches!(
                studio.generator.as_ref().map(|d| &d.generator),
                Some(Generator::FitTest(_))
            )
    });
    settle(cx, &view, "fit test remembered", |studio| {
        studio.handle.preferences().recent_templates == ["fit-test"]
    });

    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    click(cx, "rail-8");
    settle(cx, &view, "templates open after restart", |studio| {
        studio.templates_open
    });
    bounds(cx, "template-recent-fit-test");
    std::fs::remove_file(path).unwrap();
}

/// Adds a bed photo from the panel by the zoom controls, marks the bed's
/// corners on the photo (starting over once) and shows the straightened
/// photo under the artwork; opacity, hide and remove follow.
#[gpui::test]
fn bed_photo_is_marked_on_the_photo_and_shown_under_the_artwork(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-bed-photo");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-bed.png", std::process::id()));
    image::RgbaImage::from_pixel(80, 60, image::Rgba([150, 120, 90, 255]))
        .save(&file)
        .unwrap();
    click(cx, "bed-photo-button");
    bounds(cx, "bed-photo-panel");
    moves_by_its_title(cx, &view, "bed-photo-panel");
    // The chooser's answer, as "Choose photo…" receives it.
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(
            super::FileAction::ImportBedPhoto,
            guard,
            Some(file.clone()),
            cx,
        );
    });
    settle(cx, &view, "photo added and marking open", |studio| {
        studio.document.bed_photo.is_some() && studio.bed_photo.marking.is_some()
    });
    let mark = |cx: &mut VisualTestContext| {
        for (x, y) in [(4., 3.), (76., 3.), (76., 57.), (4., 57.)] {
            bounds(cx, "bed-photo-picture");
            let (x0, y0, scale) =
                view.read_with(cx, |studio, _| studio.bed_photo.marker_place.get());
            cx.simulate_click(
                point(px(x0 + x * scale), px(y0 + y * scale)),
                Modifiers::none(),
            );
            cx.run_until_parked();
        }
    };
    mark(cx);
    click(cx, "bed-photo-start-over");
    assert_eq!(
        view.read_with(cx, |studio, _| studio.bed_photo.marking.clone()),
        Some(Vec::new())
    );
    // The photo is clicked as well where the window was moved to.
    moves_by_its_title(cx, &view, "bed-photo-corners");
    let prompt = window_title(cx, "bed-photo-corners").center();
    drag(cx, prompt, prompt + point(px(8.), px(12.)));
    mark(cx);
    view.read_with(cx, |studio, _| {
        let marks = studio.bed_photo.marking.as_ref().unwrap();
        assert_eq!(marks.len(), 4);
        assert!(
            (marks[2].x - 76.).abs() < 0.5 && (marks[2].y - 57.).abs() < 0.5,
            "{marks:?}"
        );
    });
    click(cx, "bed-photo-use");
    settle(cx, &view, "photo placed and straightened", |studio| {
        studio.bed_photo.marking.is_none()
            && studio
                .document
                .bed_photo
                .as_ref()
                .is_some_and(|photo| photo.corners.is_some())
            && studio.bed_photo.straightened_ready()
    });
    bounds(cx, "bed-photo-layer");
    let placed = view.read_with(cx, |studio, _| {
        studio.document.bed_photo.as_ref().unwrap().corners.unwrap()
    });
    // A new photo from the same spot (same size) keeps the corners, both as a
    // replacement and after the photo was removed, with no clicks.
    let second = dir.join(format!("{}-bed-2.png", std::process::id()));
    image::RgbaImage::from_pixel(80, 60, image::Rgba([90, 120, 150, 255]))
        .save(&second)
        .unwrap();
    let choose = |cx: &mut VisualTestContext, path: &std::path::Path| {
        view.update(cx, |studio, cx| {
            let guard = studio.guard();
            studio.accept_file_choice(
                super::FileAction::ImportBedPhoto,
                guard,
                Some(path.to_path_buf()),
                cx,
            );
        });
    };
    let sha = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            studio
                .document
                .bed_photo
                .as_ref()
                .map(|p| p.asset.info.sha256.clone())
        })
    };
    let first_sha = sha(cx);
    choose(cx, &second);
    settle(
        cx,
        &view,
        "second photo placed at the same corners",
        |studio| {
            studio.document.bed_photo.as_ref().is_some_and(|photo| {
                Some(&photo.asset.info.sha256) != first_sha.as_ref()
                    && photo.corners == Some(placed)
            }) && studio.bed_photo.marking.is_none()
        },
    );
    click(cx, "bed-photo-remove");
    settle(cx, &view, "photo removed before re-adding", |studio| {
        studio.document.bed_photo.is_none()
    });
    choose(cx, &file);
    settle(
        cx,
        &view,
        "re-added photo reuses the last corners",
        |studio| {
            studio
                .document
                .bed_photo
                .as_ref()
                .is_some_and(|photo| photo.corners == Some(placed))
                && studio.bed_photo.marking.is_none()
        },
    );
    let _ = std::fs::remove_file(&second);
    click(cx, "bed-photo-opacity-25");
    settle(cx, &view, "opacity changed", |studio| {
        studio.document.bed_photo.as_ref().unwrap().opacity == 0.25
    });
    click(cx, "bed-photo-visible");
    settle(cx, &view, "photo hidden", |studio| {
        studio.document.bed_photo.as_ref().unwrap().hidden
    });
    assert!(cx.debug_bounds("bed-photo-layer").is_none());
    // The photo is only a picture: no object was added for it.
    assert!(view.read_with(cx, |studio, _| studio.document.shapes.is_empty()));
    click(cx, "bed-photo-remove");
    settle(cx, &view, "photo removed", |studio| {
        studio.document.bed_photo.is_none()
    });
    let _ = std::fs::remove_file(file);
}

/// Bed photo corners are an app preference: a photo from the same spot is
/// placed at the corners marked in an earlier session, and newly marked
/// corners are saved for the next one.
#[gpui::test]
fn bed_photo_corners_marked_in_an_earlier_session_are_reused(cx: &mut TestAppContext) {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-bed-photo");
    std::fs::create_dir_all(&dir).unwrap();
    let id = format!("{}-{:016x}", std::process::id(), rand::random::<u64>());
    let path = dir.join(format!("{id}-settings.json"));
    let file = dir.join(format!("{id}-bed.png"));
    image::RgbaImage::from_pixel(80, 60, image::Rgba([150, 120, 90, 255]))
        .save(&file)
        .unwrap();
    let corners =
        json!([{"x":4.0,"y":3.0},{"x":76.0,"y":3.0},{"x":76.0,"y":57.0},{"x":4.0,"y":57.0}]);
    // An earlier session marked these corners on an 80 x 60 photo.
    {
        let earlier = SessionOwner::new_with_preferences(path.clone()).unwrap();
        let handle = earlier.client();
        let bed = handle.document();
        action(
            &handle,
            "set_bed_photo_corners",
            json!({"bed_photo_corners": {"pixel_width":80,"pixel_height":60,
                "bed_width_mm":bed.width_mm,"bed_height_mm":bed.height_mm,"corners":corners,
                "area":{"x":0.0,"y":0.0,"width":bed.width_mm,"height":bed.height_mm}}}),
        );
    }
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    view.update(cx, |studio, cx| {
        let guard = studio.guard();
        studio.accept_file_choice(
            super::FileAction::ImportBedPhoto,
            guard,
            Some(file.clone()),
            cx,
        );
    });
    settle(cx, &view, "photo placed at the saved corners", |studio| {
        studio.bed_photo.marking.is_none()
            && studio.document.bed_photo.as_ref().is_some_and(|photo| {
                photo
                    .corners
                    .is_some_and(|c| c[2].x == 76.0 && c[2].y == 57.0)
            })
    });
    // Marking again saves the new corners for the next session.
    view.update(cx, |studio, _| {
        studio.bed_photo_command(
            "set_bed_photo",
            json!({"corners": [{"x":5.0,"y":4.0},{"x":75.0,"y":4.0},{"x":75.0,"y":56.0},{"x":5.0,"y":56.0}]}),
            "Bed photo placed",
        );
    });
    settle(cx, &view, "new corners saved", |studio| {
        studio
            .handle
            .editor()
            .preferences
            .bed_photo_corners
            .is_some_and(|saved| saved.corners[2].x == 75.0)
    });
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored["bed_photo_corners"]["corners"][2]["x"], 75.0);
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(file);
}

/// "Add corner markers" puts the four markers on the canvas at the bed's
/// corners; a pasted photo showing them is placed with no clicks.
#[gpui::test]
fn bed_photo_with_corner_markers_places_itself(cx: &mut TestAppContext) {
    use lasercraft::{bed_markers, model::Point as BedPoint};
    let (view, cx) = open(cx, Studio::new());
    click(cx, "bed-photo-button");
    click(cx, "bed-photo-markers");
    settle(cx, &view, "markers added", |studio| {
        studio.document.shapes.len() == 14
    });
    let (w, h) = view.read_with(cx, |studio, _| {
        (studio.document.width_mm, studio.document.height_mm)
    });
    // A slightly tilted photo of the bed with the markers, 2 px per mm.
    let bed = [(0., 0.), (w, 0.), (w, h), (0., h)].map(|(x, y)| BedPoint { x, y });
    let seen = [
        (30., 20.),
        (2. * w - 10., 40.),
        (2. * w + 10., 2. * h),
        (10., 2. * h + 20.),
    ]
    .map(|(x, y)| BedPoint { x, y });
    let to_bed = lasercraft::bed_photo::Homography::between(seen, bed).unwrap();
    let img = image::RgbaImage::from_fn((2. * w + 40.) as u32, (2. * h + 40.) as u32, |x, y| {
        let at = to_bed
            .apply(BedPoint {
                x: f64::from(x) + 0.5,
                y: f64::from(y) + 0.5,
            })
            .unwrap();
        image::Rgba([
            if bed_markers::inked(w, h, at) {
                30
            } else {
                190
            },
            180,
            170,
            255,
        ])
    });
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image {
        format: gpui::ImageFormat::Png,
        bytes: png,
        id: 0,
    }));
    click(cx, "bed-photo-paste");
    settle(cx, &view, "pasted photo placed by its markers", |studio| {
        studio
            .document
            .bed_photo
            .as_ref()
            .is_some_and(|photo| photo.corners.is_some())
            && studio.bed_photo.straightened_ready()
    });
    view.read_with(cx, |studio, _| {
        assert!(studio.bed_photo.marking.is_none());
        let photo = studio.document.bed_photo.as_ref().unwrap();
        assert_eq!(photo.area, bed_markers::area(w, h));
        let to_photo = lasercraft::bed_photo::Homography::between(bed, seen).unwrap();
        let a = photo.area;
        let want = [
            (a.x, a.y),
            (a.x + a.width, a.y),
            (a.x + a.width, a.y + a.height),
            (a.x, a.y + a.height),
        ];
        for (got, (x, y)) in photo.corners.unwrap().iter().zip(want) {
            let want = to_photo.apply(BedPoint { x, y }).unwrap();
            assert!(
                (got.x - want.x).hypot(got.y - want.y) < 2.,
                "{got:?} {want:?}"
            );
        }
    });
}

/// "From phone…" shows a QR code for a page this computer serves; a photo
/// the phone posts there is added and opens corner marking. A pasted photo
/// and a file dropped on the panel go the same way.
#[gpui::test]
fn bed_photo_from_a_phone_paste_or_drop_opens_corner_marking(cx: &mut TestAppContext) {
    use std::io::{Read, Write};
    let (view, cx) = open(cx, Studio::new());
    let png = |shade: u8| {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(80, 60, image::Rgba([shade, 120, 90, 255]))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    };
    let photo_hash = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            studio
                .document
                .bed_photo
                .as_ref()
                .map(|photo| photo.asset.info.sha256.clone())
        })
    };
    click(cx, "bed-photo-button");
    // The button serves on the network address; a test machine may have
    // none, so serve on loopback.
    view.update(cx, |studio, cx| {
        studio.start_phone_upload(std::net::Ipv4Addr::LOCALHOST.into(), cx);
        cx.notify();
    });
    bounds(cx, "bed-photo-qr");
    let url = view.read_with(cx, |studio, _| {
        studio.bed_photo.phone.as_ref().unwrap().upload.url.clone()
    });
    let (host, token) = url.trim_start_matches("http://").split_once('/').unwrap();
    // The phone's page sends the photo it took.
    let photo = png(150);
    let mut phone = std::net::TcpStream::connect(host).unwrap();
    write!(
        phone,
        "POST /{token} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n\r\n",
        photo.len()
    )
    .unwrap();
    phone.write_all(&photo).unwrap();
    let mut response = String::new();
    phone.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    settle(cx, &view, "phone photo added and marking open", |studio| {
        studio.document.bed_photo.is_some()
            && studio.bed_photo.marking.is_some()
            && studio.bed_photo.phone.is_none()
    });
    bounds(cx, "bed-photo-marker");
    assert!(cx.debug_bounds("bed-photo-qr").is_none());
    let from_phone = photo_hash(cx);
    click(cx, "bed-photo-cancel");

    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image {
        format: gpui::ImageFormat::Png,
        bytes: png(60),
        id: 0,
    }));
    click(cx, "bed-photo-paste");
    settle(cx, &view, "pasted photo added and marking open", |studio| {
        studio.bed_photo.marking.is_some()
    });
    let pasted = photo_hash(cx);
    assert_ne!(pasted, from_phone);
    click(cx, "bed-photo-cancel");

    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/ui-bed-photo");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{}-dropped.png", std::process::id()));
    std::fs::write(&file, png(20)).unwrap();
    let position = center(cx, "bed-photo-panel");
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths([file.clone()].into_iter().collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position });
    cx.simulate_event(gpui::FileDropEvent::Ended);
    settle(
        cx,
        &view,
        "dropped photo added and marking open",
        |studio| studio.bed_photo.marking.is_some(),
    );
    assert_ne!(photo_hash(cx), pasted);
    let _ = std::fs::remove_file(file);

    // A page opened for one project closes when another project opens, so
    // its photo can't land in the wrong project.
    view.update(cx, |studio, cx| {
        studio.start_phone_upload(std::net::Ipv4Addr::LOCALHOST.into(), cx);
        cx.notify();
    });
    let url = view.read_with(cx, |studio, _| {
        studio.bed_photo.phone.as_ref().unwrap().upload.url.clone()
    });
    let reply = view.read_with(cx, |studio, _| {
        studio.handle.action("new_project", json!({}), false)
    });
    assert!(reply.ok, "{reply:?}");
    settle(
        cx,
        &view,
        "phone page closed with the project change",
        |studio| studio.bed_photo.phone.is_none() && studio.document.bed_photo.is_none(),
    );
    let host = url.trim_start_matches("http://").split('/').next().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::net::TcpStream::connect(host).is_ok() {
        assert!(
            std::time::Instant::now() < deadline,
            "phone page still served"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[gpui::test]
fn settings_switch_the_app_to_dark_and_keep_it(cx: &mut TestAppContext) {
    use lasercraft::app_preferences::Appearance;
    let path = std::env::temp_dir().join(format!(
        "lc-ui-appearance-{}-{:016x}.json",
        std::process::id(),
        rand::random::<u64>()
    ));
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    // Follow system by default; the test window is light.
    assert_eq!(handle.preferences().appearance, Appearance::System);
    assert_eq!(theme::palette(), &theme::LIGHT);
    for (step, expected) in [(1, Appearance::Light), (2, Appearance::Dark)] {
        click(cx, "application-settings");
        click(cx, "editor-menu-appearance");
        settle(cx, &view, &format!("appearance step {step}"), |studio| {
            studio.appearance == expected
        });
    }
    // The next frame draws dark, text fields included, and the choice is saved.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(theme::palette(), &theme::DARK);
    cx.update(|_, cx| {
        assert_eq!(
            gpui_kit::base::Theme::global(cx).appearance,
            gpui_kit::base::ThemeAppearance::Dark
        )
    });
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored["appearance"], "dark");
    // A preference set from the CLI or MCP reaches the open window too.
    action(&handle, "set_appearance", json!({"appearance": "system"}));
    settle(cx, &view, "follows system again", |studio| {
        studio.appearance == Appearance::System
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(theme::palette(), &theme::LIGHT);
    std::fs::remove_file(path).unwrap();
}

/// "From camera" takes a still off the UI thread and adds it like any other
/// photo; a missing camera says so, and a photo taken for a project that has
/// since been closed is not added to the next one.
#[gpui::test]
fn bed_photo_from_the_camera_is_added_or_explains_why_not(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let png = || {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(80, 60, image::Rgba([90, 120, 150, 255]))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    };
    click(cx, "bed-photo-button");
    #[cfg(all(target_os = "linux", feature = "camera"))]
    bounds(cx, "bed-photo-camera");
    view.update(cx, |studio, cx| {
        studio.take_camera_photo(|| Err("No camera found on this computer".into()), cx);
        assert!(studio.bed_photo.camera_busy);
    });
    settle(cx, &view, "missing camera explained", |studio| {
        !studio.bed_photo.camera_busy && studio.message == "No camera found on this computer"
    });
    assert!(view.read_with(cx, |studio, _| studio.document.bed_photo.is_none()));

    // The project changes while the photo is being taken.
    view.update(cx, |studio, cx| {
        studio.take_camera_photo(move || Ok(png()), cx);
        studio.metadata.document_id = "another project".into();
    });
    settle(cx, &view, "stale camera photo dropped", |studio| {
        !studio.bed_photo.camera_busy && studio.message == "Project changed; camera photo not added"
    });
    let reply = view.read_with(cx, |studio, _| {
        studio.handle.action("new_project", json!({}), false)
    });
    assert!(reply.ok, "{reply:?}");
    settle(cx, &view, "new project shown", |studio| {
        studio.metadata.document_id != "another project"
    });
    assert!(view.read_with(cx, |studio, _| studio.document.bed_photo.is_none()));

    view.update(cx, |studio, cx| {
        studio.take_camera_photo(move || Ok(png()), cx)
    });
    settle(cx, &view, "camera photo added and marking open", |studio| {
        studio.document.bed_photo.is_some() && studio.bed_photo.marking.is_some()
    });
}

/// Selecting opens Object, a layer opens Layer, and a panel chosen by hand stays
/// while the selection moves. Run order stays in front. Preview, Framing and
/// Process are under each of the three.
#[gpui::test]
fn the_right_row_follows_the_selection(cx: &mut TestAppContext) {
    use lasercraft::panels::{Dock, Panel};
    let (view, cx) = open(cx, Studio::new());
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| s.panels.shown_tab(Dock::Right, 0).unwrap())
    };
    assert_eq!(shown(cx), Panel::Machine);
    assert!(cx.debug_bounds("process").is_some());
    draw_rectangle(cx, &view);
    assert_eq!(shown(cx), Panel::Object);
    for selector in [
        "object-tab-title",
        "corner-radius",
        "layer-button",
        "process",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(cx.debug_bounds("mode-0").is_none());
    let layer = view.read_with(cx, |s, _| s.document.cut_list()[0].layer);
    click(cx, &format!("layer-row-{layer}"));
    assert_eq!(shown(cx), Panel::Layer);
    for selector in ["mode-0", "process"] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    click(cx, "panel-tab-machine");
    cx.simulate_keystrokes("secondary-a");
    cx.run_until_parked();
    assert_eq!(shown(cx), Panel::Machine);
    assert!(cx.debug_bounds("process").is_some());

    let select = |cx: &mut VisualTestContext, at: (f32, f32), objects: usize| {
        let at = bed_point(cx, &view, at);
        cx.simulate_click(at, Modifiers::none());
        settle(cx, &view, "selection", |s| {
            s.selection.observed.targets.len() == objects
        });
    };
    let inside = view.read_with(cx, |s, _| {
        let (x, y, width, height) = s.document.shapes[0].bounds();
        ((x + width / 2.) as f32, (y + height / 2.) as f32)
    });
    click(cx, "rail-0");
    select(cx, (290., 290.), 0);
    click(cx, "panel-tab-run_order");
    select(cx, inside, 1);
    assert_eq!(shown(cx), Panel::RunOrder);

    // Selecting by pressing and dragging still moves the object: bringing
    // Object forward does not end the drag.
    select(cx, (290., 290.), 0);
    click(cx, "panel-tab-machine");
    let from = bed_point(cx, &view, inside);
    let to = bed_point(cx, &view, (inside.0 + 20., inside.1));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    settle(cx, &view, "moved", |s| {
        let (x, _, width, _) = s.document.shapes[0].bounds();
        (x + width / 2. - f64::from(inside.0) - 20.).abs() < 1.
    });
    assert_eq!(shown(cx), Panel::Object);
}

/// Object and Layer side by side have one set of tool settings: a click moves
/// them, and each changes only what it is for.
#[gpui::test]
fn object_and_layer_in_view_share_the_tool_settings(cx: &mut TestAppContext) {
    use lasercraft::panels::{Dock, Panel, Target};
    let (view, cx) = open(cx, Studio::new());
    cx.simulate_resize(size(px(1400.), px(1100.)));
    let ids = three_on_a_layer(cx, &view);
    let handle = view.read_with(cx, |s, _| s.handle.clone());
    let one = [lasercraft::composition::SelectionTarget::Shape { id: ids[0] }];
    action(
        &handle,
        "customise_targets",
        json!({"targets": one, "customise": true}),
    );
    click_object(cx, &view, ids[0]);
    view.update(cx, |s, cx| {
        let mut layout = s.panels.clone();
        let split = Target::Split {
            dock: Dock::Right,
            index: 1,
        };
        layout.move_panel(Panel::Layer, split).unwrap();
        layout.activate(Panel::Object);
        s.set_panel_layout(layout, cx);
        cx.notify();
    });
    cx.run_until_parked();
    let power = |cx: &mut VisualTestContext| {
        view.read_with(cx, |s, _| {
            [0, 1].map(|i| {
                let a = s.document.vector_assignment(ids[i]).unwrap();
                a.score.settings.power_percent
            })
        })
    };
    let (object, layer) = (bounds(cx, "object-panel"), bounds(cx, "layer-panel"));
    let set = |cx: &mut VisualTestContext, panel: Bounds<Pixels>, value: &str| {
        let field = bounds(cx, "processing-input-0");
        assert!(panel.contains(&field.center()), "{field:?} in {panel:?}");
        click(cx, "processing-input-0");
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    set(cx, object, "31");
    settle(cx, &view, "the object", |s| {
        s.document
            .vector_assignment(ids[0])
            .unwrap()
            .score
            .settings
            .power_percent
            == 31.
    });
    let before = power(cx)[1];
    assert_ne!(before, 31.);
    click(cx, "tool-settings-here");
    set(cx, layer, "52");
    settle(cx, &view, "the layer", |s| {
        s.document
            .vector_assignment(ids[1])
            .unwrap()
            .score
            .settings
            .power_percent
            == 52.
    });
    assert_eq!(power(cx), [31., 52.]);
}

/// In French the window draws French, while what the CLI and MCP read of it
/// (its message, its menu entries) stays English.
#[gpui::test]
fn french_is_drawn_and_never_reported(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!(
        "lc-ui-language-{}-{:016x}.json",
        std::process::id(),
        rand::random::<u64>()
    ));
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let (view, cx) = open(cx, Studio::new_with_handle(false, owner));
    let width =
        |cx: &mut VisualTestContext| cx.debug_bounds("bed-photo-button").unwrap().size.width;
    let english = width(cx);
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let reply = handle.action("set_language", json!({"language": "french"}), false);
    assert!(reply.ok, "{:?}", reply.error);
    settle(cx, &view, "French chosen", |studio| {
        studio.language == lasercraft::app_preferences::Language::French
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_ne!(width(cx), english, "Photo is not as wide as Bed photo");
    draw_rectangle(cx, &view);
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.message, "Rectangle created");
        assert_eq!(studio.message.shown, "Rectangle créé");
    });
    let _ = std::fs::remove_file(path);
}

/// Against an edge of the bed, which cuts off what is past it, the sizes go to
/// the other side of the selection or inside it.
#[gpui::test]
fn sizes_on_the_drawing_stay_on_the_bed(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, Studio::new());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    for (n, (x, y, width, height)) in [
        (0., 0., 30., 45.),
        (255., 245., 45., 55.),
        (0., 0., 300., 300.),
    ]
    .into_iter()
    .enumerate()
    {
        let id = action(
            &handle,
            "add_rectangle",
            json!({"x":x,"y":y,"width":width,"height":height}),
        )["id"]
            .as_u64()
            .unwrap();
        action(
            &handle,
            "select_targets",
            json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
        );
        settle(cx, &view, "drawn and selected", |s| {
            s.document.shapes.len() == n + 1
                && s.selection.observed.targets
                    == [lasercraft::composition::SelectionTarget::Shape { id }]
        });
        let (start, end) = (
            bed_point(cx, &view, (0., 0.)),
            bed_point(cx, &view, (300., 300.)),
        );
        for name in ["size-width", "size-height"] {
            let label = cx.debug_bounds(name).unwrap();
            assert!(
                label.left() >= start.x
                    && label.top() >= start.y
                    && label.right() <= end.x
                    && label.bottom() <= end.y,
                "{name} of {width} × {height}: {label:?}"
            );
        }
    }
}

/// Two squares, one of them held by tabs, both cut.
fn two_cut_squares(studio: &Studio) {
    let handle = &studio.handle;
    let ids = [20., 80.].map(|x| handle.add_rectangle(x, 20., 40., 40.).unwrap());
    for id in ids {
        action(
            handle,
            "set_targets_processing_mode",
            json!({"targets":[{"kind":"shape","id":id}],"mode":"cut"}),
        );
    }
    action(
        handle,
        "patch_targets_process_settings",
        json!({"targets":[{"kind":"shape","id":ids[1]}],"mode":"cut","patch":{"tabs_enabled":true}}),
    );
}

/// Where a control of the 3D preview is. Unlike `bounds`, this never scrolls
/// the Properties panel behind it.
fn piece_bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.run_until_parked();
    cx.debug_bounds(selector).expect(selector)
}

fn piece_click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = piece_bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn preview_turns_the_finished_piece_in_3d(cx: &mut TestAppContext) {
    let studio = Studio::new();
    two_cut_squares(&studio);
    let (view, cx) = open(cx, studio);
    let before = view.read_with(cx, |studio, _| studio.handle.document_snapshot());
    view.update(cx, |studio, cx| studio.start_preview(cx));
    settle(cx, &view, "preview", |studio| {
        studio.scene == Scene::Preview
    });
    piece_click(cx, "preview-3d");
    settle(cx, &view, "picture", |s| s.piece_view.has_picture());
    view.read_with(cx, |studio, _| {
        let piece = studio.piece_view.piece().unwrap();
        assert_eq!((piece.parts.len(), piece.held.len()), (2, 1));
        // It opens on the finished piece, on the bed as no sheet is known.
        assert_eq!(studio.piece_view.progress, 1.);
        assert_eq!(studio.piece_view.sheet().unwrap().size(), (300., 300.));
    });
    // Every control fits, at the smallest usual size too.
    for (width, height) in [(1100., 740.), (1600., 900.)] {
        resize(cx, width, height);
        for name in [
            "piece-picture",
            "piece-in-place",
            "piece-hidden",
            "piece-leftover",
            "piece-thickness",
            "piece-reset",
            "piece-play",
            "piece-end",
            "piece-notes",
        ] {
            let at = piece_bounds(cx, name);
            assert!(
                at.right() <= px(width) && at.bottom() <= px(height) && at.size.height > px(0.),
                "{name}: {at:?}"
            );
        }
        assert!(piece_bounds(cx, "piece-picture").size.height > px(400.));
    }
    let camera = |cx: &mut VisualTestContext| view.read_with(cx, |s, _| s.piece_view.camera);
    let start = camera(cx);
    // The mouse turns, moves with Shift, and the wheel zooms.
    let middle = piece_bounds(cx, "piece-picture").center();
    drag(cx, middle, middle + point(px(80.), px(-40.)));
    let turned = camera(cx);
    assert!(turned.turn != start.turn && turned.tilt < start.tilt);
    assert_eq!(turned.pan, start.pan);
    cx.simulate_event(gpui::ScrollEvent {
        position: middle,
        delta: gpui::ScrollDelta::Lines(point(0., 2.)),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    assert!(camera(cx).zoom > 1.2);
    piece_click(cx, "piece-reset");
    assert_eq!(camera(cx), start);
    // The keyboard does the same.
    cx.simulate_keystrokes("left up shift-right +");
    let keyed = camera(cx);
    assert!(keyed.turn != start.turn && keyed.tilt > start.tilt);
    assert!(keyed.pan[0] > 0. && keyed.zoom > 1.);
    cx.simulate_keystrokes("0 end p l");
    view.read_with(cx, |studio, _| {
        let shown = &studio.piece_view;
        assert_eq!((shown.camera, shown.progress), (start, 1.));
        assert_eq!(
            shown.cut_out,
            lasercraft_ui_model::piece_view::CutOut::Apart
        );
        assert!(!shown.leftover);
    });
    // Laser path and 3D keep the same place in the work.
    cx.simulate_keystrokes("pageup pageup pageup pageup pageup");
    let share = |s: &Studio| s.preview_playback.as_ref().unwrap().work_share().unwrap();
    piece_click(cx, "preview-path");
    assert!(view.read_with(cx, |s, _| (share(s) - 0.75).abs() < 1e-9));
    piece_click(cx, "preview-3d");
    assert!(view.read_with(cx, |s, _| (s.piece_view.progress - 0.75).abs() < 1e-9));
    // From the finished piece, playing starts again at the untouched sheet.
    piece_click(cx, "piece-end");
    view.update(cx, |studio, _| {
        studio.toggle_preview_playback();
        assert!(studio.piece_view.playing);
        assert_eq!(studio.piece_view.progress, 0.);
        studio.toggle_preview_playback();
    });
    piece_click(cx, "piece-start");
    cx.simulate_keystrokes("space");
    assert!(view.read_with(cx, |s, _| s.piece_view.playing));
    // Nothing of this touches the design.
    let after = view.read_with(cx, |studio, _| studio.handle.document_snapshot());
    assert_eq!(before.0, after.0);
    assert_eq!(before.1.revision, after.1.revision);
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |studio, _| {
        assert_eq!(studio.scene, Scene::Editor);
        assert!(!studio.piece_view.has_picture());
        // The next Preview opens finished again.
        assert_eq!(studio.piece_view.progress, 1.);
    });
}

#[gpui::test]
fn the_sheet_of_the_3d_preview_is_typed_and_not_saved(cx: &mut TestAppContext) {
    let studio = Studio::new();
    two_cut_squares(&studio);
    let (view, cx) = open(cx, studio);
    view.update(cx, |studio, cx| {
        studio.piece_view.shown = true;
        studio.start_preview(cx);
    });
    settle(cx, &view, "picture", |s| s.piece_view.has_picture());
    let revision = view.read_with(cx, |s, _| s.handle.document_snapshot().1.revision);
    let size = |cx: &mut VisualTestContext| {
        view.read_with(cx, |studio, _| {
            let sheet = studio.piece_view.sheet().unwrap();
            (sheet.size(), sheet.thickness_mm)
        })
    };
    let type_in = |cx: &mut VisualTestContext, field: &'static str, text: &str| {
        piece_click(cx, field);
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    type_in(cx, "piece-width", "160");
    assert_eq!(size(cx), ((160., 300.), 3.));
    settle(cx, &view, "new sheet", |s| s.piece_view.piece().is_some());
    // Leaving a field takes its value and keeps the next one ready to type in.
    piece_click(cx, "piece-width");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("170");
    piece_click(cx, "piece-height");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("290");
    cx.simulate_keystrokes("enter");
    assert_eq!(size(cx), ((170., 290.), 3.));
    type_in(cx, "piece-width", "160");
    type_in(cx, "piece-height", "300");
    type_in(cx, "piece-thickness", "5");
    assert_eq!(size(cx), ((160., 300.), 5.));
    // Not a size: said so, and the sheet stays.
    type_in(cx, "piece-height", "0");
    assert_eq!(size(cx), ((160., 300.), 5.));
    view.read_with(cx, |studio, _| {
        assert_eq!(
            studio.message,
            "Enter a sheet width and height from 1 mm to 3 m"
        );
        assert_eq!(studio.handle.document_snapshot().1.revision, revision);
    });
    // It stays for this design while the window is open.
    view.update(cx, |studio, cx| {
        studio.close_preview();
        studio.start_preview(cx);
    });
    settle(cx, &view, "picture again", |s| s.piece_view.has_picture());
    assert_eq!(size(cx), ((160., 300.), 5.));
}

#[gpui::test]
fn preview_shows_a_picture_and_pen_lines_in_3d_and_says_what_it_cannot_show(
    cx: &mut TestAppContext,
) {
    let (view, cx) = open(cx, Studio::new());
    let path = std::env::temp_dir().join(format!("lasercraft-ui-3d-{}.png", std::process::id()));
    std::fs::write(
        &path,
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
    )
    .unwrap();
    let imported = view.read_with(cx, |studio, _| {
        studio
            .handle
            .action("import_bitmap_file", json!({"path":path}), false)
    });
    std::fs::remove_file(&path).unwrap();
    assert!(imported.ok, "{imported:?}");
    settle(cx, &view, "picture imported", |s| {
        s.active_bitmap().is_some()
    });
    view.update(cx, |studio, cx| studio.start_preview(cx));
    settle(cx, &view, "the path of a picture", |s| {
        s.scene == Scene::Preview && !s.piece_view.shown
    });
    cx.run_until_parked();
    bounds(cx, "preview-pictures-note");
    view.read_with(cx, |studio, _| {
        let playback = studio.preview_playback.as_ref().unwrap();
        assert!(playback.total_mm > 0. && playback.ratio() == 1.);
    });
    click(cx, "preview-3d");
    settle(cx, &view, "3D", |s| s.piece_view.has_picture());
    view.read_with(cx, |studio, _| {
        let surface = &studio.piece_view.piece().unwrap().surface;
        assert!(
            surface
                .kind
                .contains(&(lasercraft::finished_piece::MarkKind::Image as u8))
        );
    });
    // A pen's lines are drawn on the same sheet.
    view.update(cx, |studio, _| studio.close_preview());
    let handle = view.read_with(cx, |studio, _| studio.handle.clone());
    let line = handle.add_rectangle(10., 10., 20., 20.).unwrap();
    action(&handle, "set_tool", json!({"tool":"pen"}));
    settle(cx, &view, "pen", |s| {
        s.document.shape_tool(line) == lasercraft::tool::Tool::Pen
    });
    view.update(cx, |studio, cx| studio.start_preview(cx));
    settle(cx, &view, "3D with the pen", |s| {
        s.piece_view.piece().is_some_and(|piece| {
            use lasercraft::finished_piece::MarkKind;
            let shows = |kind| piece.surface.kind.contains(&(kind as u8));
            shows(MarkKind::Image) && shows(MarkKind::Scored)
        })
    });
    // A print beside the engraved picture: the path shows both, and 3D says
    // what it leaves out.
    view.update(cx, |studio, _| studio.close_preview());
    action(&handle, "set_tool", json!({"tool":"inkjet"}));
    settle(cx, &view, "print", |s| s.prints_something());
    view.update(cx, |studio, cx| studio.start_preview(cx));
    settle(cx, &view, "the printed side", |s| {
        s.scene == Scene::Preview && !s.piece_view.shown
    });
    cx.run_until_parked();
    bounds(cx, "preview-pictures-note");
    bounds(cx, "preview-print-note");
    view.read_with(cx, |studio, _| {
        let geometry = studio.preview_geometry.as_ref().unwrap();
        assert!(
            geometry
                .outlines
                .iter()
                .any(|outline| outline.image.is_some())
        );
    });
    click(cx, "preview-3d");
    settle(cx, &view, "3D beside the print", |s| {
        s.piece_view.has_picture()
    });
    cx.run_until_parked();
    bounds(cx, "preview-print-note");
    // What it cannot show, it says.
    let reason = lasercraft::finished_piece::FinishedPieceError::TooDetailed.to_string();
    view.update(cx, |studio, cx| {
        studio.piece_view.fail(reason.clone());
        cx.notify();
    });
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert_eq!(s.piece_view.failure(), Some(reason.as_str()));
    });
    piece_bounds(cx, "piece-status");
}

#[gpui::test]
fn the_3d_preview_takes_the_largest_marked_area_as_the_sheet(cx: &mut TestAppContext) {
    use super::marking_ui::{Area, Circle, Point as Marked, Shape as Marking};
    let studio = Studio::new();
    two_cut_squares(&studio);
    let (view, cx) = open(cx, studio);
    let at = |x, y| Marked { x, y };
    view.update(cx, |studio, cx| {
        studio.marking.areas = vec![
            Area {
                id: "round".into(),
                shape: Marking::Circle,
                points: vec![at(20., 50.), at(80., 50.), at(50., 20.)],
                circle: Some(Circle {
                    center: at(50., 50.),
                    radius_mm: 30.,
                    bounds_mm: (20., 20., 60., 60.),
                }),
            },
            Area {
                id: "sheet".into(),
                shape: Marking::Rectangle,
                points: vec![at(150., 90.), at(10., 10.)],
                circle: None,
            },
        ];
        studio.piece_view.shown = true;
        studio.start_preview(cx);
    });
    settle(cx, &view, "picture", |s| s.piece_view.has_picture());
    view.read_with(cx, |studio, _| {
        let sheet = studio.piece_view.sheet().unwrap();
        assert_eq!(sheet.ends(), [10., 10., 150., 90.]);
        assert_eq!(
            sheet.size_from,
            lasercraft_ui_model::piece_view::Source::Known
        );
    });
    // The round one alone.
    view.update(cx, |studio, cx| {
        studio.close_preview();
        studio.marking.areas.pop();
        studio.start_preview(cx);
    });
    settle(cx, &view, "round sheet", |s| s.piece_view.has_picture());
    view.read_with(cx, |studio, _| {
        let sheet = studio.piece_view.sheet().unwrap();
        assert_eq!((sheet.size(), sheet.outline.len()), ((60., 60.), 128));
        assert!(studio.piece_view.piece().unwrap().beside_sheet);
    });
}
