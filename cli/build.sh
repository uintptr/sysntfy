#!/bin/sh
# Build the command line program `ntfy` for this Mac, and for Linux on Intel, AMD and ARM:
# target/cli/ntfy-macos-arm64, ntfy-linux-x86_64 and ntfy-linux-arm64.
#
# The ones for Linux are made in a container, with podman. They are static, which means that they run
# on any distribution.
set -eu

cd "$(dirname "$0")/.."

# Directly, because podman otherwise uses SSH, and then fails if it does not know all kinds of keys in
# ~/.ssh/known_hosts.
socket=$(podman machine inspect --format '{{.ConnectionInfo.PodmanSocket.Path}}')
export CONTAINER_HOST="unix://$socket"
podman info >/dev/null 2>&1 || {
    echo 'podman is not running. Start it with: podman machine start' >&2
    exit 1
}

mkdir -p target/cli target/linux
cargo build --quiet --locked --release --package ntfy-cli
cp target/release/ntfy target/cli/ntfy-macos-arm64

# The container is for ARM, as this Mac, and so needs the C headers of the other kind of computer.
# The volume keeps the downloaded libraries for the next time.
podman run --rm --platform linux/arm64 \
    --volume "$PWD:/source:ro" --volume "$PWD/target/linux:/target" \
    --volume sysntfy-cargo:/usr/local/cargo/registry \
    --env GIT_COMMIT="$(git describe --always --dirty --exclude '*' || echo unknown)" \
    --env CARGO_TARGET_DIR=/target --workdir /source \
    docker.io/library/rust:1-alpine sh -euc '
        apk add --quiet clang linux-headers musl-dev
        apk add --quiet --arch x86_64 --root /x86_64 --initdb --no-scripts \
            --keys-dir /usr/share/apk/keys/x86_64 --repositories-file /etc/apk/repositories \
            linux-headers musl-dev
        rustup --quiet target add x86_64-unknown-linux-musl
        export CC_x86_64_unknown_linux_musl=clang CFLAGS_x86_64_unknown_linux_musl=--sysroot=/x86_64
        export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
        cargo build --quiet --locked --release --package ntfy-cli \
            --target aarch64-unknown-linux-musl --target x86_64-unknown-linux-musl'
cp target/linux/aarch64-unknown-linux-musl/release/ntfy target/cli/ntfy-linux-arm64
cp target/linux/x86_64-unknown-linux-musl/release/ntfy target/cli/ntfy-linux-x86_64

target/cli/ntfy-macos-arm64 --version
ls -lh target/cli
