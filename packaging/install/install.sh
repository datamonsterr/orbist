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
modify_path=ask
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
        --modify-path) modify_path=yes ;;
        --no-modify-path) modify_path=no ;;
        --yes) yes=true ;;
        --help)
            cat <<'EOF'
Usage: install.sh [--channel stable|nightly] [--version vX.Y.Z] [--headless]
                  [--prefix DIR] [--base-url URL] [--dry-run] [--yes] [--help]
                  [--modify-path | --no-modify-path]
                  [--trusted-home REPO] [--profile PROFILE] [--no-install-tools]
                  [--enroll-home ADDRESS --pin FINGERPRINT]
--trusted-home reconciles the selected profile and authorizes coding tool installs
unless --no-install-tools is set or dependencies are declined interactively.
Installs to DIR/bin/orbist (default ~/.local/bin/orbist).
Linux checks desktop libraries before replacement and adds a user menu entry
(except on WSL without a display). Use --headless for servers.
Offers PATH setup for bash, zsh or fish. --modify-path accepts, --no-modify-path
declines. Otherwise --yes or no terminal only prints the command. --dry-run previews changes.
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
prefix=${prefix%/}
manifest=${ORBIST_MANIFEST_URL:-$release/update-manifest.json}
target=$prefix/bin/orbist
printf 'Orbist %s %s/%s headless=%s\nManifest: %s\nInstall to: %s\n' "$channel" "$os" "$arch" "$headless" "$manifest" "$target"
case $target in *'
'*) fail "Newline in installation path" ;; esac
desktop=false
menu=false
if [ "$os" = linux ] && ! "$headless"; then
    desktop=true
    menu=true
    if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] &&
        { [ -n "${WSL_DISTRO_NAME:-}${WSL_INTEROP:-}" ] || grep -qi microsoft /proc/sys/kernel/osrelease 2>/dev/null; }; then
        menu=false
    fi
    share=${XDG_DATA_HOME:-$HOME/.local/share}
    entry=$share/applications/orbist.desktop
    icon=$share/icons/hicolor/scalable/apps/orbist.svg
fi

setup_path() {
    case :$PATH: in *:"$prefix/bin":*|*:"$prefix/bin/":*) return ;; esac
    shell=${SHELL:-/bin/bash}
    quoted=$(printf '%s\n' "$prefix/bin" | sed "s/'/'\\\\''/g")
    line="export PATH='$quoted':\"\$PATH\""
    case ${shell##*/} in
        bash) profile_file=$HOME/.bashrc ;;
        zsh) profile_file=${ZDOTDIR:-$HOME}/.zshrc ;;
        fish)
            profile_file=${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/orbist.fish
            quoted=$(printf '%s\n' "$prefix/bin" | sed "s/\\\\/\\\\\\\\/g; s/'/\\\\'/g")
            line="fish_add_path --path '$quoted'" ;;
        *) profile_file= ;;
    esac
    marker='# >>> orbist PATH >>>'
    if [ -n "$profile_file" ] && [ ! -L "$profile_file" ] &&
        { [ ! -e "$profile_file" ] || [ -f "$profile_file" ]; }; then
        if [ -f "$profile_file" ] &&
            PATH_MARKER=$marker PATH_LINE=$line awk 'prev == ENVIRON["PATH_MARKER"] && $0 == ENVIRON["PATH_LINE"] { found = 1 } { prev = $0 } END { exit !found }' "$profile_file"; then
            echo "Orbist PATH block already in $profile_file"
        elif "$dry"; then
            if [ "$modify_path" = yes ]; then
                echo "Would append a marked PATH block to $profile_file after install confirmation."
            elif "$yes" || [ "$modify_path" = no ]; then
                echo "Would leave $profile_file unchanged."
            else
                echo "Would offer to append a marked PATH block to $profile_file in a terminal."
            fi
        elif [ "$modify_path" = yes ] ||
            { [ "$modify_path" = ask ] && ! "$yes" && ask_confirm "Add $prefix/bin to PATH in $profile_file? [y/N] "; }; then
            mkdir -p "${profile_file%/*}"
            end='# <<< orbist PATH <<<'
            [ -e "$profile_file" ] || end="$end (created)"
            printf '\n%s\n%s\n%s\n' "$marker" "$line" "$end" >> "$profile_file"
            echo "Updated $profile_file for new shells."
        fi
    fi
    printf 'To set PATH in this shell, run:\n%s\n' "$line"
}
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
    if "$desktop"; then
        echo "Would check shared libraries with staged orbist --version before replacing $target."
        if "$menu"; then echo "Would install $entry and $icon and refresh the application menu if available."; fi
    fi
    setup_path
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
        modify_path=no
        setup_path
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

