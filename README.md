# rmiditool

A MIDI monitor for Linux. It listens to **every MIDI port** of the ALSA
sequencer and shows each event with its **source device**, channel, type and
values, in a GPU-accelerated window built with [gpui](https://gpui.rs).

![Main window](docs/screenshot-main.png)

## Features

- **Source device for each event**: rmiditool reads the client:port that the
  ALSA sequencer attaches to every event. You see *MPD218* or *Digital
  Keyboard*, not just "a MIDI input".
- **Automatic connection** to all readable MIDI ports, including ports that
  appear later (a USB device plugged in, a DAW started…).
- Notes by name (60 = C4), common controller names (Modulation, Sustain,
  Cutoff…), Program Change, Pitch Bend, aftertouch, SysEx bytes, transport.
- **Tempo detection**: BPM computed from the MIDI clock of each source, with
  start/stop state. Handy to check sync between a DAW, a drum machine and a
  synth.

  ![MIDI clock and tempo](docs/screenshot-clock.png)

- **Filters** by source, channel (1-16) and event type, with a settings window.
  Ignored events are dropped on arrival, so a flood of aftertouch or clock
  does not push useful events out of the history (20,000 events).
  Settings are saved to `~/.config/rmiditool/settings.json`.
- Pause, clear and auto-scroll.
- Works with PipeWire: hardware MIDI ports are still ALSA sequencer clients.

![Settings window](docs/screenshot-settings.png)

## Languages

The interface is available in **English** and **French**. The language is
picked like gettext does: `LANGUAGE` (first translated entry), then `LC_ALL`,
`LC_MESSAGES`, `LANG`. Force it with `RMIDITOOL_LANG`:

```sh
RMIDITOOL_LANG=fr rmiditool
```

Translations live in [`locales/app.yml`](locales/app.yml): adding a language
means adding one line per key, no code change.

## Install

### Prebuilt binary

Download `rmiditool-vX.Y.Z-x86_64-linux.tar.gz` from the
[releases](../../releases), extract it and run `./rmiditool`.

Runtime needs: ALSA (`libasound2`), a Vulkan driver, X11 (or XWayland),
fontconfig and xkbcommon.

### From source

gpui follows the **latest stable Rust**. The version is pinned in
`rust-toolchain.toml` and rustup installs it automatically.

Debian / Ubuntu build dependencies:

```sh
sudo apt install build-essential pkg-config libasound2-dev libfontconfig-dev \
  libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev
```

Then:

```sh
cargo build --release
./target/release/rmiditool
```

If a distribution `rustc` (e.g. `/usr/bin/rustc`) comes before rustup in your
`PATH`, cargo may use it and fail with `use of unstable library feature
drop_guard`. Force the rustup compiler:

```sh
RUSTC=$(rustup which rustc) cargo build --release
```

## Usage

| Control | Action |
|---|---|
| **Pause** | freeze the list (tempo detection keeps running) |
| **Clear** | clear the list |
| **Follow** | follow the latest event |
| **Show Clock** | show MIDI clock messages (hidden by default: 24 per beat) |
| **Settings…** | settings window: sources, channels, event types |
| Source names | click to hide / show a source |

Colours: green = notes, blue = control change, orange = program change,
pink = pitch bend, purple = aftertouch, yellow = SysEx, red = transport.

## Roadmap

- MIDI routing and filtering between ports (in the spirit of `qmidiroute`).

## Releases

Push a tag matching the version in `Cargo.toml` (for example `v0.1.0`). The
release workflow builds the Linux x86_64 binary and publishes it as a GitHub
release.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
