#!/bin/bash
# Builds, signs, installs, updates and removes the daemon as an app bundle
# started by launchd. Run without arguments for the commands. Never uses sudo,
# the login keychain, trust settings or the privacy database.
#
# The reasons behind the signing are in docs/spikes/01-microfono-macos.md.
set -euo pipefail

LABEL=local.ldict.daemon
APP_NAME=LDict.app
REPO=$(cd "$(dirname "$0")/../.." && pwd)
TARGET=${CARGO_TARGET_DIR:-$REPO/target}
BUILT="$TARGET/macos/$APP_NAME"

HOME=${HOME:?}
APP="$HOME/Applications/$APP_NAME"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
# These two as in ldict-ipc/src/paths.rs.
DATA="$HOME/Library/Application Support/ldict"
LOG_DIR="$HOME/Library/Logs/ldict"
DOMAIN="gui/$(id -u)"

# The certificate is the identity macOS gives the microphone to. It must
# survive every build, so it is neither in the repository nor in target/.
SIGNING="$HOME/Library/Application Support/ldict-signing"
KEYCHAIN="$SIGNING/signing.keychain-db"
PASSWORD_FILE="$SIGNING/password"
# codesign only finds identities in keychains on the search list, even with
# --keychain. The list lives under HOME, so a private HOME spares the user's own.
SIGNING_HOME="$SIGNING/home"
CERT_NAME="LDict Signing"

die() { echo "error: $*" >&2; exit 1; }
loaded() { launchctl print "$DOMAIN/${1:-$LABEL}" >/dev/null 2>&1; }
unloaded() { ! loaded "$@"; }
stopped() { ! launchctl print "$DOMAIN/${1:-$LABEL}" 2>/dev/null | grep -q '^	pid = '; }
answering() { env -u LDICT_HOME "$APP/Contents/MacOS/ldict" status >/dev/null 2>&1; }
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

cmd_build() {
    local features version
    features=ldictd/microphone
    # The speech engine, if this version of the sources has it.
    ! grep -q '^metal *=' "$REPO/crates/ldictd/Cargo.toml" || features=$features,ldictd/metal
    features=${LDICT_FEATURES:-$features}
    echo "building with $features"
    (cd "$REPO" && cargo build --release --locked -p ldict -p ldictd --features "$features")
    certificate

    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$REPO/Cargo.toml" | head -1)
    rm -rf "${BUILT:?}"; mkdir -p "$BUILT/Contents/MacOS"
    # The client travels with the daemon, so that they always match.
    cp "$TARGET/release/ldictd" "$TARGET/release/ldict" "$BUILT/Contents/MacOS/"
    # 14.2 is what the capture library links against.
    cat > "$BUILT/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$LABEL</string>
  <key>CFBundleName</key><string>LDict</string>
  <key>CFBundleExecutable</key><string>ldictd</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>14.2</string>
  <key>LSUIElement</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Serve per la dettatura. L'audio viene trascritto su questo Mac e non viene salvato.</string>
</dict></plist>
EOF
    plutil -lint -s "$BUILT/Contents/Info.plist"
    sign "$LABEL.cli" "$BUILT/Contents/MacOS/ldict"
    sign "$LABEL" "$BUILT"
    codesign --verify --strict --deep "$BUILT"
    echo "built $BUILT"
}

