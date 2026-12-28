#!/bin/bash
# Builds, signs, installs and removes the microphone spike. Run without
# arguments for the commands. Never uses sudo, the login keychain or trust settings.
set -euo pipefail

LABEL=local.ldict.micspike
APP_NAME="LDict Mic Spike.app"
HERE=$(cd "$(dirname "$0")/.." && pwd)
SUPPORT="$HOME/Library/Application Support/LDictMicSpike"
KEYCHAIN="$SUPPORT/signing/signing.keychain-db"
PASSWORD_FILE="$SUPPORT/signing/password"
# codesign only finds identities in keychains on the search list, even with
# --keychain. The list lives under HOME, so a private HOME spares the user's own.
SIGNING_HOME="$SUPPORT/signing/home"
CERT_NAME="LDict Mic Spike Signing"
APP="$HOME/Applications/$APP_NAME"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG_DIR="$HOME/Library/Logs/LDictMicSpike"
DOMAIN="gui/$(id -u)"
OUT="$HERE/target/bundles"

die() { echo "error: $*" >&2; exit 1; }
built() { [ -d "$OUT/$1/$APP_NAME" ] || die "build '$1' does not exist: run build $1"; }
loaded() { launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1; }
# "designated => ..." without its prefix, as codesign -R wants it.
requirement() { codesign --display -r- "$1" 2>/dev/null | sed -n 's/^.*designated => //p'; }
cdhash() { codesign --display -vvv "$1" 2>&1 | sed -n 's/^CDHash=//p'; }

cmd_cert() {
    if [ -f "$KEYCHAIN" ]; then echo "keychain already there: $KEYCHAIN"; return; fi
    local tmp search_list
    mkdir -p "$SIGNING_HOME/Library/Preferences"; chmod 700 "$SUPPORT" "$SUPPORT/signing"
    tmp=$(mktemp -d); # Expanded now: the local is gone when the trap runs.
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'" EXIT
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
    # No auto-lock timeout; it still locks at logout, and build unlocks it.
    security set-keychain-settings "$KEYCHAIN"
    security import "$tmp/id.p12" -k "$KEYCHAIN" -P "$(cat "$PASSWORD_FILE")" -T /usr/bin/codesign >/dev/null
    # Without this, codesign would open a dialog asking to use the key.
    security set-key-partition-list -S apple-tool:,apple: -s \
        -k "$(cat "$PASSWORD_FILE")" "$KEYCHAIN" >/dev/null
    HOME="$SIGNING_HOME" security list-keychains -d user -s "$KEYCHAIN"
    [ "$(security list-keychains -d user)" = "$search_list" ] \
        || echo "warning: the user keychain search list changed, see security list-keychains" >&2
    security find-identity -p codesigning "$KEYCHAIN"
}

# Signs $1. MICSPIKE_IDENTITY overrides the dedicated keychain: "-" for ad hoc,
# or the name of an Apple Development identity already in the user's keychains.
sign() {
    if [ -n "${MICSPIKE_IDENTITY:-}" ]; then
        codesign --force --timestamp=none --identifier "$LABEL" --sign "$MICSPIKE_IDENTITY" "$1"
        return
    fi
    [ -f "$KEYCHAIN" ] || die "no signing keychain: run cert first"
    security unlock-keychain -p "$(cat "$PASSWORD_FILE")" "$KEYCHAIN"
    local sha
    sha=$(security find-identity -p codesigning "$KEYCHAIN" | awk '/^ *1\)/ {print $2; exit}')
    [ -n "$sha" ] || die "no code signing identity in $KEYCHAIN"
    HOME="$SIGNING_HOME" codesign --force --timestamp=none --identifier "$LABEL" \
        --keychain "$KEYCHAIN" --sign "$sha" "$1"
}

cmd_build() {
    local id=${1:?build id} app
    [[ $id =~ ^[A-Za-z0-9._-]+$ ]] || die "build id: letters, digits, dot, dash and underscore only"
    app="$OUT/$id/$APP_NAME"
    (cd "$HERE" && MICSPIKE_BUILD_ID="$id" cargo build --release --locked)
    rm -rf "${OUT:?}/$id"; mkdir -p "$app/Contents/MacOS"
    cp "$HERE/target/release/micspiked" "$app/Contents/MacOS/"
    cp "$HERE/target/release/micspike" "$OUT/$id/"
    cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$LABEL</string>
  <key>CFBundleName</key><string>LDict Mic Spike</string>
  <key>CFBundleExecutable</key><string>micspiked</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.0.0</string>
  <key>CFBundleVersion</key><string>$id</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Prova del permesso microfono per il servizio di dettatura locale. L'audio non viene salvato.</string>
</dict></plist>
EOF
    plutil -lint -s "$app/Contents/Info.plist"
    sign "$app"
    codesign --verify --strict --verbose=2 "$app"
    echo "cdhash=$(cdhash "$app")"
    echo "requirement=$(requirement "$app")"
}

