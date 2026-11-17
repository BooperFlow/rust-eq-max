# Rust EQ Max — 16-band system equalizer for Windows

> This is the **`windows`** branch. The Linux version (PipeWire/PulseAudio) is on
> the [`linux`](../../tree/linux) branch.

Rust EQ Max shows up as its own **output device** in Windows. Any app (Spotify, a
browser, a game, or Windows itself) can play into it. The audio is run through a
16-band parametric EQ and played on your real speakers or headphones.

```
 App ──► "Equalizer" playback device ══► rust-eq-max.exe --engine ──► your speakers
         (VB-Audio "CABLE Input")  loopback  16-band EQ (Rust)       / headphones
```

The engine captures a **playback (output) device** with WASAPI loopback,
meaning it records what is being played into it. Microphones and other
recording devices are never used.

## Two ways to use it

| | **Direct** (`rust-eq-max-x.y.z-direct.exe`) | **Virtual cable** (installer or portable exe) |
|---|---|---|
| Needs other software | No. One exe, nothing else to install. | VB-Audio Virtual Cable |
| How it works | The EQ runs inside Windows' own audio engine on the playback devices you tick | Apps play into a separate "Equalizer" device, the engine plays it on your speakers |
| What gets the EQ | Everything played on the ticked devices | Only apps (or Windows) set to output to the virtual device |
| Separate output device to pick in apps | No | Yes |
| Admin rights | Once, when you turn the EQ on or off for a device | To install VB-Cable |
| Extra latency | None | About 40 ms (adjustable) |

### Direct mode

1. Download `rust-eq-max-x.y.z-direct.exe` from the releases and run it. It's
   portable, so keep it wherever you like.
2. Under **Devices**, tick your speakers or headphones and click **Apply
   (admin)**. Windows asks for permission, and the sound stops for a second
   while Windows Audio restarts.
3. Adjust the EQ. Changes apply live, even after you close the window, and
   stay on after a reboot.

How it works: the exe contains a small Rust audio filter, an *APO (audio
processing object)*, the same mechanism sound-card drivers use for their
effects. Applying writes it to `C:\Program Files\rust-eq-max\` and attaches it to
the ticked devices. The device's original effect setting is backed up and
restored when you untick it. **Remove from Windows…** takes everything out
again. Settings live in `C:\ProgramData\rust-eq-max\config.toml`, because the
Windows audio engine can't read your user folder.

While the EQ is on for a device, it replaces that device's own sound
enhancements (for example Realtek, Dolby or Waves effects) in the slot it
uses. After a sound driver update, Windows may reset the device. If that
happens, the box is unticked and you just apply it again.

## Why a virtual cable?

Windows only lets a **kernel-mode audio driver** create new audio devices, and
that driver must be signed by Microsoft. Audio miniport drivers can't
realistically be written in Rust and released without a paid EV certificate.
Rust EQ Max uses the free, already-signed
[VB-Audio Virtual Cable](https://vb-audio.com/Cable/) driver as the device. All
audio processing and configuration is done in Rust.

## Install

1. Install **VB-Audio Virtual Cable**: download it, extract it, run
   `VBCABLE_Setup_x64.exe` *as administrator*, then reboot. (The Rust EQ Max
   installer reminds you if it is missing.)
2. Run `rust-eq-max-Setup-x.y.z.exe`. It installs a single program, `rust-eq-max.exe`,
   which runs in two modes:
   - `rust-eq-max.exe` opens the settings window ("Rust EQ Max Settings" in the Start
     menu). If the engine isn't running, it starts it.
   - `rust-eq-max.exe --engine` runs the windowless audio engine. This is what
     starts at sign-in. It keeps running after you close the settings window,
     and only one engine runs at a time.
3. **Optional but recommended:** name the device "Equalizer". Open *Sound
   settings → More sound settings → Playback*, right-click **CABLE Input** →
   *Properties*, and change the name to `Equalizer`.

## Use

- **One app:** in the app's audio settings, pick **Equalizer** (CABLE Input) as
  the output device.
- **Per app from Windows:** *Settings → System → Sound → Volume mixer*, then set
  an app's output device to *Equalizer*.
- **Everything:** make *Equalizer* the default playback device. The engine never
  plays into the cable itself. When the default device is the cable, it sends
  audio to your first real device, or to the one you picked in the settings.

## Settings app

- **Response curve:** drag the numbered handles to change frequency and gain.
  Scroll over the curve to change the selected band's Q.
- **16 vertical sliders:** set each band's gain. Click a frequency label to
  select that band.
- **Band editor:** type (peaking, low/high shelf, low/high pass, notch),
  frequency, gain, Q, and on/off.
- **Preamp / Auto preamp:** lower the overall level so boosts don't clip.
- **Auto gain:** evens out the volume: quiet sound gets louder (up to +20 dB) and loud sound quieter, with a limiter against clipping. Works with the EQ on or off. **Target** sets the loudness it aims for.
- **Presets:** save, load and delete.
- **Tray icon:** while Rust EQ Max runs in the background, its icon sits in
  the notification area (bottom right; it may be under the ^ arrow). Closing
  the settings window keeps it there. Click the icon to open the settings. Its
  menu has **Open settings**, **EQ on** (switch the EQ off and on) and **Quit
  Rust EQ Max**. Quit stops the engine; in the Direct exe it bypasses the EQ
  until you open the app again. The Direct exe's icon also comes back at
  sign-in.
- **Turn off the EQ when this window is closed:** off by default, so the EQ
  keeps running in the background. When ticked, closing the window stops the
  engine, and it doesn't start at sign-in; opening Rust EQ Max starts it
  again. (Apps that play into the virtual device are silent while it's off.)
  In the Direct exe, the filter passes sound through unchanged while the
  window is closed.
- **Devices:**
  - *Capture sound played into*: the playback device to capture. The default is
    "CABLE Input", the virtual device your apps play into. Only playback devices
    are listed.
  - *Send processed audio to*: any other playback device. This can be your real
    speakers or headphones, or another virtual device (for example, to feed the
    EQ'd sound to a streaming or recording app). The captured device itself is
    never offered, because that would loop the sound back on itself.
  - *Latency*: buffering between the two devices (default 40 ms).

Every change is saved to `%APPDATA%\rust-eq-max\config.toml` and the engine applies
it within about 250 ms. You can also edit that file by hand:

```toml
enabled = true
preamp_db = -4.0
autogain = false            # Auto gain on/off (works with the EQ off too)
autogain_target_db = -18.0  # loudness it aims for, -30 .. -6
capture_device = "CABLE Input"         # playback device to capture via loopback (substring match)
output_device = ""                     # "" = Windows default (skips the cable)
loopback_guard = "VB-Audio Virtual Cable"
latency_ms = 40

