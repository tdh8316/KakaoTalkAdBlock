//! No Win32 windows or installed clients. Drive lifecycle transitions using
//! synthetic process instances and the controller's normal bounded channel.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel},
    },
    time::Instant,
};

use super::*;

const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
struct Fixture {
    instance: u32,
    check: ImageCheck,
    fail_restore: bool,
    alive: Arc<AtomicBool>,
    log: Sender<(u32, &'static str)>,
}

impl Fixture {
    fn new(instance: u32, log: &Sender<(u32, &'static str)>) -> Self {
        Self {
            instance,
            check: ImageCheck::Signed([1, 2, 3, 4]),
            fail_restore: false,
            alive: Arc::new(AtomicBool::new(true)),
            log: log.clone(),
        }
    }
}

impl Client for Fixture {
    fn image_check(&self) -> ImageCheck {
        self.log.send((self.instance, "verify")).unwrap();
        self.check
    }

    fn running(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn watch(&self, request: &Activation<'_>) -> Result<()> {
        self.log.send((self.instance, "attach")).unwrap();
        request.report(Status::Watching);
        request.report(Status::Applied);
        while self.running() && !request.cancelled() {
            let _ = request.wake.recv_timeout(POLL);
        }
        request.report(Status::Restoring);
        self.log.send((self.instance, "restore")).unwrap();
        if self.fail_restore {
            return Err(super::super::error("synthetic restore failure"));
        }
        Ok(())
    }
}

fn wait_for(controller: &Controller, expected: Status) {
    let deadline = Instant::now() + TIMEOUT;
    while controller.status() != expected {
        if Instant::now() > deadline {
            panic!("expected {expected:?}, got {:?}", controller.status());
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn waits_for_the_client_and_checks_each_new_instance_before_hooking() {
    let (log, trace) = channel();
    let current = Arc::new(Mutex::new(None::<Fixture>));
    let probe = current.clone();
    let mut controller = Controller::start(move || Ok(probe.lock().unwrap().clone()));
    assert_eq!(controller.status(), Status::Disabled);
    controller.set_enabled(true);
    wait_for(&controller, Status::Waiting);
    assert!(trace.try_recv().is_err());

    let first = Fixture::new(1, &log);
    *current.lock().unwrap() = Some(first.clone());
    let _ = controller.wake.try_send(());
    wait_for(&controller, Status::Applied);
    let mut second = Fixture::new(2, &log);
    second.check = ImageCheck::Rejected;
    *current.lock().unwrap() = Some(second.clone());
    first.alive.store(false, Ordering::Release);
    let _ = controller.wake.try_send(());
    wait_for(&controller, Status::Unsupported);

    *current.lock().unwrap() = None;
    second.alive.store(false, Ordering::Release);
    let _ = controller.wake.try_send(());
    wait_for(&controller, Status::Waiting);
    *current.lock().unwrap() = Some(Fixture::new(3, &log));
    let _ = controller.wake.try_send(());
    wait_for(&controller, Status::Applied);
    controller.shutdown().unwrap();
    assert_eq!(controller.status(), Status::Disabled);
    assert_eq!(
        trace.try_iter().collect::<Vec<_>>(),
        [
            (1, "verify"),
            (1, "attach"),
            (1, "restore"),
            (2, "verify"),
            (3, "verify"),
            (3, "attach"),
            (3, "restore"),
        ]
    );
}

#[test]
fn a_notice_never_pauses_the_worker_and_is_sent_once_per_version() {
    let (log, _trace) = channel();
    let mut fixture = Fixture::new(1, &log);
    let first = [1, 2, 3, 5];
    let second = [1, 2, 3, 6];
    let (tx, rx) = channel();
    let mut controller = Controller::start(move || Ok(rx.try_recv().ok()));
    for (version, expected) in [(first, Some(first)), (first, None), (second, Some(second))] {
        fixture.check = ImageCheck::Signed(version);
        tx.send(fixture.clone()).unwrap();
        controller.set_enabled(true);
        wait_for(&controller, Status::Applied);
        assert_eq!(controller.pending_notice(), expected);
        if let Some(value) = expected {
            controller.acknowledge_notice(value);
            assert_eq!(controller.pending_notice(), None);
        }
        controller.set_enabled(false);
        wait_for(&controller, Status::Disabled);
    }
    controller.shutdown().unwrap();
}

#[test]
fn rapid_toggle_during_an_event_storm_restores_before_reactivation() {
    let (log, trace) = channel();
    let fixture = Fixture::new(1, &log);
    let mut controller = Controller::start(move || Ok(Some(fixture.clone())));
    controller.set_enabled(true);
    wait_for(&controller, Status::Applied);
    let wake = controller.wake.clone();
    thread::scope(|scope| {
        scope.spawn(move || {
            for _ in 0..10_000 {
                let _ = wake.try_send(());
            }
        });
        controller.set_enabled(false);
        controller.set_enabled(true);
        controller.set_enabled(true);
    });
    wait_for(&controller, Status::Applied);
    controller.set_enabled(false);
    wait_for(&controller, Status::Disabled);
    controller.shutdown().unwrap();
    controller.shutdown().unwrap();
    assert_eq!(
        trace.try_iter().collect::<Vec<_>>(),
        [
            (1, "verify"),
            (1, "attach"),
            (1, "restore"),
            (1, "verify"),
            (1, "attach"),
            (1, "restore"),
        ]
    );
}

#[test]
fn shutdown_reports_a_failed_restore_instead_of_claiming_disabled() {
    let (log, _trace) = channel();
    let mut fixture = Fixture::new(1, &log);
    fixture.fail_restore = true;
    let mut controller = Controller::start(move || Ok(Some(fixture.clone())));
    controller.set_enabled(true);
    wait_for(&controller, Status::Applied);
    let error = controller.shutdown().unwrap_err();
    assert!(error.contains("synthetic restore failure"));
    assert_eq!(controller.status(), Status::Error(error));
}
