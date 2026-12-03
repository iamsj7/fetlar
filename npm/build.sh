#!/usr/bin/env bash
# Builds the npm packages for a release from the signed archives on fetlar.dev:
#   npm/build.sh 0.6.0        -> target/npm/0.6.0/{fetlar,darwin-arm64,...}
# Publish the platform packages first, then `fetlar` (see npm/README.md).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"; root="$(dirname "$here")"
V="${1:?usage: npm/build.sh <version>}"
[[ "$V" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "bad version: $V" >&2; exit 1; }
PUBKEY="RWRxNSKFydwfQgglI2+/8tk7KUu9AAOHy8ZKHOtiqZEuTW90hL4R1blO"
OUT="$root/target/npm/$V"; DL="$OUT/.dl"
rm -rf "$OUT"; mkdir -p "$DL"

curl -fsS "https://fetlar.dev/dl/$V/SHA256SUMS" -o "$DL/SHA256SUMS"
curl -fsS "https://fetlar.dev/dl/$V/SHA256SUMS.sig" -o "$DL/SHA256SUMS.sig"
minisign -Vm "$DL/SHA256SUMS" -x "$DL/SHA256SUMS.sig" -P "$PUBKEY" >/dev/null
grep -q "^trusted comment: fetlar $V$" "$DL/SHA256SUMS.sig" || { echo "signature is not for fetlar $V" >&2; exit 1; }

# npm platform-arch  rust target  archive extension
targets=(
  "darwin arm64 aarch64-apple-darwin tar.gz"
  "darwin x64 x86_64-apple-darwin tar.gz"
  "linux arm64 aarch64-unknown-linux-musl tar.gz"
  "linux x64 x86_64-unknown-linux-musl tar.gz"
  "win32 arm64 aarch64-pc-windows-msvc zip"
  "win32 x64 x86_64-pc-windows-msvc zip"
)
deps=""
for t in "${targets[@]}"; do
  read -r os cpu triple ext <<<"$t"
  a="fetlar-v$V-$triple.$ext"
  curl -fsS "https://fetlar.dev/dl/$V/$a" -o "$DL/$a"
  (cd "$DL" && grep "  $a\$" SHA256SUMS | shasum -a 256 -c - >/dev/null) || { echo "checksum mismatch: $a" >&2; exit 1; }
  x="$DL/x-$triple"; mkdir -p "$x"
  if [[ "$ext" == zip ]]; then unzip -q "$DL/$a" -d "$x"; else tar xzf "$DL/$a" -C "$x"; fi
  src="$x/fetlar-v$V-$triple"
  exe=fetlar; [[ "$os" == win32 ]] && exe=fetlar.exe
  p="$OUT/$os-$cpu"; mkdir -p "$p/bin"
  cp "$src/$exe" "$p/bin/$exe"; chmod 755 "$p/bin/$exe"
  cp "$src/LICENSE" "$src/NOTICE" "$src/THIRD-PARTY-NOTICES.txt" "$p/"
  cat > "$p/package.json" <<JSON
{
  "name": "@fetlar/$os-$cpu",
  "version": "$V",
  "description": "The Fetlar program for $os $cpu. Install the fetlar package instead.",
  "license": "Apache-2.0",
  "homepage": "https://fetlar.dev",
  "repository": { "type": "git", "url": "git+https://github.com/iamsj7/fetlar.git" },
  "os": ["$os"],
  "cpu": ["$cpu"],
  "files": ["bin", "LICENSE", "NOTICE", "THIRD-PARTY-NOTICES.txt"],
  "preferUnplugged": true,
  "publishConfig": { "access": "public" }
}
JSON
  printf '# @fetlar/%s-%s\n\nThe Fetlar %s program for %s on %s. Install [`fetlar`](https://www.npmjs.com/package/fetlar) instead: it picks this package for you.\n' "$os" "$cpu" "$V" "$os" "$cpu" > "$p/README.md"
  deps="$deps    \"@fetlar/$os-$cpu\": \"$V\",\n"
done

m="$OUT/fetlar"; mkdir -p "$m/bin"
cp "$here/fetlar/bin/fetlar.js" "$m/bin/fetlar.js"; chmod 755 "$m/bin/fetlar.js"
cp "$here/fetlar/README.md" "$m/README.md"
cp "$root/LICENSE" "$root/NOTICE" "$m/"
cat > "$m/package.json" <<JSON
{
  "name": "fetlar",
  "version": "$V",
  "description": "Read, write, compare and search Word, Excel and PowerPoint files exactly as their authors see them. CLI and MCP server, offline.",
  "keywords": ["mcp", "mcp-server", "docx", "xlsx", "pptx", "word", "excel", "powerpoint", "office", "markdown", "arabic", "rtl", "cli"],
  "license": "Apache-2.0",
  "author": "Shaik Jaleel",
  "homepage": "https://fetlar.dev",
  "repository": { "type": "git", "url": "git+https://github.com/iamsj7/fetlar.git" },
  "bugs": "https://github.com/iamsj7/fetlar/issues",
  "bin": { "fetlar": "bin/fetlar.js" },
  "files": ["bin", "LICENSE", "NOTICE"],
  "engines": { "node": ">=18" },
  "mcpName": "io.github.iamsj7/fetlar",
  "optionalDependencies": {
$(printf "$deps" | sed '$ s/,$//')
  },
  "publishConfig": { "access": "public" }
}
JSON
rm -rf "$DL"
for d in "$OUT"/*/; do node -e 'JSON.parse(require("fs").readFileSync(process.argv[1]+"package.json","utf8"))' "$d" || { echo "bad package.json in $d" >&2; exit 1; }; done
echo "Built npm packages for fetlar $V in $OUT"
ls "$OUT"
