#!/bin/bash
# Builds, signs, installs, updates and removes the daemon as an app bundle. The
# launchd job that starts it belongs to `local-dict-ai service`. Run without
# arguments for the commands. Never uses sudo, the login keychain, trust
# settings or the privacy database.
#
# It is also in the packages of the releases, next to a bundle that is already
# built: there it does everything else with that one. `local-dict-ai update`
# runs it.
#
# The reasons behind the signing are in docs/spikes/01-macos-microphone.md.
set -euo pipefail

# Replaced only by the tests, as in `local-dict-ai service`.
LABEL=${LOCAL_DICT_AI_LAUNCHD_LABEL:-local.local-dict-ai.daemon}
APP_NAME=LocalDictAI.app
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$(dirname "$0")/../.." && pwd)
TARGET=${CARGO_TARGET_DIR:-$REPO/target}
PACKAGE="$TARGET/macos/local-dict-ai-macos-aarch64.zip"
BUILT="$TARGET/macos/$APP_NAME"
if [ -d "$HERE/$APP_NAME" ]; then PACKAGED=yes; BUILT="$HERE/$APP_NAME"; else PACKAGED=; fi

HOME=${HOME:?}
# LOCAL_DICT_AI_APP is where `local-dict-ai update` finds itself.
APP=${LOCAL_DICT_AI_APP:-$HOME/Applications/$APP_NAME}
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
# These two as in ldict-ipc/src/paths.rs.
DATA="$HOME/Library/Application Support/local-dict-ai"
LOG_DIR="$HOME/Library/Logs/local-dict-ai"
DOMAIN="gui/$(id -u)"

# The certificate is the identity macOS gives the microphone to. It must
# survive every build, so it is neither in the repository nor in target/.
SIGNING="$HOME/Library/Application Support/local-dict-ai-signing"
KEYCHAIN="$SIGNING/signing.keychain-db"
PASSWORD_FILE="$SIGNING/password"
# codesign only finds identities in keychains on the search list, even with
# --keychain. The list lives under HOME, so a private HOME spares the user's own.
SIGNING_HOME="$SIGNING/home"
CERT_NAME="Local Dict AI Signing"

die() { echo "error: $*" >&2; exit 1; }
loaded() { launchctl print "$DOMAIN/${1:-$LABEL}" >/dev/null 2>&1; }
unloaded() { ! loaded "$@"; }
# service BUNDLE COMMAND: `local-dict-ai service` of that bundle.
service() { env -u LOCAL_DICT_AI_HOME "$1/Contents/MacOS/local-dict-ai" service "$2"; }
# "designated => ..." without its prefix, as codesign -R wants it.
requirement() { codesign --display -r- "$1" 2>/dev/null | sed -n 's/^.*designated => //p'; }

# wait_until SECONDS COMMAND...
wait_until() {
    local tries=$(($1 * 10)); shift
    for _ in $(seq "$tries"); do "$@" && return; sleep 0.1; done
    return 1
}

certificate() {
    [ ! -f "$KEYCHAIN" ] || return 0
    local tmp search_list
    echo "creating the signing certificate in $SIGNING"
    mkdir -p "$SIGNING_HOME/Library/Preferences"; chmod 700 "$SIGNING"
    tmp=$(mktemp -d) # Expanded now: the local is gone when the trap runs.
    # shellcheck disable=SC2064
    trap "rm -rf '${tmp:?}'" EXIT
    cat > "$tmp/cert.cnf" <<EOF
[req]
prompt = no
distinguished_name = dn
x509_extensions = ext
[dn]
CN = $CERT_NAME
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
subjectKeyIdentifier = hash
EOF
    (umask 077; /usr/bin/openssl rand -hex 24 > "$PASSWORD_FILE")
    # 20 years. LibreSSL's PKCS#12 defaults are the ones `security` can read.
    (umask 077; /usr/bin/openssl req -x509 -newkey rsa:3072 -nodes -sha256 -days 7300 \
        -config "$tmp/cert.cnf" -keyout "$tmp/key.pem" -out "$tmp/cert.pem" 2>/dev/null
     /usr/bin/openssl pkcs12 -export -inkey "$tmp/key.pem" -in "$tmp/cert.pem" \
        -name "$CERT_NAME" -out "$tmp/id.p12" -passout "file:$PASSWORD_FILE")

    search_list=$(security list-keychains -d user)
    security create-keychain -p "$(cat "$PASSWORD_FILE")" "$KEYCHAIN"
    # No auto-lock timeout; it still locks at logout, and sign unlocks it.
    security set-keychain-settings "$KEYCHAIN"
    security import "$tmp/id.p12" -k "$KEYCHAIN" -P "$(cat "$PASSWORD_FILE")" -T /usr/bin/codesign >/dev/null
    # Without this, codesign would open a dialog asking to use the key.
    security set-key-partition-list -S apple-tool:,apple: -s \
        -k "$(cat "$PASSWORD_FILE")" "$KEYCHAIN" >/dev/null
    HOME="$SIGNING_HOME" security list-keychains -d user -s "$KEYCHAIN"
    [ "$(security list-keychains -d user)" = "$search_list" ] \
        || echo "warning: the user keychain search list changed, see security list-keychains" >&2
}

