16-band parametric system equalizer, written in Rust, for **Windows and Linux**. Every release contains the files for both systems.

### What's new in 0.5.2
- **Auto gain** button: evens out the volume. Quiet sound gets louder (up to +20 dB), loud sound gets quieter, and a built-in limiter stops boosted peaks from clipping. It works with the EQ on or off. The Target slider sets how loud it aims for (default -18 dB). Silence isn't boosted, so background hiss doesn't swell during pauses.

### What's new in 0.5.1
- **Tray icon** on Windows and Linux. While Rust EQ Max runs in the background, its icon sits in the system tray, and closing the settings window keeps it there. Click it to open the settings. The menu has Open settings, EQ on (quick on/off) and Quit. On plain GNOME (Debian, Fedora), install the AppIndicator extension to see tray icons: `sudo apt install gnome-shell-extension-appindicator`.
- The settings window picks up changes made from the tray while it's open.
- Version numbers never go past 9 in the second or third digit: after 0.5.9 comes 0.6.0.

### What's new in 0.5.0
- Windows Direct exe: fixes the EQ not applying on recent Windows builds. Windows Audio runs with a restricted account that couldn't read the EQ settings, so the filter loaded but stayed flat. The settings folder now grants it access, and the filter keeps a fallback log that **Diagnostics…** includes.
- One release per version, with the Windows and Linux files together. In-app updates look for the newest version that has a file for your system.

### Downloads
**Windows**
- **rust-eq-max-x.y.z-direct.exe**: Direct mode. One exe, nothing else to install. Tick your speakers or headphones and click Apply; the EQ then runs inside Windows' own audio engine. No separate output device. Needs admin once per change.
- **rust-eq-max-Setup-x.y.z.exe**: installer, virtual-cable mode. It adds Start-menu shortcuts and starts the engine when you sign in. Needs the free **[VB-Audio Virtual Cable](https://vb-audio.com/Cable/)** (run its setup as administrator, then reboot). That gives you a separate "Equalizer" output device to pick in apps.
- **rust-eq-max-x.y.z-portable.exe**: the virtual-cable version as a single exe, without an installer. Also needs VB-Cable.

**Linux**
- **rust-eq-max-x.y.z-linux-x86_64.tar.gz**: needs glibc 2.35 or newer (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch) and PipeWire or PulseAudio. Install without root:
  ```bash
  tar xzf rust-eq-max-*-linux-x86_64.tar.gz
  cd rust-eq-max-*-linux-x86_64
  ./install.sh
  ```
  It adds a "Rust EQ Max" output device and an app-menu entry, and starts the engine at login. Uninstall with `~/.local/share/rust-eq-max/uninstall.sh`.

### Updating
Click **Check for updates** in the settings window. It updates to the newest release that has a file for your system:
- The Windows installer version updates through the installer.
- The portable, Direct and Linux versions replace themselves.
- The Direct version then asks once for admin to install the new audio filter.
