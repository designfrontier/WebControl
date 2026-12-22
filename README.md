# WebControl

A browser-based controller for the [Maslow CNC](https://www.maslowcnc.com/) router. A Rust backend (`webcontrol-rs`)
runs on a Raspberry Pi (or a Linux laptop) beside the machine, talks to the Maslow's Arduino over USB, and serves a
React UI to any browser on the network.

It grew out of [WebControl](https://github.com/WebControlCNC/WebControl), the Python/Flask controller by madgrizzle,
John Boiles, Tinker (gb0101010101) and [the other contributors](https://github.com/WebControlCNC/WebControl/graphs/contributors),
which itself was adapted from the Kivy-based [Ground Control](https://github.com/maslowcnc/groundcontrol). The UI keeps
WebControl's menus and screens, and the backend sends the controller the same bytes WebControl v0.94 did, except where
a change is written down in `contract/serial/README.md`. The Python backend is gone from this repository; it stays in
git history.

## Features

- **Control screen and menus:** jog, Z, home, Play, Pause, Stop, macros and the readouts, with WebControl's G-Code,
  Actions, Settings, Boards and Help menus. One responsive layout for desktop and phone, light and dark.
- **3D toolpath preview** of the loaded G-code and the board, with the sled's position and define-home from the canvas.
- **Tool changes, M0 and pause/resume:** a job stops at a tool change or `M0`, then Resume returns to the file's
  position at a safe height before it plunges. Play mid-file restores the file's modal state.
- **Holey calibration:** cut the pattern, enter the twelve measurements, Calculate and Accept. The fit is a port of
  scipy's least-squares solver and gives the same numbers as the original. Triangular calibration is there too.
- **One-click firmware upgrade to holey 51.292, or the experimental planner 51.32:** Actions → Upgrade holey
  firmware… checks the board and the current firmware, backs up the controller's flash and settings, flashes the
  pinned image with `avrdude`, migrates the settings, and rolls back to the backup if the new firmware does not
  answer.
- **The job lock:** while a job is running or paused, the settings, imports, unit switches and custom G-code are
  refused, so a cut never meets a changed machine or a stray line.
- In-app help, logs, backup and restore, diagnostics, and on the Pi its GPIO buttons and LEDs and power-off.

## Supported hardware and firmware

- **Raspberry Pi 3B or newer**, running **Raspberry Pi OS Lite (64-bit)**. Trixie is recommended; bookworm works.
  The binary needs a 64-bit ARM system with glibc 2.36 or newer, so 32-bit images and Buster do not work.
- **Or an x86_64 Linux laptop or desktop** with glibc 2.36 or newer (Debian 12, Ubuntu 23.04 or later).
- **Maslow controller with holey firmware 51.27**, the firmware WebControl v0.94 shipped. From there the upgrade wizard
  moves it to **holey 51.292**. Install this WebControl before flashing 51.292, and flash it from WebControl: the
  flash resets the controller's EEPROM, and WebControl then writes your settings back instead of adopting 51.292's
  defaults (`spec/firmware.md`, A2). The wizard also keeps the backup a rollback to 51.27 needs.
- **Planner firmware 51.32 (experimental)**, 51.292 with an acceleration planner (designfrontier/Firmware `v51.32`),
  is the wizard's second choice, from 51.27, 51.28, 51.29x, 51.30 or 51.31. It talks at 115200 baud and adds the Planner
  Acceleration, Junction Deviation and Feed-Forward settings, and a feed hold: Pause stops the sled mid-move and
  Resume carries on from there; the motors let go 2 s into a pause, as when idle. 51.292 is the way back: the same
  wizard flashes it over 51.32.
- The upgrade wizard handles holey firmware only, not stock or custom images. The camera and optical calibration are
  not supported.

## Install

`uname -m` says which build you need: `aarch64` is the Raspberry Pi build, `x86_64` the Linux laptop or desktop build.
Each [release](https://github.com/designfrontier/WebControl/releases) has `webcontrol-rs-<version>-<arch>.tar.gz` for
both (from the first release after 0.9.0 on), a `.sha256` beside each, and one `SHA256SUMS`. Below, replace `0.10.0`
with the release you want. The service runs as the installing user and keeps its settings in `~/.WebControl`, the
same layout v0.94 used; its serial log is `~/.WebControl/webcontrol-rs.log` and the service log
`journalctl -u webcontrol-rs`.

### Raspberry Pi (aarch64)

[spec/INSTALL-PI.md](spec/INSTALL-PI.md) is the step-by-step guide: a microSD card or SSD beside an existing install,
copying an existing `~/.WebControl`, checking the result, and rolling back by swapping the boot disk. In short:

1. Flash **Raspberry Pi OS Lite (64-bit)** with [Raspberry Pi Imager](https://www.raspberrypi.com/software/) 2.0 or
   newer. In its customisation, set the hostname (`maslow`), the user (`pi`), SSH with your public key, and Wi-Fi.
   Older Imager versions cannot set these on a trixie image.
2. Boot the Pi and copy any existing `~/.WebControl` to it (settings, G-code, boards). Without one, WebControl starts
   from the defaults.
3. On the Pi, as `pi`:

   ```sh
   v=0.10.0 base=https://github.com/designfrontier/WebControl/releases/download/v$v
   curl -fL -O "$base/webcontrol-rs-$v-aarch64.tar.gz" -O "$base/SHA256SUMS"
   sha256sum -c --ignore-missing SHA256SUMS
   tar xzf "webcontrol-rs-$v-aarch64.tar.gz"
   bash "webcontrol-rs-$v-aarch64/install-pi.sh" "webcontrol-rs-$v-aarch64"
   ```

   Or, from a Mac with this repository, which builds and copies everything over SSH (prerequisites under
   Development): `rust/deploy.sh install pi@maslow.local`.
4. Open `http://maslow.local:5000/`.

`install-pi.sh` puts the binary in `/opt/webcontrol-rs`, installs `avrdude` from apt, adds the `webcontrol-rs` systemd
service (with the `dialout` group, for the USB port) and a sudoers rule for Turn off Raspberry Pi and updates, and
starts it.

### Linux laptop or desktop (x86_64)

It needs glibc 2.36 or newer: Debian 12, Ubuntu 23.04 or later. Plug the Maslow into a USB port and, as yourself (not
root, `sudo` asks for your password):

```sh
v=0.10.0 base=https://github.com/designfrontier/WebControl/releases/download/v$v
curl -fL -O "$base/webcontrol-rs-$v-x86_64.tar.gz" -O "$base/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
tar xzf "webcontrol-rs-$v-x86_64.tar.gz"
bash "webcontrol-rs-$v-x86_64/install-pi.sh" "webcontrol-rs-$v-x86_64"
```

Then open `http://localhost:5000/`. The same `install-pi.sh` installs `avrdude` from apt and runs the service as you
with the `dialout` group, so it can open `/dev/ttyUSB*` and `/dev/ttyACM*`. Unlike the Pi, there is no Turn off
Raspberry Pi (the sudoers rule allows only updates) and no GPIO buttons or LEDs. `rust/README.md`, "A Linux laptop",
has the details.

## Updating

With the machine idle, on either build:

- **From the UI:** Help ▸ Update installs the latest published release, or rolls back to the one before.
- **From a terminal:** `webcontrol-update` does the same (`--status` shows what it would do, `--rollback` restores the
  backup). Both download the tarball for this machine's architecture and check it against `SHA256SUMS`.
- **By hand:** run the install commands above with the new version, then `sudo systemctl restart webcontrol-rs`.
  `install-pi.sh` never restarts a running service, so a job carries on.

`rust/README.md` ("Updating on the Pi") describes the backup, the health check and the automatic rollback.

**Cutting a release.** `.github/workflows/release.yml` builds the 51.292 and 51.32 firmware from their tags, checks
them against `rust/firmware/holey-51.292.sha256` and `holey-51.32.sha256`, and packages the aarch64 and x86_64
binaries (UI, help pages and both firmware images embedded) with their install files.

- Actions → Release → Run workflow builds the assets from any branch as a workflow artifact, without a release.
- A `v*` tag on a green `master` attaches them to a **draft** GitHub Release named after the tag:

  ```sh
  git tag -a v0.2.0 -m "webcontrol-rs 0.2.0"
  git push origin v0.2.0
  ```

  Install the draft on the Pi, run the checklists in `spec/rust-checklists/` that the release touches (its README
  says which), then publish it. `rust/README.md` (Releases) has the details.

**Pushing a build from the Mac.** `rust/deploy.sh push` builds, copies and restarts it, and refuses while a job is
running (`WC_ARCH=x86_64` for a laptop). To push a release's binary instead of a local build:
`WC_SKIP_BUILD=1 WC_BINARY=webcontrol-rs-<version>-aarch64 rust/deploy.sh push`. `rust/deploy.sh rollback` puts the
previous binary back.

## Development

### Prerequisites

- Node 24 or newer (the current LTS) and npm.
- Rust through [rustup](https://rustup.rs/); `rust/rust-toolchain.toml` picks the toolchain, its components and the
  aarch64 and x86_64 Linux targets.
- For the coverage gate: `cargo install cargo-llvm-cov` and `jq`.
- For the Linux builds: `cargo install --locked cargo-zigbuild` and zig (`pip install ziglang`, in a virtualenv if you
  like, with its `bin` on `PATH`).
- For the 51.292 and 51.32 firmware images: Docker (`bash rust/firmware/docker-build.sh <dir> [51.32]`). Without
  them, builds leave the upgrade wizard disabled.

### Frontend (`frontend/`)

```sh
npm ci
npm run dev           # Vite at http://localhost:5173/, proxying /api, /ws and /static to WEBCONTROL_BACKEND
npm run lint          # eslint
npm run typecheck     # tsc -b
npm test              # Vitest, failing below 95% coverage
npm run build         # frontend/dist, which the Rust binary embeds
npm run format        # prettier (npm run format:check in CI)
npm run contract      # regenerates contract/ after a change in src/protocol/
npx playwright install chromium   # once
npm run test:e2e      # every Playwright spec against webcontrol-rs, built and started on a throwaway home
```

`WEBCONTROL_BACKEND` defaults to `http://localhost:5000`, which macOS's AirPlay Receiver often holds. A simulated
machine for `npm run dev`: `cargo run -p wc-server -- --home "$(mktemp -d)" --port 5055 --simulate` in `rust/`, then
`WEBCONTROL_BACKEND=http://localhost:5055 npm run dev`.

### Backend (`rust/`)

Build `frontend/dist` first: the server embeds it.

```sh
cargo test --workspace
scripts/coverage.sh                    # the tests under cargo llvm-cov; fails if any crate is below 95% of lines
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.36 -p wc-server   # the Pi binary
cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.36 -p wc-server    # the laptop binary
cargo run -p wc-server -- --home "$(mktemp -d)" --port 5055 --simulate
bash deploy/test.sh                    # wc-switch, deploy.sh and install-pi.sh against stubs
bash scripts/release-test.sh           # the release packaging against stubs
```

Never point `--home` at your real `~/.WebControl` while testing. `--simulate` talks to a simulated holey controller
instead of the serial port. `rust/README.md` lists the crates and the narrower test targets.

### The two contracts

- **`contract/`: the UI and the backend.** JSON Schema for every socket message, action, event and HTTP endpoint,
  generated from the zod schemas in `frontend/src/protocol/`. To change it, edit the schema there, run
  `npm run contract`, bump `contract/VERSION` on a breaking change (its README lists what counts), and implement the
  change in `wc-protocol`. The frontend tests fail when `contract/` is stale or the UI calls something it does not
  list; `wc-testkit`'s harness validates what the Rust server sends and accepts. See `contract/README.md`.
- **`contract/serial/`: the backend and the controller.** JSON transcripts of the exact bytes the backend writes and
  how it reacts to the controller's replies, replayed against the Rust machine by
  `cargo test -p wc-machine --test transcripts`. They are hand-maintained specs. Change one only with the behaviour it
  pins, check it against `spec/firmware.md`, and follow `contract/serial/README.md`, "Adding or changing a transcript".

### Fixtures

`fixtures/` holds frozen golden outputs recorded from the original Python backend: calibration and kinematics, gcode
loading, restart sequences and boards, derived settings, settings files and the help pages. The Rust tests compare
against them. Edit them by hand only for a deliberate behaviour change; each directory's README explains the format.

### CI

`.github/workflows/ci.yml` runs on every pull request and on `master`: the frontend job (format, lint, typecheck,
tests, build); the 51.292 and 51.32 firmware builds checked against their pins; and the Rust job (fmt, clippy,
tests, the coverage gate, the deploy and release script tests, the aarch64 and x86_64 cross-builds with the firmware
embedded, and Playwright against the binary). `release.yml` is described under Updating.

## Docs map

| Path | What |
| --- | --- |
| [spec/RUST-PLAN.md](spec/RUST-PLAN.md) | How the Rust backend was planned and built, and the owner decisions behind it |
| [spec/firmware.md](spec/firmware.md) | The Maslow firmware's behaviour (51.27, 51.292, the planner 51.30, 51.31 and 51.32), what the backend must do about it, the upgrade flow |
| [spec/INSTALL-PI.md](spec/INSTALL-PI.md) | Installing on a Pi, step by step, with a way back (a laptop: `rust/README.md`) |
| [spec/rust-checklists/](spec/rust-checklists/) | Hardware checklists to run on the real machine |
| [contract/](contract/README.md) | The UI ↔ backend contract |
| [contract/serial/](contract/serial/README.md) | The backend ↔ controller contract, and the owner's real jobs |
| [rust/README.md](rust/README.md) | The crates, test targets, Pi deploy and releases |
| [docs/](docs/index.md) | The in-app help pages, embedded in the binary |
| [CLAUDE.md](CLAUDE.md) | Project map and conventions for contributors and coding agents |

## License

GPLv3. See [LICENSE](LICENSE).
