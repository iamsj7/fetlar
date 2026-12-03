#!/usr/bin/env bash
# Regenerate THIRD-PARTY-NOTICES.txt: the licence of every crate the fetlar binary can
# link on any release platform, with the full licence text taken from the crate sources.
# Needs cargo-about (CI pins the version in .github/workflows/ci.yml, job `notices`):
#   cargo install --locked --features cli cargo-about
set -euo pipefail
cd "$(dirname "$0")/.."
# Download the locked crates, then read licence texts from their sources only (--frozen:
# no network lookups), so the output depends on Cargo.lock alone.
cargo fetch --locked
cargo about generate --manifest-path cli/Cargo.toml --config about.toml --fail --frozen \
    --output-file THIRD-PARTY-NOTICES.txt about.hbs

