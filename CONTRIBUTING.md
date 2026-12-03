# Contributing to Fetlar

Thank you for helping. Bug reports with a sample file are the most useful contribution of all.

## Reporting a bug

Open an issue with:

- what you ran (`fetlar --version`, the command, your system);
- what you got and what you expected;
- the file, or a small file that shows the same problem. Remove anything private first. If you
  cannot share it, describe how it was made (which program and version, which features).

Security problems (a crash, hang or memory blow-up on a crafted file, a way around a safety check)
go to [SECURITY.md](SECURITY.md), never to a public issue.

## Before you write code

For anything bigger than a small fix, open an issue first and say what you plan. It saves you from
building something that does not fit.

## Making a change

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check            # only when you change dependencies
scripts/third-party-notices.sh   # likewise, then commit THIRD-PARTY-NOTICES.txt
```

- Add a test for every fix and feature. Reader changes usually need a fixture under
  `crates/fetlar/tests/fixtures/` with its expected `.md`, `.txt` and `.json` output.
- Keep Arabic and right-to-left text correct: never reorder it, and test with Arabic content.
- New dependencies must be permissive (see `deny.toml`) and worth their size.
- Add a line to `CHANGELOG.md` under the next version.

## Sign your commits (DCO)

Fetlar uses the [Developer Certificate of Origin](https://developercertificate.org/). Each commit
must end with a `Signed-off-by` line, which `git commit -s` adds for you:

```
Signed-off-by: Your Name <you@example.com>
```

By signing off you confirm that you wrote the change, or have the right to submit it, under
Fetlar's licence (Apache-2.0). Contributions are accepted under that licence (inbound = outbound).

## Code of conduct

Be kind and assume good intent. See [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
