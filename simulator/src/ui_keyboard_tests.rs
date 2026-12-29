//! In-process operator window driven from the keyboard against a loopback
//! operator that holds command replies until the test releases them (REL-065).
use super::OperatorUi;
use gpui_kit::{
    self as gpui, AppContext, Entity, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext, px,
    size,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Operator {
    status: &'static str,
    head: Value,
    commands: Vec<String>,
    held: Vec<(String, TcpStream)>,
}

/// Answers queries at once with `status`; records and holds every command.
fn operator() -> (u16, Arc<Mutex<Operator>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let shared = Arc::new(Mutex::new(Operator::default()));
    let operator = shared.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_err() {
                continue;
            }
            let command = serde_json::from_str::<Value>(&line).unwrap();
            let action = command["action"].as_str().unwrap().to_owned();
            let mut operator = operator.lock().unwrap();
            match action.as_str() {
                "query" => {
                    let _ = writeln!(stream, "{}", reply(operator.status, &operator.head));
                }
                "log" => {
                    let _ = writeln!(stream, "{}", json!({"ok":true,"entries":[]}));
                }
                _ => {
                    if action == "head" {
                        operator.head = command["value"].clone();
                    }
                    operator.commands.push(action.clone());
                    operator.held.push((action, stream));
                }
            }
        }
    });
    (port, shared)
}

fn reply(status: &str, head: &Value) -> Value {
    json!({"ok":true,"state":{"status":status,"head":head}})
}

/// Sends the held replies to `only` (or all of them), reporting `status`.
fn release(operator: &Mutex<Operator>, only: Option<&str>, status: &'static str) {
    let mut operator = operator.lock().unwrap();
    operator.status = status;
    let held = std::mem::take(&mut operator.held);
    for (action, mut stream) in held {
        if only.is_some_and(|only| only != action) {
            operator.held.push((action, stream));
        } else {
            writeln!(stream, "{}", reply(status, &operator.head)).unwrap();
        }
    }
}

fn count(operator: &Mutex<Operator>, action: &str) -> usize {
    let operator = operator.lock().unwrap();
    operator.commands.iter().filter(|c| *c == action).count()
}

/// Runs the poll loop and reply tasks, which use real threads, until `ready`.
fn settle(
    cx: &mut VisualTestContext,
    view: &Entity<OperatorUi>,
    what: &str,
    ready: impl Fn(&OperatorUi) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if view.read_with(cx, |ui, _| ready(ui)) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Tab to the next control and press Enter, key-down and key-up, as GPUI
/// turns Enter into a click on key-up.
fn tab_enter(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("tab enter");
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
}

/// Tab and Enter round every control. Only enabled controls take focus.
fn sweep(cx: &mut VisualTestContext) {
    for _ in 0..12 {
        tab_enter(cx);
    }
}

/// The operator window, connected to the operator on `port`.
fn open<'a>(
    cx: &'a mut TestAppContext,
    port: u16,
    runtime: &tokio::runtime::Runtime,
) -> (Entity<OperatorUi>, &'a mut VisualTestContext) {
    // Replies finish on the operator runtime's threads, as in the app.
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    // Wrapped in the toolkit's Root, as `run` opens it; Root owns Tab.
    let mut built = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let shutdown = Arc::new(AtomicBool::new(false));
        let handle = runtime.handle().clone();
        let view =
            cx.new(|cx| OperatorUi::new(port, "operator-test".into(), shutdown, true, handle, cx));
        built = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = built.unwrap();
    cx.simulate_resize(size(px(1120.), px(780.)));
    settle(cx, &view, "connected", |ui| {
        ui.connected && ui.state.is_some()
    });
    (view, cx)
}

#[gpui::test]
fn keyboard_start_and_stop_admit_one_request_while_replies_are_pending(cx: &mut TestAppContext) {
    let (port, operator) = operator();
    operator.lock().unwrap().status = "WORK_PREPARED";
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (view, cx) = open(cx, port, &runtime);
    let admitted = |cx: &mut VisualTestContext| view.read_with(cx, |ui, _| ui.requests.generation);
    let delivered = |cx: &mut VisualTestContext, what: &str| {
        let sent = admitted(cx) as usize;
        settle(cx, &view, what, |_| {
            operator.lock().unwrap().commands.len() == sent
        });
    };

    // Start from the keyboard: the first enabled control is the silver Start.
    for _ in 0..12 {
        tab_enter(cx);
        if admitted(cx) > 0 {
            break;
        }
    }
    delivered(cx, "Start sent");
    assert_eq!(operator.lock().unwrap().commands, ["start"]);

    // While Start's reply is pending no control admits another ordinary
    // request, and Stop is admitted once however often it is pressed.
    sweep(cx);
    sweep(cx);
    delivered(cx, "Stop sent");
    assert_eq!(operator.lock().unwrap().commands, ["start", "stop"]);

    // Stop's reply arrives first. Start's is still pending, so Start stays
    // refused although the machine reports a prepared job again.
    release(&operator, Some("stop"), "WORK_PREPARED");
    settle(cx, &view, "Stop finished", |ui| {
        ui.requests.stop_pending.is_none()
    });
    sweep(cx);
    delivered(cx, "Stop sent again");
    assert_eq!(count(&operator, "start"), 1);

    // Once the old reply arrives, Start is admitted again, once.
    release(&operator, None, "WORK_PREPARED");
    settle(cx, &view, "controls reopen", |ui| !ui.requests.busy);
    sweep(cx);
    delivered(cx, "second Start sent");
    assert_eq!(count(&operator, "start"), 2);
    release(&operator, None, "WORK_PREPARED");
    drop(view);
    drop(runtime);
}

#[gpui::test]
fn the_window_fits_another_module_except_during_a_job(cx: &mut TestAppContext) {
    let (port, operator) = operator();
    {
        let mut operator = operator.lock().unwrap();
        operator.status = "IDLE";
        operator.head = json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0});
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (view, cx) = open(cx, port, &runtime);
    let click = |cx: &mut VisualTestContext, selector: &'static str| {
        let bounds = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
    };
    for (selector, side, code) in [
        ("sim-drived-43", "drived", 43),
        ("sim-driving-24", "driving", 24),
        ("sim-driving-15", "driving", 15),
    ] {
        click(cx, selector);
        settle(cx, &view, "head sent", |_| {
            operator.lock().unwrap().head[side] == code
        });
        release(&operator, None, "IDLE");
        settle(cx, &view, "head shown", |ui| {
            !ui.requests.busy && ui.state.as_ref().unwrap()["head"][side] == code
        });
    }
    // The other fields of the head are kept.
    let fitted = json!({"driving":15,"drived":43,"drivingLock":1,"drivingError":0});
    assert_eq!(operator.lock().unwrap().head, fitted);

    operator.lock().unwrap().status = "WORK_STARTED";
    settle(cx, &view, "job running", |ui| {
        ui.state.as_ref().unwrap()["status"] == "WORK_STARTED"
    });
    click(cx, "sim-drived-44");
    assert_eq!(view.read_with(cx, |ui, _| ui.requests.generation), 3);
    drop(view);
    drop(runtime);
}