# sign IDENTIFIER PATH
sign() {
    local sha
    security unlock-keychain -p "$(cat "$PASSWORD_FILE")" "$KEYCHAIN"
    sha=$(security find-identity -p codesigning "$KEYCHAIN" | awk '/^ *1\)/ {print $2; exit}')
    [ -n "$sha" ] || die "no identity in $KEYCHAIN: run purge and start over"
    HOME="$SIGNING_HOME" codesign --force --timestamp=none --identifier "$1" \
        --keychain "$KEYCHAIN" --sign "$sha" "$2"
}

# The bundle, not signed yet.
assemble() {
    [ -z "$PACKAGED" ] || return 0
    local features version
    features=local-dict-ai-daemon/microphone
    # The speech engine, if this version of the sources has it.
    ! grep -q '^metal *=' "$REPO/crates/local-dict-ai-daemon/Cargo.toml" || features=$features,local-dict-ai-daemon/metal
    features=${LOCAL_DICT_AI_FEATURES:-$features}
    echo "building with $features"
    (cd "$REPO" && cargo build --release --locked -p local-dict-ai -p local-dict-ai-daemon --features "$features")

    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$REPO/Cargo.toml" | head -1)
    rm -rf "${BUILT:?}"; mkdir -p "$BUILT/Contents/MacOS" "$BUILT/Contents/Resources"
    # The client travels with the daemon, so that they always match.
    cp "$TARGET/release/local-dict-ai-daemon" "$TARGET/release/local-dict-ai" "$BUILT/Contents/MacOS/"
    cp "$REPO/LICENSE" "$REPO/THIRD-PARTY-LICENSES.txt" "$BUILT/Contents/Resources/"
    # 14.2 is what the capture library links against.
    cat > "$BUILT/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$LABEL</string>
  <key>CFBundleName</key><string>Local Dict AI</string>
  <key>CFBundleDisplayName</key><string>Local Dict AI</string>
  <key>CFBundleExecutable</key><string>local-dict-ai-daemon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>14.2</string>
  <key>LSUIElement</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Needed for dictation. Audio is transcribed on this Mac and is not saved.</string>
</dict></plist>
EOF
    plutil -lint -s "$BUILT/Contents/Info.plist"
}

cmd_build() {
    assemble
    certificate
    sign "$LABEL.cli" "$BUILT/Contents/MacOS/local-dict-ai"
    sign "$LABEL" "$BUILT"
    codesign --verify --strict --deep "$BUILT"
    echo "built $BUILT"
}

# For a release: whoever installs it signs it, with a certificate of their own.
cmd_package() {
    [ -z "$PACKAGED" ] || die "this is a package already"
    # What Info.plist declares, whatever the system of who builds.
    export MACOSX_DEPLOYMENT_TARGET=14.2
    assemble
    rm -f "${PACKAGE:?}"
    (cd "$TARGET/macos" && zip -qry "$PACKAGE" "$APP_NAME")
    (cd "$HERE" && zip -q "$PACKAGE" bundle.sh)
    echo "packed $PACKAGE"
}

