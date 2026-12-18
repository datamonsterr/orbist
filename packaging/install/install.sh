#!/bin/sh
set -eu

fail() { printf '%s\n' "$*" >&2; exit 1; }

trusted_home=
profile=
install_tools=true
enroll_home=
pin=
channel=
version=
prefix=${HOME}/.local
base=
headless=false
dry=false
yes=false
while [ "$#" -gt 0 ]; do
    case $1 in
        --channel|--version|--prefix|--base-url|--trusted-home|--profile|--enroll-home|--pin)
            case ${2-} in ''|--*) fail "Missing value for $1" ;; esac
            case $1 in
                --channel) channel=$2 ;;
                --version) version=$2 ;;
                --prefix) prefix=$2 ;;
                --trusted-home) trusted_home=$2 ;;
                --profile) profile=$2 ;;
                --enroll-home) enroll_home=$2 ;;
                --pin) pin=$2 ;;
                --base-url) base=${2%/} ;;
            esac
            shift ;;
        --no-install-tools) install_tools=false ;;
        --dry-run) dry=true ;;
        --headless) headless=true ;;
        --yes) yes=true ;;
        --help)
            cat <<'EOF'
Usage: install.sh [--channel stable|nightly] [--version vX.Y.Z] [--headless]
                  [--prefix DIR] [--base-url URL] [--dry-run] [--yes] [--help]
                  [--trusted-home REPO] [--profile PROFILE] [--no-install-tools]
                  [--enroll-home ADDRESS --pin FINGERPRINT]
--trusted-home reconciles the selected profile and authorizes coding tool installs
unless --no-install-tools is set or dependencies are declined interactively.
Installs to DIR/bin/orbist (default ~/.local/bin/orbist).
Asks for a channel in a terminal unless --channel, --version or --yes is given.
The default is stable. Nightly also accepts stable releases. Pin a tag with --version.
Use a mirror base URL or set ORBIST_MANIFEST_URL to a trusted manifest.
Requires curl, tar, awk and sha256sum or shasum. --yes skips confirmation.
EOF
            exit ;;
        *) fail "Unknown option $1. Try --help." ;;
    esac
    shift
done
if { [ -n "$enroll_home" ] && [ -z "$pin" ]; } || { [ -z "$enroll_home" ] && [ -n "$pin" ]; }; then
    fail "Supply --enroll-home and --pin together"
fi

read_terminal() {
    if [ -t 0 ]; then
        printf '%s' "$1"
        read -r answer
    else
        (: </dev/tty >/dev/tty) 2>/dev/null || return 2
        printf '%s' "$1" >/dev/tty
        read -r answer </dev/tty
    fi
}
if [ -z "$channel" ]; then
    channel=stable
    if ! "$yes" && ! "$dry" && [ -z "$version" ] && [ -z "${ORBIST_MANIFEST_URL:-}" ]; then
        rc=0
        read_terminal 'Choose a channel:
  1) stable   regular releases
  2) nightly  newest builds
Channel [1]: ' || rc=$?
        case $rc in
            0) case $answer in
                ''|1|stable) ;;
                2|nightly) channel=nightly ;;
                *) fail "Expected 1, 2, stable or nightly" ;;
            esac ;;
            1) fail "Cancelled" ;;
        esac
    fi
fi
case $channel in
    stable|nightly) ;;
    alpha) channel=nightly ;;
    *) fail "Expected --channel stable or nightly" ;;
esac
if [ -n "$version" ]; then
    pattern='^v[0-9]+\.[0-9]+\.[0-9]+'
    if [ "$channel" = nightly ]; then pattern="$pattern(-nightly\.[0-9]{8}\.[0-9]+|-alpha\.[0-9]+)?"; fi
    case $version in *[!v0-9.alphnigty-]*) fail "Invalid version" ;; esac
    printf '%s\n' "$version" | grep -Eq "${pattern}$" || fail "Invalid version for $channel"
    release=${base:-https://github.com/orbister/orbist/releases}/download/$version
else
    release=${base:-https://orbister.github.io/orbist}/updates/$channel
fi
case $(uname -s) in
    Darwin) os=macos ;;
    Linux) os=linux ;;
    *) fail "Requires macOS, Linux or WSL" ;;
esac
case $(uname -m) in
    x86_64|amd64) arch=x86_64 ;;
    arm64|aarch64) arch=arm64 ;;
    *) fail "Requires x86_64 or arm64" ;;
