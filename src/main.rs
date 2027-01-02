//! The kbctl binary.

#![allow(clippy::result_large_err)]

use std::process::ExitCode;

use miette_console::ConsoleHandler;

mod application;
mod backends;
mod cli;
mod error;
mod hardware;
mod indicators;
mod input;
mod model;
mod output;
mod platform;
mod registry;
mod runtime;
mod state;
#[cfg(test)]
mod test_support;
mod transport;

use application::Operation;
use cli::{Cli, Command, DeviceCommand, IndicatorCommand};
use error::Result;

fn main() -> ExitCode {
    // Rather than `Cli::parse()`: it also records `--color` or `--no-color`, so
    // that help, argument errors and error reports all follow the same choice.
    let args: Cli = console_colors::parse();

    let verbose = args.verbose > 0 || std::env::var_os("RUST_BACKTRACE").is_some();
    install_diagnostic_handler(verbose);

    let operation = operation(args.command);
    let result = run(&operation, args.json, args.verbose > 0);

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.is_broken_pipe() => ExitCode::SUCCESS,
        Err(error) => {
            if args.json {
                if let Err(render) = output::stdout(
                    &output::Document::failure(&operation, &error),
                    true,
                    args.verbose > 0,
                ) {
                    if render.is_broken_pipe() {
                        return ExitCode::SUCCESS;
                    }
                    eprintln!("{:?}", miette::Report::new(render));
                }
            } else {
                eprintln!("{:?}", miette::Report::new(error));
            }
            ExitCode::FAILURE
        }
    }
}

fn operation(command: Command) -> Operation {
    match command {
        Command::Indicator {
            command:
                IndicatorCommand::Set {
                    lock,
                    state,
                    context,
                    device,
                    seat,
                    endpoint,
                },
        } => {
            use application::control::{Context, Request};
            use cli::{ContextArg, LockArg, StateArg};
            use model::observation::HostLock;
            Operation::SetIndicator(Request {
                lock: match lock {
                    LockArg::Caps => HostLock::Caps,
                    LockArg::Num => HostLock::Num,
                    LockArg::Scroll => HostLock::Scroll,
                },
                enabled: matches!(state, StateArg::On),
                context: match context {
                    ContextArg::Auto => Context::Auto,
                    ContextArg::Wayland => Context::Wayland,
                    ContextArg::X11 => Context::X11,
                    ContextArg::Console => Context::Console,
                },
                device,
                seat,
                endpoint,
            })
        }
        Command::Device {
            command: DeviceCommand::List { all },
        } => {
            if all {
                Operation::AllDevices
            } else {
                Operation::Devices
            }
        }
        Command::Device {
            command: DeviceCommand::Inspect { device },
        } => Operation::Inspect(device),
        Command::Indicator {
            command: IndicatorCommand::Status { device },
        } => Operation::Indicators { device },
        Command::Indicator {
            command: IndicatorCommand::Watch,
        } => Operation::Watch,
        Command::Status => Operation::Status,
    }
}

fn run(operation: &Operation, json: bool, detail: bool) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        if let Operation::SetIndicator(request) = operation {
            let result = platform::linux::control::run(request)?;
            return output::stdout(&output::Document::controlled(result), json, detail);
        }
        let mut host = platform::linux::application::LinuxHost::new(operation)?;
        application::execute(&mut host, operation, |document| {
            output::stdout(document, json, detail)
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (operation, json, detail);
        Err(error::Error::UnsupportedPlatform)
    }
}

/// Install the handler that renders miette's diagnostics.
///
/// `--verbose` (or `RUST_BACKTRACE`, so a bug report already carries it)
/// prints the full cause chain; otherwise only the primary diagnostic
/// shows, since a source error the user did not ask for is noise more
/// often than it is the answer. The handler detects color with
/// `console-colors`, so it follows `--color` and `--no-color`, then `NO_COLOR`,
/// `FORCE_COLOR` and `TERM=dumb`, like `--help` does.
fn install_diagnostic_handler(verbose: bool) {
    // Installing only fails when a handler already exists, and `main` calls
    // this once, before any report is created.
    let _ = ConsoleHandler::builder().causes(verbose).build().install();
}

