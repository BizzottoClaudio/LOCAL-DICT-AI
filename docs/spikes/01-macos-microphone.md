# Spike 1: microphone permission on macOS

Tried on 2026-12-29 on an Apple Silicon Mac, macOS 26.6.2 (25G83), Command Line Tools only, Rust 1.97.0. Code in `spikes/mic-macos/`.

**Partial outcome.** A self-signed certificate, never made trusted, gives two different builds the same code identity, and TCC attributes the requests to the bundle. Whether the granted permission really survives a new build and a reboot can only be told by the user's test, described below.

## What there is

- `micspiked`: daemon in the `LDict Mic Spike.app` bundle. It starts only from launchd. Commands: `status`, `request` (the only one that shows the prompt), `capture N`, `quit`. If the permission is not `authorized`, `capture` refuses without opening the microphone. Of the samples it keeps only count and level.
- `micspike`: client. If the daemon is stopped it wakes it with `launchctl kickstart`. Exit codes: 0 success, 3 daemon unreachable, 5 permission missing, 70 other error.
- `scripts/spike.sh`: `cert`, `build`, `compare`, `install`, `update`, `uninstall`, `purge`.

Everything that gets installed lives in `~/Applications/LDict Mic Spike.app`, `~/Library/LaunchAgents/local.ldict.micspike.plist`, `~/Library/Application Support/LDictMicSpike/` and `~/Library/Logs/LDictMicSpike/`.

## Verified

| What | Evidence |
|---|---|
| The self-signed certificate signs without being trusted by the system | `codesign --verify --strict` answers `satisfies its Designated Requirement`; `find-identity` still flags it `CSSMERR_TP_NOT_TRUSTED` |
| Login keychain and the user's keychain search list not touched | `security list-keychains` and `default-keychain` identical before and after |
| Designated requirement stable between two builds | `spike.sh compare A B`: different cdhashes, same requirement `identifier "local.ldict.micspike" and certificate leaf = H"…"`, and each build satisfies the other's |
| With ad hoc signing it is not so | Same comparison with `MICSPIKE_IDENTITY=-`: the requirement is the cdhash, `DIFFERENT code identity` |
| The process is attributed to the bundle | In the `tccd` log: `AUTHREQ_SUBJECT … subject=local.ldict.micspike`. The daemon is responsible for itself, with `ppid=1` |
| Launched from a shell it would be attributed to the terminal | `micspiked identity` run from a shell names as responsible the app hosting the shell |
| With permission not determined `capture` does not open the microphone | `not_authorized` response, exit 5, no prompt |
| Wake-up, update by rename with the job loaded, orphan socket after `kill -9` | The client finds the daemon again in all cases and `status` reports the new build |
| Complete uninstall | After `purge`: no job, process, bundle, plist, log or keychain |

`launchctl procinfo`, indicated by the plan, requires root and was not used here. It is replaced by the `tccd` log and `responsibility_get_pid_responsible_for_pid`, a private macOS symbol: fine as evidence, it must not be carried into the product.

## To be verified

- The prompt appears when an agent without an interface asks for it, with the right name and text.
- Real capture: the code compiles and the level computation has its tests, but the microphone has never been opened.
- The permission stays after a new build and after a reboot.
- Capture works starting from Terminal and from another app.
- The Apple Development certificate, only if the self-signed one is not enough.

## Steps for the user

From the repo root, in Terminal:

```sh
cd spikes/mic-macos
C="$HOME/Library/Application Support/LDictMicSpike/bin/micspike"
```

macOS may notify that a background item was added: it must be left enabled.

1. **Install build A.**
   ```sh
   scripts/spike.sh cert && scripts/spike.sh build A && scripts/spike.sh install A
   "$C" status
   ```
   Expected: `build=A`, `authorization=not_determined`. If it already says something else, stop and note it down.
2. **Grant the permission.** `"$C" request`, then accept the prompt within 2 minutes. It must name "LDict Mic Spike", not Terminal. Expected: `authorization=authorized`.
3. **Capture from Terminal.** `"$C" capture 3`, while speaking. Expected: `result=ok`, `rms_dbfs` finite and higher than in silence. `all_zero` means the system delivers silence.
4. **Capture from another app.** Stop the daemon with `"$C" quit`, then in Script Editor run:
   ```applescript
   do shell script "\"$HOME/Library/Application Support/LDictMicSpike/bin/micspike\" capture 3"
   ```
   Expected: `result=ok` and no prompt in the name of Script Editor.
