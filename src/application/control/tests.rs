use super::*;
use crate::test_support::clock::ManualClock;
use std::{cell::RefCell, collections::VecDeque, rc::Rc, sync::Arc};

fn request(lock: HostLock, enabled: bool) -> Request {
    Request {
        lock,
        enabled,
        context: Context::Auto,
        device: None,
        seat: None,
        endpoint: None,
    }
}
pub(crate) fn scope(verification: Verification) -> Scope {
    Scope {
        context: Context::Wayland,
        authority: "synthetic seat0 input".into(),
        verification,
        device: Some("fixture-keyboard".into()),
        endpoint: Some("/dev/input/synthetic".into()),
        seat: Some("seat0".into()),
        logical_seat: Some("default".into()),
        feedback: vec![],
    }
}
struct Fake {
    scope: Scope,
    value: bool,
    script: VecDeque<Result<bool>>,
    writes: Rc<RefCell<Vec<bool>>>,
    apply_error: Option<Error>,
    changes: bool,
}
impl Fake {
    fn new(value: bool) -> Self {
        Self {
            scope: scope(Verification::KernelLedFeedback),
            value,
            script: VecDeque::new(),
            writes: Rc::new(RefCell::new(vec![])),
            apply_error: None,
            changes: true,
        }
    }
}
impl Controller for Fake {
    fn scope(&self) -> &Scope {
        &self.scope
    }
    fn read(&mut self) -> Result<bool> {
        self.script.pop_front().unwrap_or(Ok(self.value))
    }
    fn apply(&mut self, enabled: bool) -> Result<Submission> {
        self.writes.borrow_mut().push(enabled);
        if let Some(error) = self.apply_error.take() {
            return Err(error);
        }
        if self.changes {
            self.value = enabled;
        }
        Ok(Submission::Submitted)
    }
}
struct Waiting {
    clock: Arc<ManualClock>,
    cancel: bool,
    cancel_on_wait: bool,
}
impl Wait for Waiting {
    fn cancelled(&self) -> bool {
        self.cancel
    }
    fn wait(&mut self, duration: Duration) -> Result<()> {
        self.clock.advance(duration);
        self.cancel |= self.cancel_on_wait;
        Ok(())
    }
}
fn waiting() -> (Arc<ManualClock>, Waiting) {
    let clock = Arc::new(ManualClock::new());
    (
        clock.clone(),
        Waiting {
            clock,
            cancel: false,
            cancel_on_wait: false,
        },
    )
}

#[test]
fn each_lock_can_be_set_in_both_directions_and_already_correct_values_do_not_mutate() {
    for lock in [HostLock::Caps, HostLock::Num, HostLock::Scroll] {
        for enabled in [false, true] {
            for before in [false, true] {
                let (clock, mut wait) = waiting();
                let mut fake = Fake::new(before);
                let receipt = set(
                    &mut fake,
                    &request(lock, enabled),
                    clock.as_ref(),
                    &mut wait,
                )
                .unwrap();
                assert_eq!(receipt.observed, enabled);
                assert_eq!(receipt.requested, enabled);
                assert_eq!(receipt.lock, lock_name(lock));
                assert_eq!(fake.writes.borrow().len(), usize::from(before != enabled));
                assert_eq!(
                    receipt.mutation,
                    if before == enabled {
                        Submission::NotSent
                    } else {
                        Submission::Submitted
                    }
                );
            }
        }
    }
}

#[test]
fn delayed_feedback_is_awaited_but_a_toggle_is_never_repeated() {
    let (clock, mut wait) = waiting();
    let mut fake = Fake::new(false);
    fake.script = [Ok(false), Ok(false), Ok(false), Ok(true)].into();
    let receipt = set(
        &mut fake,
        &request(HostLock::Caps, true),
        clock.as_ref(),
        &mut wait,
    )
    .unwrap();
    assert_eq!(*fake.writes.borrow(), [true]);
    assert!(receipt.observed);
    assert!(clock.now() > clock.time(0));
}

