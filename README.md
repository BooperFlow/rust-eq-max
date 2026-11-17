# Rust EQ Max — 16-band system equalizer for Linux

> This is the **`linux`** branch. The Windows version is on the
> [`windows`](../../tree/windows) branch.

Rust EQ Max adds its own **output device** to your system, called "Rust EQ
Max". Any app (a music player, a browser, a game, or the whole desktop) can
play into it. The audio is run through a 16-band parametric EQ and played on
your real speakers or headphones.

```
 App ──► "Rust EQ Max" output device ──► rust-eq-max --engine ──► your speakers
         (virtual sink, created           16-band EQ (Rust)         / headphones
          automatically)
```

It works with **PipeWire** (most current distributions) and with
**PulseAudio**. The virtual device is a standard null sink that the engine
creates itself, so there is no driver or kernel module to install.

## Install

Download `rust-eq-max-x.y.z-linux-x86_64.tar.gz` from
[Releases](../../releases) (every release has the Linux package), then:

```bash
tar xzf rust-eq-max-*-linux-x86_64.tar.gz
cd rust-eq-max-*-linux-x86_64
./install.sh
```

No root access is needed. The script:
- installs `~/.local/bin/rust-eq-max`,
- adds **Rust EQ Max** to your app menu,
- starts the engine now and at every login, using a systemd user service (or
  desktop autostart when systemd is missing).

**Requirements:** the sound server's command-line tools:
- **PipeWire:** `pw-cat`, `pw-cli`, `pw-dump`. Install `pipewire-bin` on
  Debian/Ubuntu or `pipewire-utils` on Fedora; they come with `pipewire` on
  Arch.
- **PulseAudio:** `pactl`, `parec`, `pacat`. Install `pulseaudio-utils`
  (`libpulse` on Arch).

To uninstall, run `~/.local/share/rust-eq-max/uninstall.sh`. Your settings in
`~/.config/rust-eq-max` are kept.

## Use

- **One app:** in the app's audio settings, or with `pavucontrol` / Helvum /
  your desktop's sound settings, set its output to **Rust EQ Max**.
- **Everything:** make *Rust EQ Max* the default output device. The engine
  never plays into the virtual device itself. When it's the default, the engine
  sends audio to your real device: the one you picked in the settings, or the
  first real device.

## The program

`rust-eq-max` is a single binary:

| Command | What it does |
|---|---|
| `rust-eq-max` | Opens the settings window, and starts the engine if it isn't running. |
| `rust-eq-max --engine` | Runs the background audio engine (only one at a time). |
| `rust-eq-max --update` | Updates to the newest Linux release from the terminal. |
| `rust-eq-max --remove-virtual-device` | Removes the "Rust EQ Max" device (used by the uninstaller). |

In the settings window:

- **Response curve:** drag the numbered handles to change frequency and gain.
  Scroll over the curve to change the selected band's Q.
- **16 vertical sliders:** set each band's gain. Click a frequency label to
  select that band.
- **Band editor:** type (peaking, low/high shelf, low/high pass, notch),
  frequency, gain, Q, and on/off.
- **Preamp / Auto preamp:** lower the overall level so boosts don't clip.
- **Auto gain:** evens out the volume: quiet sound gets louder (up to +20 dB) and loud sound quieter, with a limiter against clipping. Works with the EQ on or off. **Target** sets the loudness it aims for.
- **Presets:** save, load and delete.
- **Turn off the EQ when this window is closed:** off by default, so the EQ
  keeps running in the background. When ticked, closing the window stops the
  engine and removes the "Rust EQ Max" device, so apps move to your real
  output. The engine also doesn't start at login. Opening Rust EQ Max turns it
  all back on.
- **Devices:** choose the real output device and the latency (default 40 ms).

Every change is saved to `~/.config/rust-eq-max/config.toml` and the engine
applies it within about 250 ms. You can also edit that file by hand:

