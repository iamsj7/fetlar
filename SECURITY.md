# Security

Fetlar reads untrusted files, so bugs that crash it, hang it or make it use too much memory on a
crafted file are security bugs.

Please report them privately by email to **security@fetlar.dev**, or through
[GitHub's private vulnerability reporting](https://github.com/iamsj7/fetlar/security/advisories/new),
rather than in a public issue. Include the file, or a description of how to build one.

## What happens next

- We confirm your report within 3 working days.
- Within 10 working days we tell you whether it is a vulnerability and when to expect a fix.
- We fix it in a new release, then publish an advisory that credits you, unless you ask us not to.
  Please keep it private until then, or for 90 days, whichever comes first.

## Supported versions

Security fixes go into the latest release (`fetlar update`). Long-term-support releases are planned
with the enterprise edition.

## Good-faith research

Testing Fetlar on your own computer, with files you are allowed to use, is welcome. We will not take
legal action against research done in good faith that follows this policy. Do not test against
fetlar.dev or anyone else's systems, and do not access or keep other people's data.