#[test]
fn missing_conflicting_or_failed_feedback_never_turns_into_false_or_a_successful_set() {
    for kind in [
        Kind::Unknown,
        Kind::Disagreement,
        Kind::PermissionDenied,
        Kind::BindingChanged,
        Kind::Device,
    ] {
        let (clock, mut wait) = waiting();
        let mut fake = Fake::new(false);
        fake.script.push_back(Err(Error::new(
            kind,
            "read feedback",
            "synthetic",
            "scripted failure",
        )));
        let error = set(
            &mut fake,
            &request(HostLock::Caps, false),
            clock.as_ref(),
            &mut wait,
        )
        .unwrap_err();
        assert_eq!(error.kind, kind);
        assert_eq!(error.mutation, Submission::NotSent);
        assert!(fake.writes.borrow().is_empty());
    }
}

#[test]
fn successful_submission_without_convergence_times_out_without_replaying_input() {
    let (clock, mut wait) = waiting();
    let mut fake = Fake::new(false);
    fake.changes = false;
    let error = set(
        &mut fake,
        &request(HostLock::Caps, true),
        clock.as_ref(),
        &mut wait,
    )
    .unwrap_err();
    assert_eq!(error.kind, Kind::Verification);
    assert_eq!(error.mutation, Submission::Submitted);
    assert_eq!(error.last_observed, Some(false));
    assert_eq!(*fake.writes.borrow(), [true]);
}

#[test]
fn post_submission_failures_and_cancellation_preserve_possible_effects() {
    for cancel in [false, true] {
        let (clock, mut wait) = waiting();
        wait.cancel_on_wait = cancel;
        let mut fake = Fake::new(false);
        fake.changes = false;
        if !cancel {
            fake.script = [
                Ok(false),
                Err(Error::new(
                    Kind::Device,
                    "read back",
                    "synthetic",
                    "disconnected",
                )),
            ]
            .into();
        }
        let error = set(
            &mut fake,
            &request(HostLock::Caps, true),
            clock.as_ref(),
            &mut wait,
        )
        .unwrap_err();
        assert_eq!(error.mutation, Submission::Submitted);
        assert_eq!(
            error.kind,
            if cancel {
                Kind::Cancelled
            } else {
                Kind::Device
            }
        );
        assert_eq!(*fake.writes.borrow(), [true]);
    }
}

#[test]
fn a_failed_write_is_not_followed_by_another_apply_or_fabricated_readback_success() {
    let (clock, mut wait) = waiting();
    let mut fake = Fake::new(false);
    let mut failure = Error::new(Kind::Submission, "submit", "synthetic", "partial");
    failure.mutation = Submission::Possible;
    fake.apply_error = Some(failure);
    let error = set(
        &mut fake,
        &request(HostLock::Caps, true),
        clock.as_ref(),
        &mut wait,
    )
    .unwrap_err();
    assert_eq!(error.mutation, Submission::Possible);
    assert_eq!(*fake.writes.borrow(), [true]);
}

#[test]
fn context_selection_never_falls_through_wayland_to_xwayland_and_console_scroll_is_unsupported() {
    let mut request = request(HostLock::Caps, true);
    let env = Environment {
        wayland_display: Some("wayland-1".into()),
        display: Some(":0".into()),
        ..Environment::default()
    };
    assert_eq!(select_context(&request, &env).unwrap(), Context::Wayland);
    request.context = Context::X11;
    assert_eq!(select_context(&request, &env).unwrap(), Context::X11);
    request.device = Some("keyboard".into());
    assert_eq!(
        select_context(&request, &env).unwrap_err().kind,
        Kind::Target
    );
    request.device = None;
    request.context = Context::Console;
    request.lock = HostLock::Scroll;
    assert_eq!(
        select_context(&request, &env).unwrap_err().kind,
        Kind::Unsupported
    );
}
