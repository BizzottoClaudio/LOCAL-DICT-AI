# 10: real microphone and macOS bundle

Machine: Mac. Ownership: `crates/ldict-engine/src/microphone.rs`, its feature and dependency, choice of source in `ldictd`, `scripts/macos/`, `docs/macos.md`. Sources: `docs/spikes/01-macos-microphone.md`, `spikes/mic-macos/`, capture section of `docs/spikes/02-windows-runtime.md`.

## Microphone

- `handy-recorder = "=0.1.2"` behind `AudioSource`, system default device read at every opening, mono 16 kHz.
- The permission is read before opening and the prompt is never triggered. On Windows, privacy switch off: `PermissionDenied`.
- Lost device, stall and suspension become `AudioFault`. On close the device is really closed and the sink is no longer called, even if the `Drop` arrives during a fault.
- Tests with hardware are visibly skipped if the device or the permission is missing.

## Bundle

- Scripts to build, sign, install, update by rename and uninstall `ldictd` in a `.app` bundle with LaunchAgent, derived from `spike.sh`: `ThrottleInterval` 1, certificate in a dedicated keychain kept across builds, private `HOME` for signing. Identifiers different from those of the spike, which the user may have installed: do not touch it.
- The daemon outside the bundle works for development, but warns in the log that the permission would be attributed to the terminal.
- Explicit command to make the daemon show the prompt, minimal and separate from `listen`: it brings forward the part of `doctor` that M1 needs. If it requires a new protocol message, propose it in the report and meanwhile use a mechanism local to the script.
- `docs/macos.md`: installation and first dictation in a few steps.

Do not trigger the prompt, do not touch TCC, the login keychain, system trust; no `sudo`. At the end uninstall what was installed.

## Done when

Checks of `specs/README.md` green with and without the `microphone` feature on the Mac, compilation on Windows in on-demand CI, install/update/uninstall cycle tried, steps for the user written.