# Copies next to the target first, so the swap itself is two renames. The
# previous bundle stays in $APP.old.
swap_bundle() {
    if [ -d "$APP" ]; then
        codesign --verify -R "=$(requirement "$APP")" "$BUILT" 2>/dev/null \
            || echo "warning: signed with another certificate, macOS will want the microphone permission again" >&2
    fi
    mkdir -p "$(dirname "$APP")"
    rm -rf "${APP:?}.new"
    cp -R "$BUILT" "$APP.new"
    # Without $APP, somebody interrupted this function: .old is the only copy.
    [ ! -d "$APP" ] || { rm -rf "${APP:?}.old"; mv "$APP" "$APP.old"; }
    mv "$APP.new" "$APP"
}

# Puts the bundle that was built in place of the installed one, if any, and
# starts its daemon. If it does not answer, the previous one comes back.
#
# launchd loads the job again: it remembers the signature of the program that it
# loaded, and can refuse the new one (OS_REASON_CODESIGNING). While it is not
# loaded, no command can start the old daemon either.
replace_bundle() {
    unload "$LABEL"; swap_bundle
    if service "$APP" install && service_answers; then
        rm -rf "${APP:?}.old"
        return
    fi
    [ -d "$APP.old" ] || die "the new version does not start"
    # In a subshell, because it can die.
    (unload "$LABEL") || true
    rm -rf "${APP:?}"; mv "$APP.old" "$APP"
    service "$APP" install || die "the new version does not start; the previous one is back, but does not start either"
    die "the new version does not start; the previous one is back"
}

service_answers() { env -u LOCAL_DICT_AI_HOME "$APP/Contents/MacOS/local-dict-ai" status >/dev/null; }

unload() {
    loaded "$1" || return 0
    # Without a label it would close the whole session of the user.
    launchctl bootout "$DOMAIN/${1:?}" || true
    wait_until 20 unloaded "$1" || die "launchd does not let go of $1"
}

cmd_install() {
    cmd_build
    replace_bundle
    echo "installed; client: $APP/Contents/MacOS/local-dict-ai"
}

cmd_update() {
    loaded || die "not installed: run install"
    cmd_build
    replace_bundle
    echo "updated"
}

cmd_restart() {
    loaded || die "not installed: run install"
    service "$APP" restart || die "if the installed version is older than this script, run update"
    echo "restarted"
}

# Asks for the microphone if macOS has not done it yet, and restarts the daemon.
cmd_authorize() { doctor; }

# Without a terminal it never asks.
cmd_permission() { doctor </dev/null; }

doctor() {
    [ -x "$APP/Contents/MacOS/local-dict-ai" ] || die "not installed: run install"
    "$APP/Contents/MacOS/local-dict-ai" doctor --help >/dev/null 2>&1 \
        || die "the installed version is older than this script: run update"
    env -u LOCAL_DICT_AI_HOME "$APP/Contents/MacOS/local-dict-ai" doctor
}

cmd_uninstall() {
    unload "$LABEL"
    rm -rf "${APP:?}" "${APP:?}.new" "${APP:?}.old" "${PLIST:?}" "${LOG_DIR:?}" "${DATA:?}/run" \
        "${DATA:?}/updates"
    rmdir "$DATA" 2>/dev/null || true
    echo "removed agent, bundle, socket and logs"
    [ ! -d "$DATA" ] || echo "kept configuration and models: $DATA"
    [ ! -d "$SIGNING" ] || echo "kept the certificate, for the next build: $SIGNING"
}

cmd_purge() {
    cmd_uninstall
    [ ! -f "$KEYCHAIN" ] || security delete-keychain "$KEYCHAIN"
    rm -rf "${SIGNING:?}" "${BUILT:?}"
    echo "removed the certificate and the build"
}

case ${1:-} in
    build|package|install|update|restart|permission|authorize|uninstall|purge) "cmd_$1" ;;
    *) cat >&2 <<EOF
usage: $0 <command>
In the package of a release, the bundle next to this script is not built.
  install      build, sign and install the bundle, and start the daemon
  authorize    local-dict-ai doctor: lets macOS ask for the microphone, if it has not yet
  update       build, replace the installed bundle and restart the daemon
  restart      restart the daemon
  permission   local-dict-ai doctor, without asking for the microphone
  uninstall    remove everything but configuration, models and certificate
  purge        uninstall, then remove certificate and build
  build        only build and sign
  package      build without signing, and pack the bundle for a release
LOCAL_DICT_AI_FEATURES=<list> replaces the cargo features of the build.
EOF
       exit 2 ;;
esac
