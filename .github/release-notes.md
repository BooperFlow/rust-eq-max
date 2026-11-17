**Windows build.** 16-band parametric system equalizer, written in Rust. (Linux builds are under the `linux-v*` releases.)

### What's new in 0.4.0
- New setting **Turn off the EQ when this window is closed** (off by default). When ticked, closing the window stops the engine and it doesn't start at sign-in; opening the app starts it again. In the Direct exe, the EQ is bypassed while the window is closed.

### What's new in 0.3.1
- Direct exe: fixes the EQ not applying. Apply now also restarts *Windows Audio Endpoint Builder* (it caches the device effect settings), allows Windows to load the unsigned filter (`DisableProtectedAudioDG`), and turns off "Disable all enhancements" wherever Windows stores it. If you still don't hear the EQ, restart the PC once.
- Direct exe: new **Diagnostics…** button. It writes a report (devices' effect settings, registration, whether Windows Audio loaded the filter, and the filter's own log) and opens it in Notepad.

### What's new in 0.3.0
- **New: Direct exe, no VB-Cable needed.** `rust-eq-max-x.y.z-direct.exe` is a single file. Tick your speakers or headphones and click Apply: the EQ then runs inside Windows' own audio engine (as an audio processing object), for everything played on that device, with no added latency. Admin permission is needed once per change. Settings apply live and stay on after reboot.
- The virtual-cable versions now capture the cable's playback device (loopback), so a microphone can't be picked by mistake. The output can be any other playback device, including another virtual one.

### Downloads
- **rust-eq-max-x.y.z-direct.exe**: Direct mode, one exe and nothing else to install. It equalizes the playback devices you tick. No separate output device.
- **rust-eq-max-Setup-x.y.z.exe**: the installer (recommended). It adds Start-menu shortcuts and starts the engine when you sign in.
- **rust-eq-max-x.y.z-portable.exe**: a single exe with no installer. Run it to open the settings window, which also starts the engine. Use `--engine` to run only the background engine.

### Updating
The app updates itself: click **Check for updates** in the settings window. Installed copies update through the installer; the portable and Direct exes replace themselves (Direct then asks once for admin to install the new audio filter).

### Requirement (installer and portable exe only)
Install the free **[VB-Audio Virtual Cable](https://vb-audio.com/Cable/)** driver first (run its setup as administrator, then reboot). It provides the "Equalizer" output device that you select in your apps. See the README for setup details.
