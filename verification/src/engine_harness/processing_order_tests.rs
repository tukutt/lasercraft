//! The owner takes an upload whatever it is doing when the upload is queued.
//! Its thread is held at each of its clock readings in turn; the test then
//! lets it go on, as the scheduler does by chance on a busy computer.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Hold {
    readings: AtomicUsize,
    held: (flume::Sender<()>, flume::Receiver<()>),
    release: (flume::Sender<()>, flume::Receiver<()>),
}
impl Hold {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            readings: AtomicUsize::new(0),
            held: flume::bounded(1),
            release: flume::bounded(1),
        })
    }
    /// Holds the owner just after its `reading`th look at the clock from now.
    fn at(&self, reading: usize) {
        self.readings.store(reading, Ordering::SeqCst);
    }
    fn wait(&self) {
        self.held.1.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    fn looked(&self) {
        if thread::current().name() == Some(OWNER)
            && self
                .readings
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                == Ok(1)
        {
            self.held.0.send(()).unwrap();
            self.release
                .1
                .recv_timeout(Duration::from_secs(5))
                .expect("held owner watchdog");
        }
    }
    fn release(&self) {
        self.release.0.send(()).unwrap();
    }
}
const OWNER: &str = "device-connection";

fn held_fixture() -> (Fixture, Arc<Hold>) {
    let f = Fixture::new(true);
    let hold = Hold::new();
    let holding = hold.clone();
    *f.h.clock().unwrap().after_now.lock().unwrap() = Some(Arc::new(move || holding.looked()));
    (f, hold)
}

fn upload_with_the_owner_held(reading: usize, queued_first: bool) {
    let (mut f, hold) = held_fixture();
    let c = f.prepare();
    let _ = f.idle_read();
    let rs = f.h.clock().unwrap().observe_registrations().unwrap();
    let begin = || {
        f.s.begin_upload(
            &c.candidate_id,
            &c.document_id,
            c.revision,
            f.epoch(),
            CompletionPolicy::SimulatedCut,
        )
        .unwrap()
    };
    if queued_first {
        begin();
    }
    // Something arrives and ends the idle read before its time.
    hold.at(reading);
    f.h.end_idle_read();
    hold.wait();
    if !queued_first {
        begin();
    }
    f.hand_over();
    hold.release();
    f.drive_prepared(&rs);
    let attempt = f.status().unwrap();
    f.s.cancel_upload(attempt.attempt_id, attempt.connection_epoch)
        .unwrap();
    wait(|| f.s.device_connection_snapshot().state == ConnectionState::Disconnected);
    f.finish(2);
}

#[test]
fn an_upload_queued_while_the_idle_read_is_being_renewed_is_taken() {
    // The owner found nothing to do and has not started its next read.
    for reading in 1..=4 {
        eprintln!("held at reading {reading}, then queued");
        upload_with_the_owner_held(reading, false);
    }
}

#[test]
fn an_upload_taken_before_the_test_goes_on_reaches_prepared() {
    // The owner is anywhere in its first exchange with the machine.
    for reading in 1..=12 {
        eprintln!("queued, then held at reading {reading}");
        upload_with_the_owner_held(reading, true);
    }
}
