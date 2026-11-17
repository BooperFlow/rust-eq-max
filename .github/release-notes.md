**Windows build.** 16-band parametric system equalizer, written in Rust. (Linux builds are under the `linux-v*` releases.)

### Downloads
- **rust-eq-max-Setup-x.y.z.exe**: the installer (recommended). It adds Start-menu shortcuts and starts the engine when you sign in.
- **rust-eq-max-x.y.z-portable.exe**: a single exe with no installer. Run it to open the settings window, which also starts the engine. Use `--engine` to run only the background engine.

### Updating
The app updates itself: click **Check for updates** in the settings window. Installed copies update through the installer; the portable exe replaces itself.

### Requirement
Install the free **[VB-Audio Virtual Cable](https://vb-audio.com/Cable/)** driver first (run its setup as administrator, then reboot). It provides the "Equalizer" output device that you select in your apps. See the README for setup details.