esac
case $prefix in /*) ;; *) prefix=$PWD/$prefix ;; esac
manifest=${ORBIST_MANIFEST_URL:-$release/update-manifest.json}
target=$prefix/bin/orbist
printf 'Orbist %s %s/%s headless=%s\nManifest: %s\nInstall to: %s\n' "$channel" "$os" "$arch" "$headless" "$manifest" "$target"
headless_help() {
    "$headless" || return 0
    quoted=$(printf '%s' "$target" | sed "s/'/'\\\\''/g")
    printf "Start the coordinator with '%s' --headless coordinator\\n" "$quoted"
    printf "Start a worker with '%s' --headless worker --join-file <PAIRING_TOKEN_FILE>\\n" "$quoted"
    echo 'Pair separately after startup.'
    if [ "$os" = linux ]; then
        echo "With systemd, start a transient user service with"
        printf "systemd-run --user --unit=orbist '%s' --headless coordinator\n" "$quoted"
        echo "Check with systemctl --user status orbist.service"
    fi
}
if "$dry"; then
    echo 'Dry run. Would download, verify SHA256 and install.'
    headless_help
    exit 0
fi
ask_confirm() {
    read_terminal "$1" || return $?
    case $answer in y|Y|yes|YES) return 0 ;; *) return 1 ;; esac
}
if ! "$yes"; then
    rc=0
    ask_confirm 'Install or replace Orbist? [y/N] ' || rc=$?
    if [ "$rc" -eq 2 ]; then
        fail "Run with --yes to install non-interactively."
    elif [ "$rc" -ne 0 ]; then
        fail "Cancelled"
    fi
    if [ -n "$trusted_home" ] && "$install_tools"; then
        if ! ask_confirm "Install approved dependencies from $trusted_home? [y/N] "; then
            install_tools=false
        fi
    fi
fi

need_python() {
    hint="Use your package manager."
    if [ "$os" = macos ]; then
        hint="On macOS, run: brew install python"
    else
        release_file=${ORBIST_OS_RELEASE:-/etc/os-release}
        [ -r "$release_file" ] || release_file=/usr/lib/os-release
        if [ -r "$release_file" ]; then
            ids=$(sed -n 's/^ID=//p; s/^ID_LIKE=//p' < "$release_file" | tr "\"'\n\t" ' ')
            case " $ids " in
                *" debian "*|*" ubuntu "*) hint="On Debian or Ubuntu, run: sudo apt-get install -y python3" ;;
                *" fedora "*|*" rhel "*|*" centos "*) hint="On Fedora or RHEL, run: sudo dnf install -y python3" ;;
                *" alpine "*) hint="On Alpine, run: sudo apk add python3" ;;
                *" arch "*) hint="On Arch, run: sudo pacman -S --needed python" ;;
            esac
        fi
    fi
    fail "Install Python 3 to read the manifest and archive. $hint
Then rerun the installer."
}
command -v curl >/dev/null || fail "Install curl to download Orbist."
work=$(mktemp -d)
stage=
trap 'rm -rf "$work"; if [ -n "$stage" ]; then rm -f "$stage"; fi' EXIT
trap 'exit 1' HUP INT TERM

fetch() {
    progress_flag=-s
    if [ "${3-}" = progress ] && [ -t 2 ]; then
        progress_flag=--progress-bar
    fi
    case $1 in
        https://*) curl -q -fSL "$progress_flag" --proto '=https' -o "$2" -- "$1" ;;
        file://*) case $manifest in
            file://*) curl -q -fS "$progress_flag" --proto '=file' -o "$2" -- "$1" ;;
            *) fail "Remote manifest cannot select a local file" ;;
        esac ;;
        *) fail "Use HTTPS or file:// for offline testing." ;;
    esac
}
verify_signature() {
    [ -n "${ORBIST_UPDATE_KEY:-}" ] || return 0
    command -v minisign >/dev/null || fail "Install minisign to verify Orbist."
    fetch "$1.minisig" "$2.minisig" || fail "Verification failed: signature unavailable"
    minisign -Vm "$2" -P "$ORBIST_UPDATE_KEY" || fail "Verification failed: Signature verification failed"
}
guidance="Foundation has no published binary yet. Run git clone https://github.com/orbister/orbist.git then cd orbist && cargo build --workspace to build the Rust libraries."
if command -v python3 >/dev/null; then
    python=true
    fetch "$manifest" "$work/manifest" || fail "Manifest unavailable for the $channel channel. If no stable release exists yet, choose nightly. $guidance"
    verify_signature "$manifest" "$work/manifest"
    python3 - "$work/manifest" "$channel" "$version" "$os" "$arch" "$headless" > "$work/artifact" <<'PY' || fail "$guidance"
import json, re, sys

path, channel, version, system, arch, headless = sys.argv[1:]
kind = "headless" if headless == "true" else "desktop"
with open(path, encoding="utf-8") as source:
    data = json.load(source)
pattern = r"v[0-9]+\.[0-9]+\.[0-9]+"
if channel == "nightly" and data.get("channel") in ("nightly", "alpha"):
    pattern += r"(-nightly\.[0-9]{8}\.[0-9]+|-alpha\.[0-9]+)"
elif data.get("channel") != "stable":
    sys.exit("Unexpected manifest schema, channel or version")
if (type(data.get("schemaVersion")) is not int or data["schemaVersion"] != 1
        or not re.fullmatch(pattern, data.get("version", ""))
        or version and data["version"] != version or not isinstance(data.get("artifacts"), list)):
    sys.exit("Unexpected manifest schema, channel or version")
matches = [item for item in data["artifacts"] if item.get("os") == system
           and item.get("arch") == arch and item.get("kind", "desktop") == kind]
if len(matches) != 1:
    sys.exit("Expected exactly one matching artifact for " + kind)
artifact = matches[0]
if not re.fullmatch(r"[0-9a-fA-F]{64}", artifact.get("sha256", "")) or not re.fullmatch(r"[^\x00-\x1f\x7f]+", artifact.get("url", "")):
    sys.exit("Invalid SHA256 or URL")
print(artifact["sha256"].lower())
print(artifact["url"])
PY
else
    python=false
    command -v awk >/dev/null || fail "Install awk to read the manifest."
    command -v tar >/dev/null || fail "Install tar to extract Orbist."
    command -v sha256sum >/dev/null || command -v shasum >/dev/null ||
        fail "Install sha256sum or shasum to verify Orbist."
    case $manifest in
        *.json) fetch "${manifest%.json}.txt" "$work/manifest" || need_python ;;
        *) need_python ;;
    esac
    verify_signature "${manifest%.json}.txt" "$work/manifest"
    kind=desktop
    if "$headless"; then kind=headless; fi
    local_url=false
    case $manifest in file://*) local_url=true ;; esac
    export LC_ALL=C
    tr '\000' '\r' < "$work/manifest" > "$work/text"
    awk -v channel="$channel" -v pin="$version" -v os="$os" -v arch="$arch" \
        -v kind="$kind" -v local_url="$local_url" -v lines="$(wc -l < "$work/text")" '
        function reject(message) { failed = 1; print message; exit 1 }
        BEGIN { schema = "Unexpected manifest schema, channel or version" }
        /[^ -~]|^ |  | $/ { reject(schema) }
        NR == 1 {
            if (NF != 4 || $1 != "orbist-manifest" || $2 !~ /^1$/ ||
                (pin != "" && $4 != pin)) reject(schema)
            split($4, parts, /\./)
            if ($3 == "stable") {
                if ($4 !~ /^v[0-9]+\.[0-9]+\.[0-9]+$/) reject(schema)
            } else if (channel != "nightly" || $3 !~ /^(nightly|alpha)$/ ||
                       $4 !~ /^v[0-9]+\.[0-9]+\.[0-9]+(-nightly\.[0-9]+\.[0-9]+|-alpha\.[0-9]+)$/ ||
                       ($4 ~ /-nightly/ && length(parts[4]) != 8)) reject(schema)
            next
        }
        {
            if (NF != 5 || $1 !~ /^(linux|macos|windows)$/ || $2 !~ /^(x86_64|arm64)$/ ||
                $3 !~ /^(desktop|headless)$/) reject(schema)
            if (length($4) != 64 || $4 ~ /[^0-9a-fA-F]/ ||
                (index($5, "https://") != 1 && !(local_url == "true" && index($5, "file://") == 1)))
                reject("Invalid SHA256 or URL")
            if ($1 == os && $2 == arch && $3 == kind) {
                matches++
                sha = tolower($4)
                url = $5
            }
        }
        END {
            if (failed) exit 1
            if (!NR || NR != lines) reject(schema)
            if (matches != 1) reject("Expected exactly one matching artifact for " kind)
            print sha
            print url
        }
    ' "$work/text" > "$work/artifact" || fail "$(cat "$work/artifact")"
fi
{
    read -r expected
    IFS= read -r url
} < "$work/artifact"
printf 'Downloading %s\n' "$url"
fetch "$url" "$work/archive" progress || fail "Artifact unavailable. $guidance"
echo 'Verifying SHA256'
if command -v sha256sum >/dev/null; then
    digest=$(sha256sum < "$work/archive")
else
    digest=$(shasum -a 256 < "$work/archive")
fi
[ "${digest%% *}" = "$expected" ] || fail "Verification failed: SHA256 mismatch. Refusing to extract."

verify_signature "$url" "$work/archive"

binary=$work/orbist
if "$python"; then
    # Stream only the executable. Never unpack archive paths or links.
    python3 - "$work/archive" > "$work/orbist" <<'PY'
import shutil, sys, tarfile, zipfile

path = sys.argv[1]
if zipfile.is_zipfile(path):
    with zipfile.ZipFile(path) as archive:
        if len(archive.infolist()) != 1:
            sys.exit("Expected a single archive entry")
        entry = archive.infolist()[0]
        if entry.filename != "orbist" or (entry.external_attr >> 16) & 0o170000 not in (0, 0o100000):
            sys.exit("Expected a regular orbist file")
        shutil.copyfileobj(archive.open(entry), sys.stdout.buffer)
else:
    with tarfile.open(path, "r:gz") as archive:
        entry = archive.next()
        if entry is None or archive.next() is not None:
            sys.exit("Expected a single archive entry")
        if entry.name != "orbist" or not entry.isfile():
            sys.exit("Expected a regular orbist file")
        shutil.copyfileobj(archive.extractfile(entry), sys.stdout.buffer)
PY
else
    unset TAR_OPTIONS
    if ! tar -tzf "$work/archive" > "$work/list" 2> "$work/warnings" ||
        [ -s "$work/warnings" ] || [ "$(wc -l < "$work/list")" -ne 1 ]; then
        fail "Expected a single archive entry"
    fi
    if [ "$(cat "$work/list")" != orbist ] || ! tar -tvzf "$work/archive" > "$work/list" ||
        ! awk '/^-/ && !/ -> / { regular = 1 } END { exit !(NR == 1 && regular) }' "$work/list"; then
        fail "Expected a regular orbist file"
    fi
    mkdir -m 700 "$work/x"
    tar -xzf "$work/archive" -C "$work/x" orbist || fail "Expected a regular orbist file"
    binary=$work/x/orbist
    if [ ! -f "$binary" ] || [ -L "$binary" ]; then fail "Expected a regular orbist file"; fi
fi
[ -s "$binary" ] || fail "Empty executable"
mkdir -p "$prefix/bin"
[ ! -d "$target" ] || fail "Destination is a directory"
stage=$(mktemp "$prefix/bin/.orbist.XXXXXX")
cat "$binary" > "$stage"
chmod 755 "$stage"
mv -f "$stage" "$target"
bytes=$(wc -c < "$target")
tenths=$(( (bytes * 10 + 524288) / 1048576 ))
printf 'Installed %s (%s.%s MB)\n' "$target" "$(( tenths / 10 ))" "$(( tenths % 10 ))"
printf 'Add %s to PATH to run orbist from your shell.\n' "$prefix/bin"
if [ -n "$enroll_home" ]; then
    enroll_out=$work/enroll.out
    if ! "$target" --headless enroll --home "$enroll_home" "--pin=$pin" > "$enroll_out"; then
        cat "$enroll_out"
        fail "Verification failed: enrollment failed"
    fi
    cat "$enroll_out"
    if grep -Eq '"status"[[:space:]]*:[[:space:]]*"pending"' "$enroll_out"; then
        echo 'Pending approval: enrollment request submitted; approve this device on the home computer.'
    fi
fi
if [ -n "$trusted_home" ]; then
    set -- --headless config apply --repo "$trusted_home" --trust --inherit
    if [ -n "$profile" ]; then
        set -- "$@" --profile "$profile"
    fi
    if "$install_tools"; then
        set -- "$@" --install-tools
        "$target" "$@"
    else
        apply_err=$work/apply.err
        if "$target" "$@" 2> "$apply_err"; then
            cat "$apply_err" >&2
            printf 'Pending approval: dependencies declined; Orbist remains installed. Run %s --headless config apply --repo %s --trust --inherit%s --install-tools to provision approved dependencies.\n' \
                "$target" "$trusted_home" "${profile:+ --profile $profile}"
        else
            cat "$apply_err" >&2
            if grep -Eq 'required coding tools|--install-tools' "$apply_err"; then
                printf 'Pending approval: dependencies declined; Orbist remains installed. Run %s --headless config apply --repo %s --trust --inherit%s --install-tools to provision approved dependencies.\n' \
                    "$target" "$trusted_home" "${profile:+ --profile $profile}"
            else
                fail "Orbist home setup failed"
            fi
        fi
    fi
fi
if [ -z "$enroll_home" ]; then
    headless_help
fi
