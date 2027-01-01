#!/bin/sh
# Install or update sysntfy, and its command line program ntfy, from the latest GitHub release:
#
#   curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sh
#
# To install only ntfy, for example on a server:
#
#   curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sh -s -- ntfy
#
# The app for macOS goes to /Applications, or to $SYSNTFY_INSTALL_DIR if it is set. The programs go to
# ~/.local/bin, or to $SYSNTFY_BIN_DIR.
set -eu

releases=https://github.com/uintptr/sysntfy/releases

fail() {
    echo "sysntfy: $1" >&2
    exit 1
}

# Without --retry: with it, the curl of macOS reports success even when the download failed.
download() {
    curl -fsSL -o "$2" "$1" || fail "could not download $1"
}

# Whether a program can be replaced, because it is not there yet, or is this ntfy and not the
# official one.
is_ours() {
    [ ! -e "$1" ] || "$1" --help 2>/dev/null | grep -q 'ask questions'
}

install_app() {
    app=${SYSNTFY_INSTALL_DIR:-/Applications}/sysntfy.app
    # First next to the old one, which then stays as it is if this fails.
    rm -rf "$app.new"
    mv "$temporary/sysntfy.app" "$app.new"

    # Quit the app wherever it was started from: `open` would only bring a running one to the front.
    running='/sysntfy\.app/Contents/MacOS/sysntfy$'
    pkill -U "$(id -u)" -f "$running" || true
    while pgrep -U "$(id -u)" -f "$running" >/dev/null; do
        sleep 0.1
    done

    rm -rf "$app"
    mv "$app.new" "$app"
    open "$app"
    echo "Installed sysntfy ${tag#v} in $app"
}

# Everything runs from this function, called on the last line, so that a download of this script
# that stops halfway does nothing.
main() {
    case ${1:-} in
        '') parts='sysntfy ntfy' ;;
        ntfy) parts=ntfy ;;
        *) fail "there is no \"$1\", only \"ntfy\"" ;;
    esac
    system=$(uname -s)
    case $system-$(uname -m) in
        Darwin-*) archive=sysntfy-macos.tar.gz ;;
        Linux-x86_64) archive=sysntfy-linux-x86_64.tar.gz ;;
        Linux-aarch64 | Linux-arm64) archive=sysntfy-linux-arm64.tar.gz ;;
        *) fail "there is no download for $system on $(uname -m)" ;;
    esac
    if [ "$system" = Darwin ] && [ "$parts" != ntfy ]; then
        macos=$(sw_vers -productVersion)
        [ "${macos%%.*}" -ge 14 ] || fail "the app needs macOS 14 or newer, not $macos"
        directory=${SYSNTFY_INSTALL_DIR:-/Applications}
        mkdir -p "$directory"
        [ -w "$directory" ] || fail "you cannot write to $directory, so set SYSNTFY_INSTALL_DIR"
    fi
    bin=${SYSNTFY_BIN_DIR:-$HOME/.local/bin}
    mkdir -p "$bin"
    is_ours "$bin/ntfy" || fail "$bin/ntfy is another program, so set SYSNTFY_BIN_DIR"

    # GitHub redirects this address to the one of the latest release, which ends in its tag.
    latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$releases/latest") ||
        fail "could not reach $releases"
    tag=${latest##*/}
    case $tag in
        v*) ;;
        *) fail "nothing has been released yet" ;;
    esac

    # Inside the destination, so that the last step is only a rename. That replaces a program in one
    # step, even while it is running.
    temporary=$(mktemp -d "$bin/.sysntfy.XXXXXX")
    trap 'rm -rf "$temporary"' EXIT
    trap 'exit 1' HUP INT TERM
    download "$releases/download/$tag/$archive" "$temporary/$archive"
    download "$releases/download/$tag/$archive.sha256" "$temporary/$archive.sha256"
    if command -v sha256sum >/dev/null; then
        checksum=sha256sum
    else
        checksum='shasum -a 256'
    fi
    # Not quoted, because it can be a command with arguments.
    (cd "$temporary" && $checksum -c "$archive.sha256" >/dev/null) ||
        fail "$archive is damaged, please try again"
    tar -xzof "$temporary/$archive" -C "$temporary"

    for part in $parts; do
        if [ "$system-$part" = Darwin-sysntfy ]; then
            install_app
        else
            mv -f "$temporary/$part" "$bin/$part"
            echo "Installed $part ${tag#v} in $bin"
        fi
    done

    if [ "$system-$parts" = 'Linux-sysntfy ntfy' ]; then
        echo "If an older sysntfy is running, quit it from its settings and start it again."
    fi
    found=$(command -v ntfy || true)
    case $found in
        "$bin/ntfy") ;;
        '') echo "Add $bin to your PATH to start it by name." ;;
        *) echo "Your PATH has another ntfy first: $found" ;;
    esac
    settings=${XDG_CONFIG_HOME:-$HOME/.config}/ntfy/cli.toml
    [ -e "$settings" ] ||
        echo "Tell ntfy about your server: put server = \"https://...\" in $settings"
}

main "$@"