# Do two builds count as the same code? Each must satisfy the other's requirement.
cmd_compare() {
    local a b app_a app_b req_a req_b ok=0
    a=${1:?first build id}; b=${2:?second build id}; built "$a"; built "$b"
    app_a="$OUT/$a/$APP_NAME"; app_b="$OUT/$b/$APP_NAME"
    req_a=$(requirement "$app_a"); req_b=$(requirement "$app_b")
    echo "$a: cdhash=$(cdhash "$app_a") requirement=$req_a"
    echo "$b: cdhash=$(cdhash "$app_b") requirement=$req_b"
    [ "$(cdhash "$app_a")" != "$(cdhash "$app_b")" ] || die "same cdhash: these are not two different builds"
    codesign --verify -R "=$req_a" "$app_b" || ok=1
    codesign --verify -R "=$req_b" "$app_a" || ok=1
    [ $ok = 0 ] && echo "SAME code identity" || echo "DIFFERENT code identity"
    return $ok
}

# Copies next to the target first, so the swap itself is two renames.
swap_bundle() {
    mkdir -p "$HOME/Applications"
    rm -rf "$APP.new" "$APP.old"
    cp -R "$OUT/$1/$APP_NAME" "$APP.new"
    [ ! -d "$APP" ] || mv "$APP" "$APP.old"
    mv "$APP.new" "$APP"
    rm -rf "$APP.old"
    mkdir -p "$SUPPORT/bin"
    cp "$OUT/$1/micspike" "$SUPPORT/bin/micspike.new"
    mv "$SUPPORT/bin/micspike.new" "$SUPPORT/bin/micspike"
}

# launchctl returns before the job is gone; both callers need it gone.
wait_until() { for _ in $(seq 100); do "$@" && return; sleep 0.1; done; die "timed out: $*"; }
unloaded() { ! loaded; }
stopped() { ! launchctl print "$DOMAIN/$LABEL" 2>/dev/null | grep -q '^	pid = '; }

unload() {
    loaded || return 0
    launchctl bootout "$DOMAIN/$LABEL" || true
    wait_until unloaded
}

cmd_install() {
    built "${1:?build id}"; unload; swap_bundle "$1"
    mkdir -p "$LOG_DIR" "$(dirname "$PLIST")"
    cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key><array><string>$APP/Contents/MacOS/micspiked</string></array>
  <key>AssociatedBundleIdentifiers</key><string>$LABEL</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>RunAtLoad</key><true/>
  <!-- Default is 10: a restart right after a stop would wait that long. -->
  <key>ThrottleInterval</key><integer>${MICSPIKE_THROTTLE:-1}</integer>
  <key>StandardOutPath</key><string>$LOG_DIR/daemon.log</string>
  <key>StandardErrorPath</key><string>$LOG_DIR/daemon.log</string>
</dict></plist>
EOF
    plutil -lint -s "$PLIST"
    launchctl bootstrap "$DOMAIN" "$PLIST"
    echo "installed build $1; client: $SUPPORT/bin/micspike"
}

# The update path of PLAN.md: stop, swap by rename, restart. The job stays loaded.
cmd_update() {
    built "${1:?build id}"; loaded || die "not installed: run install $1"
    stopped || launchctl kill SIGTERM "$DOMAIN/$LABEL"
    wait_until stopped
    swap_bundle "$1"
    launchctl kickstart "$DOMAIN/$LABEL"
    echo "updated to build $1"
}

cmd_uninstall() {
    unload
    rm -rf "$APP" "$APP.new" "$APP.old" "$PLIST" "$LOG_DIR" "$SUPPORT/run" "$SUPPORT/bin"
    echo "removed agent, bundle, client, socket and logs; signing keychain kept (purge removes it)"
}

cmd_purge() {
    cmd_uninstall
    [ ! -f "$KEYCHAIN" ] || security delete-keychain "$KEYCHAIN"
    rm -rf "$SUPPORT" "$OUT"
    echo "removed signing keychain and built bundles"
}

case ${1:-} in
    cert|build|compare|install|update|uninstall|purge) c=$1; shift; "cmd_$c" "$@" ;;
    *) cat >&2 <<EOF
usage: $0 <command>
  cert             create the self-signed certificate in its own keychain
  build ID         compile, bundle and sign a build called ID
  compare ID ID    check that two builds share one code identity
  install ID       install the bundle and load the LaunchAgent
  update ID        replace the installed build, keeping the agent loaded
  uninstall        remove everything except the signing keychain
  purge            uninstall, then remove keychain and builds
MICSPIKE_IDENTITY=<name> (or "-" for ad hoc) signs with another identity.
EOF
       exit 2 ;;
esac
