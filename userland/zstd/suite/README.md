# Zstandard cases

This describes the suites of zstd, unzstd, zstdcat, and zstdmt. The GNU rows come from
`bcapture --linux` with the image and zstd package in `golden/ORACLE`; the first and
the last also need `--cross-decode zstd`. The `help` and `version` rows hold our own
text.

The interface follows
[zstd(1)](https://manpages.debian.org/trixie/zstd/zstd.1.en.html), and the frames
[RFC 8878](https://www.rfc-editor.org/rfc/rfc8878). Encoders may choose different
bytes for the same input. Rows with `cross_decode` therefore record our own frame
after the reference has restored it, and rows that list a compressed file in `tree`
use inputs so small that both encoders write the same bytes.

The dictionary and the frames made with it (`dictionary.json`) come from the
reference in the same image. The other fixture frames hold raw blocks.

zstd writes many diagnostics without the `zstd: ` prefix, and starts others with
`zstd: ` for every name it is called by. The goldens keep both forms.

`remove-after-failure` here, and `checksum` in unzstd's suite, prove that `--rm`
leaves an input whole when its conversion fails.

`tests/command.rs` and the tests of `bu-zstd` hold what a capture cannot: help behind
a bad option, listings that name the version, patches of large files, holes in
restored files, and every compression level.

We leave out dictionary training (`--train` and its companions, `--maxdict`, and
`--dictID`), the benchmark (`-b`, `-e`, `-i`, and `-S`), and `--trace`. The
reference's build rejects `--mmap` and `--no-mmap`.
