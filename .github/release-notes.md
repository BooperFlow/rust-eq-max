**Linux build.** 16-band parametric system equalizer, written in Rust. Windows builds are the `v*` releases.

### What's new in 0.4.0
- New setting **Turn off the EQ when this window is closed** (off by default). When ticked, closing the window stops the engine and removes the Rust EQ Max device (apps fall back to your real output), and nothing starts at login; opening the app turns it back on.

### Download
- **rust-eq-max-x.y.z-linux-x86_64.tar.gz**: the program plus install and uninstall scripts. It needs glibc 2.35 or newer (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch).

### Install
```bash
tar xzf rust-eq-max-*-linux-x86_64.tar.gz
cd rust-eq-max-*-linux-x86_64
./install.sh
```
No root access is needed. The script installs to `~/.local/bin`, adds "Rust EQ Max" to your app menu, and starts the engine at login.

Then choose **Rust EQ Max** as the output device in your apps or sound settings. The engine creates this virtual device itself, so no extra driver is needed.

### Updating
The app updates itself: click **Check for updates** in the settings window, or run `rust-eq-max --update`.

### Requirement
PipeWire (`pw-cat`, `pw-cli`, `pw-dump`; package `pipewire-bin` on Debian/Ubuntu or `pipewire-utils` on Fedora) or PulseAudio (`pactl`, `parec`, `pacat`; package `pulseaudio-utils`).