[[bands]]
enabled = true
type = "low_shelf"     # peaking | low_shelf | high_shelf | low_pass | high_pass | notch
freq = 80.0
gain_db = 4.0
q = 0.7
# ... 16 [[bands]] in total
```

Presets are stored in `%APPDATA%\rust-eq-max\presets\`. The engine log is
`%APPDATA%\rust-eq-max\engine.log`.

## Updates

The settings window checks GitHub Releases (`v*` tags) at startup. When a
newer version exists, a banner offers **Update now**. You can also click
**Check for updates** in the top-right corner. The update downloads, installs,
restarts the engine and reopens the window. Your settings and presets are kept.

When Rust EQ Max was installed with the installer, the new installer runs
silently, so the version shown in Windows "Apps" stays correct. The portable
exe replaces itself in place instead.

The update check needs the repository to be **public**. While it's private,
the app shows "Can't reach the releases…". To update from a private
repository, start the app with the environment variable
`RUST_EQ_MAX_GITHUB_TOKEN` set to a GitHub token that has read access to the
repo.

## Build

On Windows (Rust MSVC toolchain plus Inno Setup 6):

```powershell
.\build.ps1          # runs tests, builds release binaries, writes dist\rust-eq-max-Setup-0.1.0.exe
```

On Linux (cross-compile with MinGW):

```bash
rustup target add x86_64-pc-windows-gnu
sudo apt install mingw-w64
./build.sh           # writes dist/rust-eq-max-<v>-portable.exe and dist/rust-eq-max-<v>-direct.exe
```

The Direct exe is the same program built with `--features direct`, with the
APO DLL from the `apo/` crate embedded. Its path is passed in
`RUST_EQ_MAX_APO_DLL` at build time:

```bash
cargo build --release -p rust-eq-max-apo
RUST_EQ_MAX_APO_DLL=$PWD/target/release/rust_eq_max_apo.dll \
    cargo build --release --features direct --target-dir target/direct
```

`build.sh` also builds the installer if Wine and Inno Setup 6 are installed.

The GitHub Actions workflow in `.github/workflows/windows.yml` builds and tests
on Windows for every push.

**Releases:** each version has one GitHub Release, with the Windows and Linux
files together.
1. Bump `version` in `Cargo.toml` to the same value on both the `windows` and
   `linux` branches.
2. Push a tag such as `v0.5.0` on `main`/`windows`.

The workflow then creates the release from `.github/release-notes.md`, attaches
the installer, the portable exe and the Direct exe, and runs the `linux`
branch's workflow, which attaches the Linux package.

**Version numbers:** no digit after the first goes past 9. The next version
after x.y.9 is x.(y+1).0, and after x.9.9 it is (x+1).0.0 (0.5.9 → 0.6.0,
0.9.9 → 1.0.0). CI refuses a version like 0.5.10.

## How the engine works

- WASAPI shared mode (through `cpal`) on both sides. The capture side is a
  loopback stream on a playback device. It uses each device's
  native format, so 44.1/48/96 kHz and f32/i16/i32 all work.
- Lock-free ring buffer between capture and playback. An adaptive linear
  resampler handles different sample rates and keeps clock drift in check by
  changing speed by at most 0.3 %.
- RBJ-cookbook biquads with f64 state, in transposed direct form II. Bands set
  to 0 dB are skipped completely.
- Coefficients are swapped atomically (`arc-swap`), so there are no locks in the
  audio callback.
- Reconnects automatically when a device is unplugged or the Windows default
  device changes.
- Single instance. The settings app reads the engine's status over
  `127.0.0.1:47613`.

## Troubleshooting

| Symptom | Fix |
|---|---|
| "playback device 'CABLE Input' to capture from not found" | VB-Cable is not installed, or you haven't rebooted after installing it. |
| No sound | In settings, check that "Send processed audio to" is your real device, then check the engine log. |
| Crackles | Raise the latency to 60–100 ms. Set the CABLE Input format (Properties → Advanced) to the same rate as your speakers. |
| Distortion when boosting | Click **Auto preamp**. |
