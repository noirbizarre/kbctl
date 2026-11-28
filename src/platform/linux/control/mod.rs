//! Context-specific native control. No observer is made writable and no external injector is used.
use super::ownership::OwnerGuard;
use crate::{
    application::control::{self, Context, Controller, Environment, Factory, Request, Wait},
    error::{Error, Result},
    model::time::SystemClock,
};
use signal_hook::{
    SigId,
    consts::{SIGINT, SIGTERM},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

mod access;
mod console;
mod evdev;
mod feedback;
mod x11;

pub(crate) fn run(request: &Request) -> Result<control::Receipt> {
    let env = Environment {
        session_type: value("XDG_SESSION_TYPE"),
        wayland_display: value("WAYLAND_DISPLAY"),
        display: value("DISPLAY"),
        seat: value("XDG_SEAT"),
    };
    // Validate context-only restrictions before connecting to any authority or opening a control node.
    control::select_context(request, &env)?;
    let mut signals = Signals::new()?;
    let owner = Arc::new(OwnerGuard::acquire()?);
    let mut factory = LinuxFactory {
        owner,
        env: &env,
        cancelled: signals.cancelled.clone(),
    };
    Ok(control::execute(
        &mut factory,
        request,
        &env,
        &SystemClock,
        &mut signals,
    )?)
}
fn value(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}
struct LinuxFactory<'a> {
    owner: Arc<OwnerGuard>,
    env: &'a Environment,
    cancelled: Arc<AtomicBool>,
}
impl Factory for LinuxFactory<'_> {
    fn open(
        &mut self,
        request: &Request,
        context: Context,
    ) -> control::Result<Box<dyn Controller>> {
        match context {
            Context::Wayland => evdev::open(request, self.env, self.owner.clone()),
            Context::X11 => x11::open(
                request,
                self.env,
                self.owner.clone(),
                self.cancelled.clone(),
            ),
            Context::Console => console::open(request, self.owner.clone()),
            Context::Auto => Err(control::Error::new(
                control::Kind::Unsupported,
                "resolve authority",
                "auto",
                "context selection did not resolve",
            )),
        }
    }
}
struct Signals {
    cancelled: Arc<AtomicBool>,
    handlers: Vec<SigId>,
}
impl Signals {
    fn new() -> Result<Self> {
        let mut signals = Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            handlers: vec![],
        };
        for signal in [SIGINT, SIGTERM] {
            signals.handlers.push(
                signal_hook::flag::register(signal, signals.cancelled.clone())
                    .map_err(|e| Error::io("register control cancellation", e))?,
            );
        }
        Ok(signals)
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        for id in &self.handlers {
            signal_hook::low_level::unregister(*id);
        }
    }
}
impl Wait for Signals {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    fn wait(&mut self, duration: Duration) -> control::Result<()> {
        std::thread::sleep(duration.min(Duration::from_millis(10)));
        Ok(())
    }
}