# job LABEL OUTPUT [ARGUMENT]: the plist of a job that runs the daemon.
job() {
    local argument=
    [ $# -lt 3 ] || argument="<string>$3</string>"
    cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$1</string>
  <key>ProgramArguments</key><array><string>$APP/Contents/MacOS/ldictd</string>$argument</array>
  <key>AssociatedBundleIdentifiers</key><string>$LABEL</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>RunAtLoad</key><true/>
  <!-- Default is 10: a restart right after a stop would wait that long. -->
  <key>ThrottleInterval</key><integer>1</integer>
  <!-- By default launchd limits CPU and I/O, and somebody is waiting. -->
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>$2</string>
  <key>StandardErrorPath</key><string>$2</string>
</dict></plist>
EOF
}

# Copies next to the target first, so the swap itself is two renames.
swap_bundle() {
    if [ -d "$APP" ]; then
        codesign --verify -R "=$(requirement "$APP")" "$BUILT" 2>/dev/null \
            || echo "warning: signed with another certificate, macOS will want the microphone permission again" >&2
    fi
    mkdir -p "$HOME/Applications"
    rm -rf "${APP:?}.new" "${APP:?}.old"
    cp -R "$BUILT" "$APP.new"
    [ ! -d "$APP" ] || mv "$APP" "$APP.old"
    mv "$APP.new" "$APP"
    rm -rf "${APP:?}.old"
}

unload() {
    loaded "$1" || return 0
    launchctl bootout "$DOMAIN/$1" || true
    wait_until 20 unloaded "$1" || die "launchd does not let go of $1"
}

stop() {
    stopped || launchctl kill SIGTERM "$DOMAIN/$LABEL"
    wait_until 20 stopped || die "the daemon does not stop"
}

check_answer() {
    # The first start of a new executable can be slow.
    wait_until 30 answering || die "the daemon does not answer, see $LOG_DIR"
}

cmd_install() {
    cmd_build
    unload "$LABEL"; swap_bundle
    mkdir -p "$LOG_DIR" "$(dirname "$PLIST")"
    job "$LABEL" "$LOG_DIR/launchd.log" > "$PLIST"
    plutil -lint -s "$PLIST"
    launchctl bootstrap "$DOMAIN" "$PLIST"
    check_answer
    echo "installed; client: $APP/Contents/MacOS/ldict"
}

# As in PLAN.md: stop, swap by rename, restart. The job stays loaded.
cmd_update() {
    loaded || die "not installed: run install"
    job "$LABEL" "$LOG_DIR/launchd.log" | cmp -s - "$PLIST" || die "the job has changed: run install"
    cmd_build
    stop; swap_bundle
    launchctl kickstart "$DOMAIN/$LABEL"
    check_answer
    echo "updated"
}

cmd_restart() {
    loaded || die "not installed: run install"
    stop
    launchctl kickstart "$DOMAIN/$LABEL"
    check_answer
    echo "restarted"
}

# "(never exited)" until it ends.
exit_code() { launchctl print "$DOMAIN/$1" | sed -n 's/^	last exit code = \([0-9][0-9]*\).*/\1/p'; }
finished() { stopped "$1" && [ -n "$(exit_code "$1")" ]; }

# launch LABEL DIRECTORY ARGUMENT: starts the installed bundle with one
# argument, as launchd runs the daemon: from this shell macOS would attribute
# the microphone to the terminal. What it prints goes to DIRECTORY/output.
launch() {
    [ -d "$APP" ] || die "not installed: run install"
    unload "$1"
    job "$1" "$2/output" "$3" > "$2/job.plist"
    launchctl bootstrap "$DOMAIN" "$2/job.plist"
}

cmd_permission() {
    local name=$LABEL.permission tmp code
    tmp=$(mktemp -d)
    launch "$name" "$tmp" --microphone-permission
    wait_until 30 finished "$name" || echo "no answer from the bundle" >&2
    code=$(exit_code "$name")
    unload "$name"
    cat "$tmp/output"
    rm -rf "${tmp:?}"
    return "${code:-1}"
}

cmd_authorize() {
    local name=$LABEL.request tmp state
    state=$(cmd_permission)
    if [ "$state" = "not determined" ]; then
        echo "answer the request of macOS within two minutes"
        tmp=$(mktemp -d)
        launch "$name" "$tmp" --request-microphone
        # The process that asks may never see the answer: new ones do.
        while ! finished "$name"; do
            state=$(cmd_permission)
            [ "$state" = "not determined" ] || break
            sleep 1
        done
        state=$(cmd_permission)
        unload "$name"
        [ "$state" != "not determined" ] || cat "$tmp/output" >&2
        rm -rf "${tmp:?}"
    fi
    echo "$state"
    if [ "$state" != authorized ]; then
        echo "if it was denied: System Settings > Privacy & Security > Microphone > LDict" >&2
        return 1
    fi
    # Always: the daemon may have started before the answer.
    cmd_restart
}

cmd_uninstall() {
    unload "$LABEL.permission"; unload "$LABEL.request"; unload "$LABEL"
    rm -rf "${APP:?}" "${APP:?}.new" "${APP:?}.old" "${PLIST:?}" "${LOG_DIR:?}" "${DATA:?}/run"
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
    build|install|update|restart|permission|authorize|uninstall|purge) "cmd_$1" ;;
    *) cat >&2 <<EOF
usage: $0 <command>
  install      build, sign and install the bundle, and start the daemon
  authorize    let macOS ask for the microphone in the name of the daemon
  update       build, replace the installed bundle and restart the daemon
  restart      restart the daemon
  permission   print the state of the microphone permission, without asking
  uninstall    remove everything but configuration, models and certificate
  purge        uninstall, then remove certificate and build
  build        only build and sign
LDICT_FEATURES=<list> replaces the cargo features of the build.
EOF
       exit 2 ;;
esac
