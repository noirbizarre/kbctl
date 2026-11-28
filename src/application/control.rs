//! Explicit host-lock mutations; observation provenance and possible effects are part of the result.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
use crate::model::{observation::HostLock, time::Clock};
use miette::Diagnostic;
use serde::Serialize;
use std::{fmt, io, path::PathBuf, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Context {
    #[default]
    Auto,
    Wayland,
    X11,
    Console,
}
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub(crate) lock: HostLock,
    pub(crate) enabled: bool,
    pub(crate) context: Context,
    pub(crate) device: Option<String>,
    pub(crate) seat: Option<String>,
    pub(crate) endpoint: Option<PathBuf>,
}
#[derive(Default)]
pub(crate) struct Environment {
    pub(crate) session_type: Option<String>,
    pub(crate) wayland_display: Option<String>,
    pub(crate) display: Option<String>,
    pub(crate) seat: Option<String>,
}
pub(crate) fn select_context(request: &Request, env: &Environment) -> Result<Context> {
    let context = if request.context != Context::Auto {
        request.context
    } else if env.session_type.as_deref() == Some("wayland")
        || env.wayland_display.as_ref().is_some_and(|s| !s.is_empty())
    {
        Context::Wayland
    } else if env.session_type.as_deref() == Some("x11")
        || env.display.as_ref().is_some_and(|s| !s.is_empty())
    {
        Context::X11
    } else {
        Context::Console
    };
    if context != Context::Wayland
        && (request.device.is_some() || request.seat.is_some() || request.endpoint.is_some())
    {
        return Err(Error::new(
            Kind::Target,
            "select context",
            "host control",
            "--device, --seat and --endpoint apply only to --context wayland; omit them for X11/console authorities",
        ).in_context(context));
    }
    if context == Context::Console && request.lock == HostLock::Scroll {
        return Err(Error::new(
            Kind::Unsupported,
            "set console Scroll Lock",
            "console keyboard flags",
            "a Scroll flag write is not console flow control",
        )
        .in_context(context));
    }
    Ok(context)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Submission {
    NotSent,
    Submitted,
    Possible,
}
impl fmt::Display for Submission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotSent => "not submitted",
            Self::Submitted => "submitted",
            Self::Possible => "possibly submitted",
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verification {
    KernelLedFeedback,
    XkbLockedModifiers,
    ConsoleKeyboardFlags,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Feedback {
    pub(crate) path: PathBuf,
    pub(crate) input_syspath: PathBuf,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Scope {
    pub(crate) context: Context,
    pub(crate) authority: String,
    pub(crate) verification: Verification,
    pub(crate) device: Option<String>,
    pub(crate) endpoint: Option<PathBuf>,
    pub(crate) seat: Option<String>,
    pub(crate) logical_seat: Option<String>,
    pub(crate) feedback: Vec<Feedback>,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Receipt {
    pub(crate) scope: Scope,
    pub(crate) lock: &'static str,
    pub(crate) requested: bool,
    pub(crate) before: bool,
    pub(crate) observed: bool,
    pub(crate) mutation: Submission,
    pub(crate) outcome: &'static str,
}
pub(crate) fn lock_name(lock: HostLock) -> &'static str {
    match lock {
        HostLock::Caps => "caps-lock",
        HostLock::Num => "num-lock",
        HostLock::Scroll => "scroll-lock",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Unsupported,
    PermissionDenied,
    Device,
    BindingChanged,
    AmbiguousTarget,
    Target,
    Unknown,
    Disagreement,
    TargetKeyHeld,
    Submission,
    Cancelled,
    Verification,
}
impl Kind {
    fn code(self) -> &'static str {
        match self {
            Self::Unsupported => "kbctl::control::unsupported",
            Self::PermissionDenied => "kbctl::control::permission_denied",
            Self::Device => "kbctl::control::device",
            Self::BindingChanged => "kbctl::control::binding_changed",
            Self::AmbiguousTarget => "kbctl::control::ambiguous_target",
            Self::Unknown => "kbctl::control::unknown",
            Self::Target => "kbctl::control::target",
            Self::Disagreement => "kbctl::control::disagreement",
            Self::TargetKeyHeld => "kbctl::control::target_key_held",
            Self::Submission => "kbctl::control::submission",
            Self::Cancelled => "kbctl::control::cancelled",
            Self::Verification => "kbctl::control::verification",
        }
    }
}
impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
#[derive(Debug, thiserror::Error, Serialize)]
#[error("cannot {operation} at {target}: {detail} ({mutation})")]
pub(crate) struct Error {
    pub(crate) kind: Kind,
    pub(crate) operation: String,
    pub(crate) target: String,
    pub(crate) detail: String,
    pub(crate) mutation: Submission,
    pub(crate) last_observed: Option<bool>,
    pub(crate) release_attempted: bool,
    pub(crate) release_failed: bool,
    pub(crate) context: Option<Context>,
    pub(crate) verification: Option<Verification>,
    #[serde(skip)]
    #[source]
    pub(crate) source: Option<io::Error>,
}
impl Error {
    fn in_context(mut self, context: Context) -> Self {
        self.context = Some(context);
        self
    }
    pub(crate) fn new(
        kind: Kind,
        operation: impl Into<String>,
        target: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            operation: operation.into(),
            target: target.into(),
            detail: detail.into(),
            mutation: Submission::NotSent,
            last_observed: None,
            release_attempted: false,
            release_failed: false,
            context: None,
            verification: None,
            source: None,
        }
    }
    pub(crate) fn io(operation: &str, target: impl Into<String>, source: io::Error) -> Self {
        let kind = match source.raw_os_error() {
            Some(1 | 13) => Kind::PermissionDenied,
            Some(25 | 95) => Kind::Unsupported,
            _ if source.kind() == io::ErrorKind::PermissionDenied => Kind::PermissionDenied,
            _ => Kind::Device,
        };
        let mut error = Self::new(kind, operation, target, source.to_string());
        error.source = Some(source);
        error
    }
}
impl Diagnostic for Error {
    fn code<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        Some(Box::new(self.kind.code()))
    }
    fn help<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        if self.release_failed {
            return Some(Box::new(
                "A submitted press may remain down because release completion failed. Release the target lock key physically, inspect current state and correct this endpoint's access before retrying; no toggle is replayed.",
            ));
        }
        Some(Box::new(match self.kind {
            Kind::PermissionDenied => {
                "Check this authority's authentication or node-specific access policy as your own user. Sysfs readability does not grant input-write access; kbctl does not elevate or install access rules."
            }
            Kind::AmbiguousTarget => {
                "Choose one readable --device selector and, if necessary, a discovered --endpoint and --seat. Never broadcast or choose the first interface."
            }
            Kind::TargetKeyHeld => {
                "Release the target lock key and retry; kbctl will not synthesize a release of a key already held."
            }
            Kind::Unsupported => {
                "Use a supported context/keymap and an input endpoint with the requested key and associated feedback. Console Scroll Lock is unsupported; direct physical LED control is a separate feature."
            }
            Kind::Verification | Kind::Submission | Kind::Cancelled => {
                "The mutation status states whether input may have been submitted. Inspect current state before retrying; kbctl never replays a toggle after an ambiguous outcome. If release_failed is true, release the target key physically before retrying."
            }
            _ => {
                "Check the named target, current attachment and feedback. Resolve unknown/disagreeing state or changed bindings before retrying; no alternate authority is selected automatically."
            }
        }))
    }
}
pub(crate) type Result<T> = std::result::Result<T, Error>;

