#!/bin/sh
# Build the app, install or update it in /Applications, and start it. Arguments go to build.sh.
set -eu

cd "$(dirname "$0")"
./build.sh "$@"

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
echo "Installed sysntfy $(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist") in $app"
