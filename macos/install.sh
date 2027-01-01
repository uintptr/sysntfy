#!/bin/sh
# Build the app, install or update it in /Applications, and start it. Arguments go to build.sh.
#
# If this Mac has a "Developer ID Application" certificate, the app is signed with it and notarized
# by Apple, which other Macs ask for. SYSNTFY_SIGN_IDENTITY can name another certificate. If it is
# `-`, both steps are skipped.
set -eu

cd "$(dirname "$0")"

if [ -z "${SYSNTFY_SIGN_IDENTITY:-}" ]; then
    # Use the identifier of the first one, because a renewed certificate has the same name.
    SYSNTFY_SIGN_IDENTITY=$(security find-identity -v -p codesigning |
        sed -n '/"Developer ID Application: /{s/^ *[0-9]*) \([0-9A-F]*\) .*/\1/p;q;}')
fi
export SYSNTFY_SIGN_IDENTITY="${SYSNTFY_SIGN_IDENTITY:--}"

# Where `notarytool` keeps the login for Apple in the keychain.
profile=sysntfy
if [ "$SYSNTFY_SIGN_IDENTITY" != - ]; then
    # The certificate is in the keychain, which is locked over SSH. This asks for its password.
    security show-keychain-info 2>/dev/null || security unlock-keychain
    # Find out now, and not after the build, if Apple does not accept the login.
    xcrun notarytool history --keychain-profile "$profile" >/dev/null || {
        cat >&2 <<END

Apple cannot notarize the app without a login. To save one in the keychain, run this once:
    xcrun notarytool store-credentials $profile
To install the app without signing and notarizing it:
    SYSNTFY_SIGN_IDENTITY=- macos/install.sh
END
        exit 1
    }
fi

./build.sh "$@"

if [ "$SYSNTFY_SIGN_IDENTITY" != - ]; then
    echo "Waiting for Apple to notarize the app. This usually takes a few minutes."
    ditto -c -k --keepParent .build/sysntfy.app .build/sysntfy.zip
    xcrun notarytool submit .build/sysntfy.zip --keychain-profile "$profile" --wait
    # Attach the approval, so that Macs can check it offline. This fails if there is none.
    xcrun stapler staple .build/sysntfy.app
fi

app=/Applications/sysntfy.app
# Copy first, so that the installed version stays as it is if this fails.
rm -rf "$app.new"
cp -R .build/sysntfy.app "$app.new"

# Quit the app wherever it was started from: `open` would only bring a running one to the front.
running='/sysntfy\.app/Contents/MacOS/sysntfy$'
pkill -U "$(id -u)" -f "$running" || true
while pgrep -U "$(id -u)" -f "$running" >/dev/null; do
    sleep 0.1
done

rm -rf "$app"
mv "$app.new" "$app"
open "$app"
info() {
    plutil -extract "$1" raw "$app/Contents/Info.plist"
}
echo "Installed sysntfy $(info CFBundleShortVersionString) ($(info GitCommit)) in $app"
