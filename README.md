<h1 align="center">kbctl</h1>

<p align="center"><strong>A unified control plane for programmable keyboards</strong></p>

<p align="center">
  <a href="https://github.com/noirbizarre/kbctl/actions/workflows/ci.yaml">
    <img src="https://github.com/noirbizarre/kbctl/actions/workflows/ci.yaml/badge.svg" alt="CI">
  </a>
  <a href="https://codecov.io/gh/noirbizarre/kbctl">
    <img src="https://codecov.io/gh/noirbizarre/kbctl/graph/badge.svg" alt="Codecov">
  </a>
  <a href="https://crates.io/crates/kbctl">
    <img src="https://img.shields.io/crates/v/kbctl" alt="crates.io">
  </a>
  <img src="https://img.shields.io/github/v/release/noirbizarre/kbctl" alt="Release">
  <img src="https://img.shields.io/github/license/noirbizarre/kbctl" alt="License">
</p>

---

<!-- One paragraph: what this does and why it exists. Lead with the problem, -->
<!-- not the implementation. -->

## Installation

```bash
cargo install kbctl
```

```bash
brew install noirbizarre/homebrew-tap/kbctl
```

```bash
paru -S kbctl  # or your AUR helper of choice
```

Or download a binary for your platform from the
[latest release](https://github.com/noirbizarre/kbctl/releases/latest).

## Usage

### Find a keyboard

List recognized typing keyboards, then copy a value from the `SELECTOR` column and inspect it:

```bash
kbctl device list
keyboard=gmmk-pro  # replace with a selector from your list
kbctl device inspect "$keyboard"
```

The selector is a readable ID for a current keyboard attachment. Use it instead of `/dev/input/event*`,
which can change when a device reconnects. Selectors based on a unique model or serial can be more stable,
but twin models may need a qualified selector, and a port-based selector can change when the keyboard moves.
`device inspect` and `--verbose` show the available aliases and their stability limits. Use `device list --all`
if you need to find a keypad, partial keyboard or another input device not listed by default.

### Read endpoint indicators

Check Caps Lock, Num Lock and Scroll Lock across recognized keyboards, or narrow the query to the selector above:

```bash
kbctl indicator status
kbctl indicator status --device "$keyboard"
```

These are the kernel-reported values for the selected input endpoints. Disagreement and unavailable values are
shown rather than treated as off. They do not prove that a physical LED is lit or report the desktop's logical
lock state. Use `kbctl status` for a combined device and indicator summary.

### Change a host lock

Set an explicit logical lock state in the selected host context:

```bash
kbctl indicator set caps-lock off
kbctl indicator set num-lock on --context wayland --device "$keyboard"
```

The first command selects a context automatically. In the Wayland example, `--device` selects the input origin,
not a physical LED to write. Other keyboards can reflect the host's new state. Console Scroll Lock is
unsupported. See [host lock control](docs/host-control.md) for context selection and verification limits.

A desktop widget could display an indicator readout and use a per-keyboard LED toggle on click. Direct LED
control, including `toggle`, is [planned](https://github.com/noirbizarre/kbctl/issues/36). There is no
`kbctl indicator toggle` command today.

### Watch changes

Start with the current indicator snapshot and see updates until you press Ctrl-C:

```bash
kbctl indicator watch
```

For a script, pipe `--json` output. It emits one complete snapshot or update per line (NDJSON):

```bash
kbctl --json indicator watch | jq --unbuffered -c .
```

Stop a running watch before setting a host lock in another process. See the [CLI guide](docs/cli.md) for full
command syntax, selectors, output formats and exit codes.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Architecture

See the [architecture overview and decision records](docs/architecture/README.md) for the status-first design,
execution modes, device model and hardware research. These describe the intended architecture; device backends
and the user daemon are not implemented yet.

## License

MIT — see [LICENSE](LICENSE).
