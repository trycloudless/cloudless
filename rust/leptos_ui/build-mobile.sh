#!/bin/bash
# Build the phone frontend into leptos_ui/dist-mobile: the phone stylesheet,
# then the leptos_ui `mobile` build from index.mobile.html.
#
# Used by launch-android.sh, launch-ios.sh, launch-desktop.sh --mobile-preview
# and the beforeBuildCommand in tauri.android.conf.json / tauri.ios.conf.json.
# The desktop build (index.html -> dist) is untouched.
#
# Usage: sh build-mobile.sh [--release]
set -e

cd "$( dirname "${BASH_SOURCE[0]}" )"

TRUNK_ARGS=()
if [[ "$1" == "--release" ]]; then
    TRUNK_ARGS+=(--release)
fi

if [ ! -x node_modules/.bin/tailwindcss ]; then
    npm install --prefer-offline
fi
npx tailwindcss -c ./tailwind.mobile.config.js -i ./input-mobile.css -o ./output-mobile.css --minify
trunk build index.mobile.html --dist dist-mobile "${TRUNK_ARGS[@]}"
