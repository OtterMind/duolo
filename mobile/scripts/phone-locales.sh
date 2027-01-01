#!/bin/sh
# Runs phone-locales.mjs from the builds of both apps: phone-locales.sh <ios|ios-push|android> [folder]. In an Xcode
# build the folder is the product's locales/.
#
# An app started from the Dock (Xcode, Android Studio) doesn't have the shell's PATH, so Node is looked for where it
# usually is. Without it a build on one's own machine gets every text, which works and is only bigger; one in CI stops.
set -e
here=$(cd "$(dirname "$0")" && pwd)
out=${2:-"$TARGET_BUILD_DIR/$UNLOCALIZED_RESOURCES_FOLDER_PATH/locales"}
PATH="$PATH:/opt/homebrew/bin:/usr/local/bin:$HOME/.volta/bin:$HOME/.local/share/fnm/aliases/default/bin"
if command -v node >/dev/null 2>&1; then
  exec node "$here/phone-locales.mjs" "$1" "$out"
fi
if [ -n "$CI" ]; then
  echo "error: Node is needed to pick the app's texts" >&2
  exit 1
fi
echo "warning: Node was not found, so every text is packaged"
rm -rf "$out"
mkdir -p "$out"
cp "$here"/../../locales/*.json "$out/"
