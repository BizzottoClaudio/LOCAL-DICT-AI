# 02: microphone permission spike on macOS

Spike 1 of `PLAN.md`. Files owned: `spikes/mic-macos/`, `docs/spikes/01-macos-microphone.md`. Crate separate from the workspace.

## To do

- Minimal daemon in Rust that reads the permission status, requests it only on command, opens the microphone and reports the number of samples and the level. No audio saved.
- Reproducible scripts: minimal `.app` bundle with `NSMicrophoneUsageDescription`, signing, LaunchAgent, start with `launchctl kickstart`, complete uninstall.
- Long-lived self-signed certificate in a dedicated keychain, outside the repo. Do not change the system trust settings or the login keychain.
- Verify what can be verified without the user: designated requirement stable across two different builds, attribution of the process to the bundle (`launchctl procinfo`, if it does not require privileges).
- Write in the document the exact steps for the user: accept the prompt, rebuild, reboot, try from Terminal and from another app. Include a table of outcomes to fill in.

Do not touch the TCC database, do not use `sudo`, do not reboot the machine, do not trigger the prompt: the user will do it.

## Done when

The scripts work from installation to uninstall, the document distinguishes verified from to be verified, and plan B is written.
