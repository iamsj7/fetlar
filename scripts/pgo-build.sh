#!/usr/bin/env bash
# Build the release fetlar binary with profile-guided optimisation (PGO): build it instrumented, convert the
# committed test fixtures with it to record a profile, then build it again using that profile. About 15-25%
# faster than a plain release build on real-world documents, with identical output.
#
#   scripts/pgo-build.sh [TARGET]     (default: the host; the binary ends up where `cargo build --release
#                                      --target TARGET -p fetlar-cli` puts it)
#
# Needs the llvm-tools component (rustup component add llvm-tools). The training run executes the
# instrumented binary, so TARGET must run on this machine; when any PGO step fails (cross build, no
# profiler runtime for the target, no llvm-profdata) the script says so and makes a plain release build.
set -euo pipefail
cd "$(dirname "$0")/.."

host="$(rustc -vV | sed -n 's/^host: //p')"
target="${1:-$host}"
exe=""
case "$target" in *windows*) exe=".exe" ;; esac
hexe=""
case "$host" in *windows*) hexe=".exe" ;; esac
profdata="$(rustc --print sysroot)/lib/rustlib/$host/bin/llvm-profdata$hexe"

plain() {
    echo "::warning::PGO skipped for $target ($1); building without it"
    cargo build --release --locked --target "$target" -p fetlar-cli
    exit 0
}

dir="$PWD/target/pgo/$target"
rm -rf "$dir" "$dir-batch"
mkdir -p "$dir"
# rustc on Windows wants a Windows path, not Git Bash's /d/a/...
if command -v cygpath >/dev/null 2>&1; then dir="$(cygpath -m "$dir")"; fi
[ -x "$profdata" ] || plain "no llvm-profdata; install the llvm-tools component"

RUSTFLAGS="-Cprofile-generate=$dir" cargo build --release --locked --target "$target" -p fetlar-cli \
    --target-dir target/pgo-gen || plain "instrumented build failed"
bin="target/pgo-gen/$target/release/fetlar$exe"

# Training: every fixture in every output format and the main options, one file at a time and as a batch.
train() {
    local out="$dir-batch"
    for f in crates/fetlar/tests/fixtures/*.docx crates/fetlar/tests/fixtures/*.xlsx \
        crates/fetlar/tests/fixtures/*.pptx; do
        for args in "-t md" "-t text" "-t json" "--normalize llm --md-tables html --images" "-t json --compact"; do
            # shellcheck disable=SC2086 # the options are meant to split
            "$bin" $args "$f" >/dev/null || return 1
        done
    done
    "$bin" crates/fetlar/tests/fixtures -o "$out" >/dev/null || return 1
}
train || plain "the instrumented binary did not run"
"$profdata" merge -o "$dir/fetlar.profdata" "$dir"/*.profraw || plain "llvm-profdata merge failed"

RUSTFLAGS="-Cprofile-use=$dir/fetlar.profdata -Cllvm-args=-pgo-warn-missing-function=false" \
    cargo build --release --locked --target "$target" -p fetlar-cli

# The optimised binary must give exactly the golden markdown and text of the fixtures (the JSON goldens
# are compared as values by the golden test, not as bytes).
final="target/$target/release/fetlar$exe"
for golden in crates/fetlar/tests/fixtures/*.md crates/fetlar/tests/fixtures/*.txt; do
    doc="${golden%.*}"
    case "$golden" in *.md) to=md ;; *) to=text ;; esac
    if ! cmp -s <("$final" -t "$to" "$doc") <(cat "$golden"; echo); then
        echo "::error::PGO build of $target: $doc -t $to differs from $golden"
        exit 1
    fi
done
echo "PGO build for $target done; fixture outputs match"