pub(crate) trait Controller {
    fn scope(&self) -> &Scope;
    fn read(&mut self) -> Result<bool>;
    fn apply(&mut self, enabled: bool) -> Result<Submission>;
}
pub(crate) trait Factory {
    fn open(&mut self, request: &Request, context: Context) -> Result<Box<dyn Controller>>;
}
pub(crate) trait Wait {
    fn cancelled(&self) -> bool;
    fn wait(&mut self, duration: Duration) -> Result<()>;
}

pub(crate) fn execute(
    factory: &mut impl Factory,
    request: &Request,
    env: &Environment,
    clock: &dyn Clock,
    wait: &mut impl Wait,
) -> Result<Receipt> {
    check_cancel(wait, Submission::NotSent)?;
    let context = select_context(request, env)?;
    let mut controller = factory.open(request, context).map_err(|mut error| {
        error.context = Some(context);
        error
    })?;
    set(controller.as_mut(), request, clock, wait)
}
fn set(
    controller: &mut dyn Controller,
    request: &Request,
    clock: &dyn Clock,
    wait: &mut impl Wait,
) -> Result<Receipt> {
    let scope = controller.scope().clone();
    set_inner(controller, request, clock, wait).map_err(|mut error| {
        error.context = Some(scope.context);
        error.verification = Some(scope.verification);
        error
    })
}
fn set_inner(
    controller: &mut dyn Controller,
    request: &Request,
    clock: &dyn Clock,
    wait: &mut impl Wait,
) -> Result<Receipt> {
    check_cancel(wait, Submission::NotSent)?;
    let before = controller.read()?;
    let mutation = if before == request.enabled {
        Submission::NotSent
    } else {
        check_cancel(wait, Submission::NotSent)?;
        controller.apply(request.enabled)?
    };
    let deadline = clock.now() + Duration::from_secs(1);
    loop {
        check_cancel(wait, mutation)?;
        let observed = controller.read().map_err(|mut error| {
            if mutation != Submission::NotSent {
                error.mutation = mutation;
            }
            error
        })?;
        check_cancel(wait, mutation)?;
        if observed == request.enabled {
            return Ok(Receipt {
                scope: controller.scope().clone(),
                lock: lock_name(request.lock),
                requested: request.enabled,
                before,
                observed,
                mutation,
                outcome: if before == request.enabled && mutation == Submission::NotSent {
                    "already_set"
                } else {
                    "verified"
                },
            });
        }
        // Native absolute setters are synchronous; only kernel feedback has a compositor-processing delay.
        if controller.scope().verification != Verification::KernelLedFeedback
            || clock.now() >= deadline
        {
            let mut error = Error::new(
                Kind::Verification,
                "verify requested lock state",
                &controller.scope().authority,
                "fresh readback did not reach the requested value",
            );
            error.mutation = mutation;
            error.last_observed = Some(observed);
            return Err(error);
        }
        wait.wait(Duration::from_millis(10).min(deadline.saturating_duration_since(clock.now())))
            .map_err(|mut error| {
                error.mutation = mutation;
                error
            })?;
    }
}
fn check_cancel(wait: &impl Wait, mutation: Submission) -> Result<()> {
    if wait.cancelled() {
        let mut error = Error::new(
            Kind::Cancelled,
            "complete host lock operation",
            "host control",
            "shutdown requested",
        );
        error.mutation = mutation;
        Err(error)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