5. **Rebuild.** Do not run `cert` again after a `purge`: the certificate must stay the same.
   ```sh
   scripts/spike.sh build B && scripts/spike.sh compare A B && scripts/spike.sh update B
   "$C" status; "$C" capture 3
   ```
   Expected: `SAME code identity`, `build=B`, `authorization=authorized`, no prompt, `result=ok`.
6. **Reboot the Mac**, log back in, reopen Terminal, redefine `C` and repeat `"$C" status; "$C" capture 3`. Expected: as in step 5. If the `woke daemon` line does not appear, the daemon had already started at login.
7. **Rebuild after the reboot.** Like step 5 with `build C`, `compare B C`, `update C`. It also tests unlocking the keychain, which closes at reboot.
8. **Optional, with privileges:** `sudo launchctl procinfo <pid>`, with the pid taken from `status`.
9. **Clean up.** `tccutil reset Microphone local.ldict.micspike`, which deletes only the decision about this bundle, then `scripts/spike.sh purge`. In this order, so that `tccutil` still finds the bundle.

| Step | Expected | Observed | Outcome |
|---|---|---|---|
| 1. Initial state | `not_determined` | | |
| 2. Prompt in the bundle's name | `authorized` | | |
| 3. Capture from Terminal | `ok`, plausible level | | |
| 4. Capture from Script Editor | `ok`, no prompt | | |
| 5. Build B | `authorized`, no prompt | | |
| 6. After the reboot | `authorized`, no prompt | | |
| 7. Build C after the reboot | `authorized`, no prompt | | |

The spike is passed if 2–7 give the expected outcome.

## If self-signed is not enough

**Apple Development certificate from a free Apple ID.** It needs Xcode, which is not on this Mac. From Xcode, in the account settings, add the Apple ID and create an Apple Development certificate. Then:

```sh
tccutil reset Microphone local.ldict.micspike
security find-identity -v -p codesigning
export MICSPIKE_IDENTITY="Apple Development: …"
scripts/spike.sh build D && scripts/spike.sh install D
```

Steps 2–7 are repeated. The key lives in the login keychain, so `codesign` may ask for permission to use it. According to TN3127 the default requirement is based on the certificate's Common Name and on the Apple issuer, not on the certificate hash: a renewal with the same name should keep the identity. It has not been tried.

**Plan B, if no certificate makes the permission persist.** After every build the user grants the permission again:

1. the build script updates the bundle and restarts the daemon;
2. `doctor` reads the state from the daemon and, if it is `not_determined`, makes it show the prompt;
3. if the state is `denied`, `doctor` refers to System Settings, Privacy & Security, Microphone, or to `tccutil reset Microphone <bundle id>` followed by a new `doctor`;
4. as long as the permission is missing `listen` exits with 5, as already planned.

It costs one click per build on the development machines only and does not change the architecture.

## Consequences for M1 and M3

- **`ThrottleInterval` must be lowered in the plist.** With the default value of 10 s, a daemon stopped or crashed shortly after startup comes back up only after about 10 s (measured 9.1–10.1 s). With 1 the wake-up takes between 0.03 and 1.1 s.
- **`launchctl kickstart` stays blocked during that wait.** The CLI's timeout on the socket must be counted from when `kickstart` returns.
- **The permission state must be read before opening the microphone.** According to Apple's documentation, without permission capture delivers silence instead of an error, and opening with the state not determined brings up the prompt.
- **`codesign --keychain` is not enough on its own:** it finds the identity only if the keychain is in the search list. The script uses a private `HOME` just for signing, so the user's list does not change. This also applies to the M5 build script.
- **The self-signed certificate is the identity.** The requirement contains the certificate's hash: losing the keychain amounts to changing app and granting the permission again. The M5 script must preserve it from one build to the next. The password is in a 0600 file next to the keychain: it protects from other users, not from the user's own processes.
- Without notarization the hardened runtime is not needed. If it were enabled, the `com.apple.security.device.audio-input` entitlement would also be needed.

## Sources

- [TN3127: Inside Code Signing: Requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)
- [authorizationStatus(for:)](https://developer.apple.com/documentation/avfoundation/avcapturedevice/authorizationstatus(for:)) and [requestAccess(for:completionHandler:)](https://developer.apple.com/documentation/avfoundation/avcapturedevice/requestaccess(for:completionhandler:))
- [NSMicrophoneUsageDescription](https://developer.apple.com/documentation/bundleresources/information-property-list/nsmicrophoneusagedescription)
- [Updating helper executables from earlier versions of macOS](https://developer.apple.com/documentation/servicemanagement/updating-helper-executables-from-earlier-versions-of-macos)
- Man pages of `launchctl`, `launchd.plist`, `codesign`, `security`, `tccutil`
