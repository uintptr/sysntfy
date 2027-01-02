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
# ~/.local/bin, or to another directory:
#
#   curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh |
#       sudo sh -s -- ntfy --location /usr/local/bin
#
# Without sudo, this only uses it to write to that directory, and only if it has to.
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
    parts='sysntfy ntfy'
    bin=$HOME/.local/bin
    while [ $# -gt 0 ]; do
        case $1 in
            ntfy) parts=ntfy ;;
            --location)
                bin=${2:-}
                [ -n "$bin" ] || fail "--location needs a directory"
                shift
                ;;
            *) fail "there is no \"$1\", only \"ntfy\" and \"--location <directory>\"" ;;
        esac
        shift
    done
    system=$(uname -s)
    case $system-$(uname -m) in
        Darwin-*) archive=sysntfy-macos.tar.gz ;;
        Linux-x86_64) archive=sysntfy-linux-x86_64.tar.gz ;;
        Linux-aarch64 | Linux-arm64) archive=sysntfy-linux-arm64.tar.gz ;;
        *) fail "there is no download for $system on $(uname -m)" ;;
    esac
    if [ "$system" = Darwin ] && [ "$parts" != ntfy ]; then
        [ "$(id -u)" -ne 0 ] || fail "the app would belong to root, so run this without sudo"
        macos=$(sw_vers -productVersion)
        [ "${macos%%.*}" -ge 14 ] || fail "the app needs macOS 14 or newer, not $macos"
        directory=${SYSNTFY_INSTALL_DIR:-/Applications}
        mkdir -p "$directory"
        [ -w "$directory" ] || fail "you cannot write to $directory, so set SYSNTFY_INSTALL_DIR"
    fi
    sudo=
    if ! mkdir -p "$bin" 2>/dev/null || [ ! -w "$bin" ]; then
        echo "Only an administrator can write to $bin"
        sudo=sudo
        sudo mkdir -p "$bin" || fail "could not write to $bin"
    fi
    bin=$(cd "$bin" && pwd)
    is_ours "$bin/ntfy" || fail "$bin/ntfy is another program, so choose a directory with --location"

    # GitHub redirects this address to the one of the latest release, which ends in its tag.
    latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$releases/latest") ||
        fail "could not reach $releases"
    tag=${latest##*/}
    case $tag in
        v*) ;;
        *) fail "nothing has been released yet" ;;
    esac

    temporary=$(mktemp -d)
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
            # The rename replaces a program in one step, even while it is running. $sudo is not quoted,
            # because it can be empty.
            $sudo install -m 755 "$temporary/$part" "$bin/.$part.new"
            $sudo mv -f "$bin/.$part.new" "$bin/$part"
            echo "Installed $part ${tag#v} in $bin"
        fi
    done

    if [ "$system-$parts" = 'Linux-sysntfy ntfy' ]; then
        echo "If an older sysntfy is running, quit it from its settings and start it again."
    fi
    # With sudo, the PATH and the home directory can be the ones of root.
    [ -z "${SUDO_USER:-}" ] || return 0
    found=$(command -v ntfy || true)
    case $found in
        "$bin/ntfy") ;;
        '') echo "Add $bin to your PATH to start it by name." ;;
        *) echo "Your PATH has another ntfy first: $found" ;;
    esac
    if [ "$system" = Darwin ]; then
        settings="$HOME/Library/Application Support/sysntfy"
    else
        settings=${XDG_CONFIG_HOME:-$HOME/.config}/sysntfy
    fi
    # Without its own settings, ntfy uses the server of the app, which had config.toml before.
    [ -e "$settings/cli.toml" ] || [ -e "$settings/config.json" ] || [ -e "$settings/config.toml" ] ||
        echo "Tell ntfy about your server: put server = \"https://...\" in $settings/cli.toml"
}

main "$@"
