#!/bin/bash
# Extract lib/arm64-v8a/libroblox.so from an APK or split APK.
set -eu
APK="${1:?usage: $0 <apk-or-split.apk> [output]}"
OUT="${2:-libroblox.so}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
# If the input is an APK set, extract the arm64 split first.
if unzip -l "$1" 2>/dev/null | grep -q 'split_config.arm64_v8a.apk'; then
    unzip -p "$1" split_config.arm64_v8a.apk > "$TMP/split.apk"
    APK="$TMP/split.apk"
fi
unzip -p "$APK" lib/arm64-v8a/libroblox.so > "$OUT"
echo "wrote $OUT"
