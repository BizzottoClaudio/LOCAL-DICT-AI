# Releases and updates

`local-dict-ai update` installs the latest [release on GitHub](https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases), if it is newer than the installed programs. The release is built and published by `.github/workflows/release.yml`.

## Publishing a release

1. If the dependencies have changed, `scripts/licenses/generate.sh`, which writes `THIRD-PARTY-LICENSES.txt`.
2. Update `version` in `Cargo.toml`, in the form `X.Y.Z`, then `cargo check --workspace`, which updates `Cargo.lock`. Commit on `main` and green CI.
3. Create the tag with the same version and push it:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

4. The "Release" workflow checks that tag and version match, builds the packages for the two systems and publishes the release when they are all ready. If one part fails it publishes nothing.

- An update only happens towards a higher version. A bad release is fixed by publishing another one with a higher number: removing it does not roll back those who have already installed it.
- Run by hand (`gh workflow run release.yml`), the workflow builds the packages without publishing: they are downloaded from the run's page.

| Release file | Content |
|---|---|
| `local-dict-ai-windows-x86_64.zip` | `local-dict-ai.exe`, `local-dict-ai-daemon.exe`, `version.txt`, `LICENSE`, `THIRD-PARTY-LICENSES.txt` |
| `local-dict-ai-macos-aarch64.zip` | `LocalDictAI.app` without the final signature, with the licenses in `Contents/Resources`, and `bundle.sh` |
| `local-dict-ai-release.json` | Version, and for each system file, size and SHA-256 |

## What `local-dict-ai update` does

1. Reads `local-dict-ai-release.json` of the latest release and stops if it is not newer. With `--check` it stops here anyway.
2. If a dictation is in progress it refuses, with exit 4.
3. Downloads the package into the data folder, under `updates`, verifies its SHA-256 and checks that the new `local-dict-ai` runs. Up to here nothing has changed, and Ctrl+C cancels.
4. Stops the daemon, replaces the programs, restarts the daemon and checks that it answers. If it does not answer it puts the previous programs back, restarts those and exits with 70.

Configuration, models, logs and the start at login do not change.

- **Windows.** The programs in the folder of `local-dict-ai.exe` are updated. A running program cannot be deleted, so a `local-dict-ai.exe.….replaced` stays next to it: the next update removes it, or `build.ps1 uninstall`.
- **macOS.** The bundle that contains `local-dict-ai` is updated, and it must be installed. This is done by the `bundle.sh` script of the package, which signs the new bundle with the certificate created on that Mac: this is why the microphone permission remains. The key never leaves the Mac and there are no secrets in the repo. If the certificate is no longer there it creates another one, warns, and macOS will ask for the permission again.

Local Dict AI does not look for updates on its own: it connects to GitHub only when you run `local-dict-ai update`, and it sends no data about who uses it.

Authenticity rests on HTTPS and on the project's GitHub account: the SHA-256 is published next to the package and protects against a faulty download, not against whoever could publish a release.
