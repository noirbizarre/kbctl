//! Argument types only.
//!
//! No behaviour lives here: parsing is one concern and doing the work is
//! another, and keeping them apart is what lets `build.rs` and the tests reuse
//! the argument definitions without running the program.

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{Parser, Subcommand, ValueEnum};
use console_colors::ColorArgs;

/// The colours of `--help`. Clap's defaults are only bold and underlined.
///
/// ANSI palette colours rather than RGB, so they follow the terminal's theme.
/// Errors keep clap's own colours.
const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Yellow.on_default().effects(Effects::BOLD))
    .usage(AnsiColor::Yellow.on_default().effects(Effects::BOLD))
    .literal(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
    .placeholder(AnsiColor::Magenta.on_default());

/// A unified control plane for programmable keyboards
#[derive(Debug, Parser)]
#[command(
    name = "kbctl",
    version,
    about,
    long_about = None,
    styles = STYLES,
    // `wrap_help` follows the terminal's width; very long lines are hard to read.
    max_term_width = 100,
)]
pub struct Cli {
    /// Show endpoint/metadata details and diagnostic causes (JSON is always complete).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Render JSON (colored on terminals, compact and uncolored when piped).
    #[arg(long, global = true)]
    pub json: bool,

    /// The `--color` and `--no-color` options.
    #[command(flatten)]
    pub color: ColorArgs,

    /// The subcommand to run.
    #[command(subcommand)]
    pub command: Command,
}

/// The subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Discover host input devices (metadata access only).
    Device {
        #[command(subcommand)]
        command: DeviceCommand,
    },
    /// Observe endpoint indicators or explicitly set scoped host lock state.
    Indicator {
        #[command(subcommand)]
        command: IndicatorCommand,
    },
    /// Summarize discovery and per-endpoint host indicator state.
    Status,
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
    /// List recognized typing keyboards, grouped by input attachment.
    List {
        /// Include partial keyboards, other input devices and unknown classifications.
        #[arg(long)]
        all: bool,
    },
    /// Inspect a device selector (or a current sysfs/event-node locator).
    #[command(
        after_help = "Use the readable selector printed by `kbctl device list`.\nExample: kbctl device inspect gmmk-pro\nLegacy technical selectors remain accepted. Transient inspection also accepts /dev/input/event0 or an exact sysfs path."
    )]
    Inspect {
        #[arg(value_name = "SELECTOR", value_hint = clap::ValueHint::Other)]
        device: std::path::PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum IndicatorCommand {
    /// Set host lock state and verify it through the selected context.
    #[command(
        after_help = "Examples:\n  kbctl indicator set caps-lock off\n  kbctl indicator set num-lock on --context wayland --device gmmk-pro\nWayland uses native key input and associated kernel LED feedback, not direct LED writes. Console Scroll Lock is unsupported."
    )]
    Set {
        #[arg(value_enum)]
        lock: LockArg,
        #[arg(value_enum)]
        state: StateArg,
        /// Auto prefers Wayland, then X11, then a checked controlling text console; no error fallback.
        #[arg(long, value_enum, default_value = "auto")]
        context: ContextArg,
        /// Injection-origin device selector (Wayland only); does not request physical LED control.
        #[arg(long, value_name = "SELECTOR", value_hint = clap::ValueHint::Other)]
        device: Option<String>,
        /// Physical input seat metadata (Wayland only).
        #[arg(long)]
        seat: Option<String>,
        /// Disambiguate a discovered input endpoint by current node/sysfs path (Wayland only).
        #[arg(long)]
        endpoint: Option<std::path::PathBuf>,
    },
    /// Query device-grouped kernel indicator state; --verbose shows endpoints.
    Status {
        /// Select a readable device handle (e.g. dygma-defy); --all listing also exposes partial keyboards.
        #[arg(long, value_name = "SELECTOR", value_hint = clap::ValueHint::Other)]
        device: Option<String>,
    },
    /// Watch initial state and changes until Ctrl-C (NDJSON when piped with --json).
    #[command(
        after_help = "Example: kbctl --json indicator watch\nEndpoints can disagree. Kernel state does not prove physical LED illumination."
    )]
    Watch,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum LockArg {
    #[value(name = "caps-lock")]
    Caps,
    #[value(name = "num-lock")]
    Num,
    #[value(name = "scroll-lock")]
    Scroll,
}
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum StateArg {
    On,
    Off,
}
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ContextArg {
    Auto,
    Wayland,
    #[value(name = "x11")]
    X11,
    Console,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    // Catches the derive mistakes that would otherwise only surface as a panic
    // the first time a user runs the binary.
    #[test]
    fn the_command_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn device_selection_and_detail_flags_parse_without_running_a_host() {
        let args = Cli::try_parse_from([
            "kbctl",
            "indicator",
            "status",
            "--device",
            "usb-0123",
            "--verbose",
            "--json",
        ])
        .unwrap();
        assert_eq!(args.verbose, 1);
        assert!(args.json);
        assert!(
            matches!(args.command, Command::Indicator { command: IndicatorCommand::Status { device: Some(device) } } if device == "usb-0123")
        );
        assert!(Cli::try_parse_from(["kbctl", "indicator", "status", "--device"]).is_err());
    }

    #[test]
    fn all_is_an_explicit_device_list_inventory_option() {
        let args = Cli::try_parse_from(["kbctl", "device", "list", "--all", "--json"]).unwrap();
        assert!(matches!(
            args.command,
            Command::Device {
                command: DeviceCommand::List { all: true }
            }
        ));
        assert!(Cli::try_parse_from(["kbctl", "indicator", "status", "--all"]).is_err());
    }

    #[test]
    fn selector_arguments_have_explicit_non_path_completion_hints() {
        let command = Cli::command();
        let inspect = command
            .find_subcommand("device")
            .unwrap()
            .find_subcommand("inspect")
            .unwrap();
        let status = command
            .find_subcommand("indicator")
            .unwrap()
            .find_subcommand("status")
            .unwrap();
        for command in [inspect, status] {
            let selector = command
                .get_arguments()
                .find(|arg| arg.get_id() == "device")
                .unwrap();
            assert_eq!(selector.get_value_hint(), clap::ValueHint::Other);
            assert_eq!(selector.get_value_names().unwrap(), ["SELECTOR"]);
        }
    }
}
