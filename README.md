# Hedgehog TFC - Temp File Cleaner (`HedgehogTFC.exe`) — beta

*Gardeners welcome hedgehogs as free pest control.* Hedgehog TFC empties the temporary files and browser caches of
every account on a Windows 10 or 11 PC, and nothing else: never documents, passwords, cookies, bookmarks or history.
One button, no settings, no installer.

**Beta:** click **Preview** first. It lists what would be removed and deletes nothing; **Start** is offered after that.
Save your work before Start: open programs are closed.

- Home, download and help: **https://www.geekstogo.com/hedgehog/** (questions go to the Geeks to Go forum).
- Releases appear under GitHub Releases, each file's SHA-256 listed with it. None yet: the beta is being tested.
- How it works and what it never touches: [SPEC.md](SPEC.md). How it's tested: [TESTING.md](TESTING.md).
- Report a security problem: [SECURITY.md](SECURITY.md). **Reviewers wanted:** [REVIEW.md](REVIEW.md).
- Inspired by **TFC (Temp File Cleaner) by OldTimer** (2009). Thanks, OldTimer.

## Building
Rust (toolchain pinned in `rust-toolchain.toml`), one dependency (Microsoft's `windows` crate, pinned). Every push is
built and tested on Windows by GitHub Actions (`.github/workflows/build.yml`).

## Licence
MIT. Provided as is, without warranty.

<!-- After SignPath approval: "Free code signing provided by SignPath.io, certificate by SignPath Foundation." -->