package_hint() {
    hint="Use your package manager."
    if [ "$os" = macos ]; then
        hint="On macOS, run: brew install python"
    else
        release_file=${ORBIST_OS_RELEASE:-/etc/os-release}
        [ -r "$release_file" ] || release_file=/usr/lib/os-release
        if [ -r "$release_file" ]; then
            ids=$(sed -n 's/^ID=//p; s/^ID_LIKE=//p' < "$release_file" | tr "\"'\n\t" ' ')
            case " $ids " in
                *" debian "*|*" ubuntu "*) hint="On Debian or Ubuntu, run: sudo apt-get install -y $1" ;;
                *" fedora "*|*" rhel "*|*" centos "*) hint="On Fedora or RHEL, run: sudo dnf install -y $2" ;;
                *" alpine "*) hint="On Alpine, run: sudo apk add $3" ;;
                *" arch "*) hint="On Arch, run: sudo pacman -S --needed $4" ;;
            esac
        fi
    fi
}
need_python() {
    package_hint python3 python3 python3 python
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
if "$desktop"; then
    if ! diagnostic=$(LC_ALL=C "$stage" --version 2>&1); then
        printf 'Orbist desktop failed to start. Existing installation unchanged.\n%s\n' "$diagnostic" >&2
        case $diagnostic in
            *GLIBC_*"not found"*)
                fail "Desktop needs a newer glibc than this system provides, so Orbist cannot run here. Upgrade to a newer Linux release." ;;
            *"shared libr"*|*"shared object"*|*.so.*|*"not found"*)
                packages='libxcb libxkbcommon libxkbcommon-x11'
                package_hint 'libxcb1 libxkbcommon0 libxkbcommon-x11-0' "$packages" "$packages" "$packages"
                fail "Desktop requires libxcb.so.1, libxkbcommon.so.0 and libxkbcommon-x11.so.0. $hint
On a machine without a screen, rerun the installer with --headless." ;;
        esac
        exit 1
    fi
fi
mv -f "$stage" "$target"
bytes=$(wc -c < "$target")
tenths=$(( (bytes * 10 + 524288) / 1048576 ))
printf 'Installed %s (%s.%s MB)\n' "$target" "$(( tenths / 10 ))" "$(( tenths % 10 ))"
if "$menu"; then
    # Desktop Entry string escaping precedes Exec argument unquoting.
    exec_path=$(printf '%s\n' "$target" | sed 's/\\/\\\\\\\\/g; s/["$`]/\\\\&/g; s/%/%%/g')
    mkdir -p "${entry%/*}" "${icon%/*}"
    if [ ! -e "$icon" ] && [ ! -L "$icon" ]; then
        (set -C; cat > "$icon" <<'SVG'
<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 120 120">
  <defs>
    <radialGradient id="bg" cx="50%" cy="42%" r="70%"><stop offset="0" stop-color="#161c30"/><stop offset="1" stop-color="#05070d"/></radialGradient>
    <radialGradient id="glow" cx="50%" cy="50%" r="50%"><stop offset="0" stop-color="#7fdcff" stop-opacity=".55"/><stop offset="1" stop-color="#7fdcff" stop-opacity="0"/></radialGradient>
  </defs>
  <rect x="2" y="2" width="116" height="116" rx="27" fill="url(#bg)" stroke="#96b4ff" stroke-opacity=".22" stroke-width=".8"/>
  <g transform="translate(12 12) scale(.8)">
    <circle cx="60" cy="60" r="26" fill="url(#glow)"/>
    <g transform="rotate(-20 60 60)"><path d="M10 60 A50 20 0 0 1 110 60" fill="none" stroke="#7fdcff" stroke-opacity=".32" stroke-width="2.2"/></g>
    <circle cx="60" cy="60" r="15" fill="none" stroke="#7fdcff" stroke-opacity=".55" stroke-width="1.6"/>
    <circle cx="60" cy="60" r="8.5" fill="#7fdcff"/>
    <circle cx="60" cy="60" r="3.2" fill="#e9eef8"/>
    <g transform="rotate(-20 60 60)">
      <path d="M10 60 A50 20 0 0 0 110 60" fill="none" stroke="#7fdcff" stroke-width="2.6" stroke-linecap="round"/>
      <circle cx="103.3" cy="70" r="7" fill="#05070d" stroke="#7fdcff" stroke-width="2.4"/>
      <circle cx="103.3" cy="70" r="2.4" fill="#7fdcff"/>
    </g>
  </g>
</svg>
SVG
        ) || echo "Could not write $icon" >&2
    fi
    printf '%s\n' '[Desktop Entry]' Type=Application Name=Orbist "Exec=\"$exec_path\"" Icon=orbist \
        Terminal=false 'Categories=Development;' StartupWMClass=orbist > "$work/entry"
    if [ -f "$entry" ] && [ ! -L "$entry" ] &&
        [ "$(grep -v '^Exec=' "$entry")" = "$(grep -v '^Exec=' "$work/entry")" ]; then
        rm -f "$entry"
    fi
    if [ ! -e "$entry" ] && [ ! -L "$entry" ]; then
        (set -C; cat "$work/entry" > "$entry") || echo "Could not write $entry" >&2
    fi
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database "${entry%/*}" || echo "Could not refresh application menu" >&2
    fi
fi
setup_path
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
