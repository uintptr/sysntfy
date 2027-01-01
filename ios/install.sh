#!/bin/sh
# Build the iPhone app, then install and start it on the iPhone that is connected to this Mac.
#
# Local.xcconfig has to say who signs it: `DEVELOPMENT_TEAM = ` and the team ID of a paid Apple
# developer account that Xcode is signed in to.
#
# The first time, this registers the phone, the app and its App Group in that account.
set -eu

cd "$(dirname "$0")"

fail() {
    echo "$1" >&2
    exit 1
}

grep -qs '^DEVELOPMENT_TEAM = .' Local.xcconfig ||
    fail 'ios/Local.xcconfig is missing. It needs a line with your team ID: DEVELOPMENT_TEAM = ...'
xcodebuild -checkFirstLaunchStatus >/dev/null 2>&1 ||
    fail 'Xcode is not ready. Run this first: sudo xcodebuild -runFirstLaunch'
security show-keychain-info 2>/dev/null ||
    fail 'The keychain with the certificate is locked. Use a terminal on the Mac itself.'

devices=$(mktemp)
trap 'rm -f "$devices"' EXIT
xcrun devicectl list devices --json-output "$devices" >/dev/null
# Both tools have their own identifier for the same phone.
phone=$(jq -r '[.result.devices[]
    | select(.hardwareProperties.deviceType == "iPhone")
    | select(.hardwareProperties.reality != "simulated")
    | select(.connectionProperties.tunnelState != "unavailable")][0]
    | select(.)
    | "\(.deviceProperties.developerModeStatus) \(.identifier) \(.hardwareProperties.udid)"' "$devices")
[ -n "$phone" ] || fail 'No iPhone found. Connect it with a cable, unlock it, and trust this Mac.'
[ "${phone%% *}" != disabled ] ||
    fail 'Turn on Developer Mode on the iPhone: Settings > Privacy & Security > Developer Mode.'
phone=${phone#* }

# The version is in the first section of Cargo.toml, as in macos/build.sh.
version=$(sed -n '/^\[package\]$/,/^$/s/^version = "\(.*\)"$/\1/p' ../Cargo.toml)
commit=$(git describe --always --dirty --exclude '*' || echo unknown)
xcodebuild -quiet -project sysntfy.xcodeproj -scheme sysntfy -destination "id=${phone#* }" \
    -derivedDataPath .build -allowProvisioningUpdates -allowProvisioningDeviceRegistration \
    MARKETING_VERSION="$version" GIT_COMMIT="$commit" build

app=.build/Build/Products/Debug-iphoneos/sysntfy.app
xcrun devicectl device install app --device "${phone% *}" "$app"
xcrun devicectl device process launch --device "${phone% *}" --terminate-existing \
    "$(plutil -extract CFBundleIdentifier raw "$app/Info.plist")"
echo "Installed sysntfy $version ($commit)"
