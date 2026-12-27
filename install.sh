#!/bin/sh
# Install or update the macOS app from its latest GitHub release, and start it:
#
#   curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sh
#
# The app goes to /Applications, or to $SYSNTFY_INSTALL_DIR if it is set.
set -eu

releases=https://github.com/uintptr/sysntfy/releases
archive=sysntfy-macos.tar.gz

fail() {
    echo "sysntfy: $1" >&2
    exit 1
}

# Without --retry: with it, the curl of macOS reports success even when the download failed.
download() {
    curl -fsSL -o "$2" "$1" || fail "could not download $1"
}

# Everything runs from this function, called on the last line, so that a download of this script
# that stops halfway does nothing.
main() {
    [ "$(uname -s)" = Darwin ] || fail "there is only a download for macOS"
    macos=$(sw_vers -productVersion)
    [ "${macos%%.*}" -ge 14 ] || fail "this needs macOS 14 or newer, not $macos"

    # GitHub redirects this address to the one of the latest release, which ends in its tag.
    latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$releases/latest") ||
        fail "could not reach $releases"
    tag=${latest##*/}
    case $tag in
        v*) ;;
        *) fail "nothing has been released yet" ;;
    esac

    directory=${SYSNTFY_INSTALL_DIR:-/Applications}
    mkdir -p "$directory"
    [ -w "$directory" ] || fail "you cannot write to $directory, so set SYSNTFY_INSTALL_DIR"
    # Inside the destination, so that the last step is only a rename.
    temporary=$(mktemp -d "$directory/.sysntfy.XXXXXX")
    trap 'rm -rf "$temporary"' EXIT
    trap 'exit 1' HUP INT TERM

    download "$releases/download/$tag/$archive" "$temporary/$archive"
    download "$releases/download/$tag/$archive.sha256" "$temporary/$archive.sha256"
    (cd "$temporary" && shasum -a 256 -c "$archive.sha256" >/dev/null) ||
        fail "$archive is damaged, please try again"
    tar -xzf "$temporary/$archive" -C "$temporary"

    # Quit the app wherever it was started from: `open` would only bring a running one to the front.
    running='/sysntfy\.app/Contents/MacOS/sysntfy$'
    pkill -U "$(id -u)" -f "$running" || true
    while pgrep -U "$(id -u)" -f "$running" >/dev/null; do
        sleep 0.1
    done

    app=$directory/sysntfy.app
    rm -rf "$app"
    mv "$temporary/sysntfy.app" "$app"
    open "$app"
    echo "Installed sysntfy ${tag#v} in $app"
}

main
