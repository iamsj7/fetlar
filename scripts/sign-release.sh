#!/usr/bin/env bash
# Sign a release folder: writes SHA256SUMS.sig next to SHA256SUMS (a minisign signature, legacy "Ed" format).
#   scripts/sign-release.sh /path/to/dl/0.5.3
# The secret key stays outside the repositories (default ~/.config/fetlar-release/fetlar-release.key;
# override with FETLAR_SIGN_KEY). `fetlar update` refuses any download whose SHA256SUMS is not signed with it.
# Upload SHA256SUMS.sig together with SHA256SUMS and the archives.
set -euo pipefail
dir="${1:?usage: sign-release.sh <release folder containing SHA256SUMS>}"
key="${FETLAR_SIGN_KEY:-$HOME/.config/fetlar-release/fetlar-release.key}"
pub="RWRxNSKFydwfQgglI2+/8tk7KUu9AAOHy8ZKHOtiqZEuTW90hL4R1blO"
command -v minisign >/dev/null || { echo "sign-release: minisign is not installed (brew install minisign)" >&2; exit 1; }
[ -f "$dir/SHA256SUMS" ] || { echo "sign-release: $dir/SHA256SUMS not found" >&2; exit 1; }
[ -f "$key" ] || { echo "sign-release: secret key $key not found" >&2; exit 1; }
version="$(basename "$dir")"
# The folder is named after the version; the signature's trusted comment "fetlar <version>" is what
# `fetlar update` checks, so a signature for one release cannot be replayed as another.
printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "sign-release: the folder name \"$version\" is not a version like 0.5.3" >&2; exit 1; }
minisign -S -l -s "$key" -x "$dir/SHA256SUMS.sig" -m "$dir/SHA256SUMS" -t "fetlar $version"
minisign -Vm "$dir/SHA256SUMS" -x "$dir/SHA256SUMS.sig" -P "$pub" >/dev/null
echo "signed $dir/SHA256SUMS (verified against the embedded public key)"