```toml
enabled = true
preamp_db = -4.0
autogain = false            # Auto gain on/off (works with the EQ off too)
autogain_target_db = -18.0  # loudness it aims for, -30 .. -6
virtual_sink = "rust_eq_max"               # internal name of the virtual device
virtual_sink_description = "Rust EQ Max"   # name shown in apps
output_device = ""                         # "" = system default (never the virtual device)
latency_ms = 40

[[bands]]
enabled = true
type = "low_shelf"     # peaking | low_shelf | high_shelf | low_pass | high_pass | notch
freq = 80.0
gain_db = 4.0
q = 0.7
# ... 16 [[bands]] in total
```

Presets are stored in `~/.config/rust-eq-max/presets/`. The engine log is
`~/.config/rust-eq-max/engine.log`.

## Tray icon

While the engine runs in the background, Rust EQ Max shows an icon in the
system tray. Closing the settings window keeps it there. Click the icon to open
the settings. Its menu has **Open settings**, **EQ on** (switch the EQ off and
on without opening the window) and **Quit Rust EQ Max**. Quit stops the engine
and removes the Rust EQ Max device, so apps play on your real output again.

KDE, XFCE, Cinnamon and Ubuntu's GNOME show the icon out of the box. Plain
GNOME (Debian, Fedora) needs the AppIndicator extension:
`sudo apt install gnome-shell-extension-appindicator` (or
`sudo dnf install gnome-shell-extension-appindicator`), then log out and back
in. Without a tray area, the engine still runs normally.

## Updates

The settings window checks GitHub Releases (`v*` tags, the newest that has a Linux package) at startup. When a
newer version exists, a banner offers **Update now**. You can also click
**Check for updates** in the top-right corner. The update downloads, installs,
restarts the engine and reopens the window. Your settings and presets are kept.

The new version replaces the installed binary in place, and the engine
restarts on the new version.

The update check needs the repository to be **public**. While it's private,
the app shows "Can't reach the releases…". To update from a private
repository, start the app with the environment variable
`RUST_EQ_MAX_GITHUB_TOKEN` set to a GitHub token that has read access to the
repo.

## Build

```bash
cargo test --release
./build.sh           # writes dist/rust-eq-max-0.1.0-linux-x86_64.tar.gz
```

No audio development packages are needed, because the engine talks to the
sound server through its command-line tools.

The GitHub Actions workflow in `.github/workflows/linux.yml` builds and tests
every push to this branch. Each version has one GitHub Release with the
Windows and Linux files. Bump `version` in `Cargo.toml` on both the `linux`
and `windows` branches, then push a tag such as `v0.5.0` on `main`. The
Windows workflow creates the release and calls this branch's workflow, which
attaches the Linux package.

**Version numbers:** no digit after the first goes past 9. The next version
after x.y.9 is x.(y+1).0, and after x.9.9 it is (x+1).0.0 (0.5.9 → 0.6.0,
0.9.9 → 1.0.0). CI refuses a version like 0.5.10.

## How the engine works

- The engine creates a null sink (`pw-cli create-node` on PipeWire,
  `pactl load-module module-null-sink` on PulseAudio). That sink is the "Rust
  EQ Max" device.
- It records that sink's monitor with `pw-cat --record` (or `parec`) and plays
  the result with `pw-cat --playback` (or `pacat`). Audio passes through as raw
  48 kHz stereo f32, and the sound server converts to and from each device's
  real format.
- A lock-free ring buffer sits between the two. An adaptive linear resampler
  keeps the clock drift between the virtual and the real device in check by
  changing speed by at most 0.3 %.
- RBJ-cookbook biquads with f64 state, in transposed direct form II. Bands set
  to 0 dB are skipped completely. Coefficients are swapped atomically
  (`arc-swap`).
- The engine follows device changes: a new default device, a device unplugged
  or plugged back in, or a sound server restart.
- Single instance. The settings window reads the engine's status over
  `127.0.0.1:47613`.

## Troubleshooting

| Symptom | Fix |
|---|---|
| "no sound server tools found" | Install `pipewire-bin` / `pipewire-utils`, or `pulseaudio-utils`. |
| No sound | Check that "Send processed audio to" is your real device, then check `~/.config/rust-eq-max/engine.log`. |
| Crackles | Raise the latency to 60–100 ms. |
| Distortion when boosting | Click **Auto preamp**. |
| Engine not running after login | `systemctl --user status rust-eq-max` |
