<!-- Visiting? Fork away, but it's hard to imagine accepting code contributions here. A bug report, in any format, would be loved instead: https://github.com/ryanbreen/wonderland/issues/new. This template is for the repository's own pull requests. -->

## What this changes

<!-- The commands or crates it touches, and what a user sees differently. -->

## How it was checked

<!-- The suite cases added or changed, and the output of `python3 scripts/check.py`. -->

## Clean-room attestation

- [ ] I did not read the source of any program that Wonderland stands in for.
- [ ] I followed the rest of the clean-room rule that CLEAN-ROOM.md describes: I did not read, fetch, quote, copy, or adapt implementation source from another operating system, a copyleft emulator, or another C library (such as Linux, BSD, illumos, QEMU, glibc, musl, newlib, or bionic), including mirrors, vendored copies, and source excerpts in secondary material.
- [ ] I treated BusyBox and the original programs as black boxes, and worked from the sources the rule allows.
- [ ] This change adds no third-party crate to any command.
- [ ] Each commit carries a `Signed-off-by:` line (Developer Certificate of Origin 1.1).
- [ ] If this touches `bu-sys` or code behind `cfg(target_os = "breenix")`, it carries the Breenix build check that CONTRIBUTING.md describes.
