#!/bin/sh
# Install or update sysntfy from its latest GitHub release:
#
#   curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sh
#
# The program goes to ~/.local/bin, or to $SYSNTFY_INSTALL_DIR if it is set.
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

# Everything runs from this function, called on the last line, so that a download of this script
# that stops halfway does nothing.
main() {
    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64) target=aarch64-apple-darwin ;;
        Darwin-x86_64) target=x86_64-apple-darwin ;;
        Linux-aarch64) target=aarch64-unknown-linux-gnu ;;
        Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
        *) fail "there is no build for $(uname -s) on $(uname -m)" ;;
    esac

    # GitHub redirects this address to the one of the latest release, which ends in its tag.
    latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$releases/latest") ||
        fail "could not reach $releases"
    tag=${latest##*/}
    case $tag in
        v*) ;;
        *) fail "nothing has been released yet" ;;
    esac

    directory=${SYSNTFY_INSTALL_DIR:-$HOME/.local/bin}
    mkdir -p "$directory"
    # Inside the destination, so that the last step is a rename. That replaces the program in one
    # step, even while it is running.
    temporary=$(mktemp -d "$directory/.sysntfy.XXXXXX")
    trap 'rm -rf "$temporary"' EXIT
    trap 'exit 1' HUP INT TERM

    archive=sysntfy-$target.tar.gz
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
    tar -xzf "$temporary/$archive" -C "$temporary" sysntfy
    mv -f "$temporary/sysntfy" "$directory/sysntfy"

    echo "Installed sysntfy ${tag#v} in $directory"
    case ":$PATH:" in
        *":$directory:"*) ;;
        *) echo "Add $directory to your PATH to start it by name." ;;
    esac
    echo "If an older version is running, quit it from its settings and start sysntfy again."
}

main