#[cfg(test)]
mod control {
    use super::*;
    use crate::{model::observation::HostLock, test_support::clock::ManualClock};
    use application::control::{
        self, Context, Controller, Environment, Factory, Request, Scope, Submission, Verification,
        Wait,
    };
    use clap::Parser;
    use std::{cell::RefCell, rc::Rc, time::Duration};
    struct FakeController {
        scope: Scope,
        value: bool,
        lock: HostLock,
        writes: Rc<RefCell<Vec<(HostLock, bool)>>>,
        fail: bool,
    }
    impl Controller for FakeController {
        fn scope(&self) -> &Scope {
            &self.scope
        }
        fn read(&mut self) -> control::Result<bool> {
            Ok(self.value)
        }
        fn apply(&mut self, value: bool) -> control::Result<Submission> {
            self.writes.borrow_mut().push((self.lock, value));
            if self.fail {
                let mut error = control::Error::io(
                    "write fixture endpoint",
                    "synthetic",
                    std::io::Error::from(std::io::ErrorKind::BrokenPipe),
                );
                error.mutation = Submission::Possible;
                return Err(error);
            }
            self.value = value;
            Ok(Submission::Submitted)
        }
    }
    struct FakeFactory {
        writes: Rc<RefCell<Vec<(HostLock, bool)>>>,
        fail: bool,
    }
    impl Factory for FakeFactory {
        fn open(
            &mut self,
            request: &Request,
            context: Context,
        ) -> control::Result<Box<dyn Controller>> {
            assert_eq!(context, Context::Wayland);
            Ok(Box::new(FakeController {
                scope: Scope {
                    context,
                    authority: "fixture seat0".into(),
                    verification: Verification::KernelLedFeedback,
                    device: request.device.clone(),
                    endpoint: Some("/dev/input/synthetic".into()),
                    seat: Some("seat0".into()),
                    logical_seat: Some("default".into()),
                    feedback: vec![],
                },
                value: false,
                lock: request.lock,
                writes: self.writes.clone(),
                fail: self.fail,
            }))
        }
    }
    struct Immediate;
    impl Wait for Immediate {
        fn cancelled(&self) -> bool {
            false
        }
        fn wait(&mut self, _: Duration) -> control::Result<()> {
            panic!("fixture converges immediately")
        }
    }
    #[test]
    fn parsed_set_commands_dispatch_to_shared_control_and_emit_equivalent_human_and_json_receipts()
    {
        for (name, lock) in [
            ("caps-lock", HostLock::Caps),
            ("num-lock", HostLock::Num),
            ("scroll-lock", HostLock::Scroll),
        ] {
            for state in ["on", "off"] {
                let cli = Cli::try_parse_from([
                    "kbctl",
                    "--json",
                    "indicator",
                    "set",
                    name,
                    state,
                    "--device",
                    "fixture-keyboard",
                ])
                .unwrap();
                let op = operation(cli.command);
                let Operation::SetIndicator(request) = &op else {
                    panic!("wrong operation")
                };
                assert_eq!(request.lock, lock);
                let writes = Rc::new(RefCell::new(vec![]));
                let mut factory = FakeFactory {
                    writes: writes.clone(),
                    fail: false,
                };
                let env = Environment {
                    wayland_display: Some("wayland-1".into()),
                    display: Some(":0".into()),
                    ..Environment::default()
                };
                let receipt = control::execute(
                    &mut factory,
                    request,
                    &env,
                    &ManualClock::new(),
                    &mut Immediate,
                )
                .unwrap();
                let document = output::Document::controlled(receipt);
                let json = serde_json::to_value(&document).unwrap();
                assert_eq!(json["command"], "indicator.set");
                assert_eq!(json["event"], "result");
                assert_eq!(json["schema_version"], 1);
                assert_eq!(json["data"]["observed"], state == "on");
                assert_eq!(json["data"]["scope"]["verification"], "kernel_led_feedback");
                assert!(json.get("cursor").is_none());
                let mut human = vec![];
                output::human(
                    &mut human,
                    &document,
                    output::HumanOptions {
                        detail: true,
                        width: 100,
                        color: false,
                    },
                )
                .unwrap();
                let human = String::from_utf8(human).unwrap();
                assert!(human.contains(&format!("{name} {state}")));
                assert!(human.contains("fixture seat0"));
                assert!(human.contains("kernel LED feedback"));
                assert_eq!(writes.borrow().len(), usize::from(state == "on"));
            }
        }
    }
    #[test]
    fn control_write_broken_pipes_are_failures_with_progress_not_successful_stdout_shutdown() {
        let cli = Cli::try_parse_from(["kbctl", "indicator", "set", "caps-lock", "on"]).unwrap();
        let op = operation(cli.command);
        let Operation::SetIndicator(request) = &op else {
            panic!("wrong operation")
        };
        let mut factory = FakeFactory {
            writes: Rc::new(RefCell::new(vec![])),
            fail: true,
        };
        let error: error::Error = control::execute(
            &mut factory,
            request,
            &Environment {
                wayland_display: Some("wayland-1".into()),
                ..Environment::default()
            },
            &ManualClock::new(),
            &mut Immediate,
        )
        .unwrap_err()
        .into();
        assert!(!error.is_broken_pipe());
        let json = serde_json::to_value(output::Document::failure(&op, &error)).unwrap();
        assert_eq!(json["event"], "error");
        assert_eq!(json["error"]["details"]["mutation"], "possible");
        assert_eq!(json["error"]["details"]["request"]["lock"], "caps-lock");
        assert_eq!(json["error"]["details"]["context"], "wayland");
    }
}
