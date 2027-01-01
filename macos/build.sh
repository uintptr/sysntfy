#!/bin/sh
# Build macos/.build/sysntfy.app. Arguments go to `swift build`: for an app that runs on every Mac,
# use `macos/build.sh --arch arm64 --arch x86_64`.
#
# To sign with a certificate, put its name in SYSNTFY_SIGN_IDENTITY, such as "Developer ID
# Application". `security find-identity -v -p codesigning` lists the ones on this Mac. The default,
# `-`, is a signature without a certificate.
set -eu

cd "$(dirname "$0")"
swift build --configuration release --product sysntfy "$@"
products=$(swift build --configuration release --show-bin-path "$@")

app=.build/sysntfy.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$products/sysntfy" "$app/Contents/MacOS/"
cp Info.plist "$app/Contents/"
cp ../assets/ntfy.svg ../assets/ntfy-LICENSE ../assets/emojis-LICENSE "$app/Contents/Resources/"

# All apps have the version in Cargo.toml. Dependencies can have such a line too, so only look in
# that section, which ends at an empty line.
version=$(sed -n '/^\[workspace\.package\]$/,/^$/s/^version = "\(.*\)"$/\1/p' ../Cargo.toml)
commit=$(git describe --always --dirty --exclude '*' || echo unknown)
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace GitCommit -string "$commit" "$app/Contents/Info.plist"

# Arm Macs only start signed programs. By default, the signature needs no developer account.
if [ "${SYSNTFY_SIGN_IDENTITY:--}" = - ]; then
    codesign --force --sign - "$app"
else
    # Apple only notarizes apps with a trusted time in their signature, and the hardened runtime.
    codesign --force --options runtime --timestamp --sign "$SYSNTFY_SIGN_IDENTITY" "$app"
fi
echo "Built $PWD/$app, version $version ($commit)"
