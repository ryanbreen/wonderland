# xzgrep cases

The daily options are `-i -n -c -l -v -q`. See
[xzgrep(1)](https://manpages.debian.org/trixie/xz-utils/xzgrep.1.en.html).

The reference is XZ Utils 5.8.1 in the pinned Debian image. The cases run our
grep.

Diagnostics about an input keep the reference's bytes, which begin with `xz:`
because xz writes them there. A refused option is named as `Option not
supported`, with a capital letter.

The reference's messages for a missing pattern and a missing option value hold
line numbers of its shell, so the host tests (`cargo test -p xzgrep`) cover
them. The tests also cover a `GREP` of several words, which starts no shell,
and an `.lz4` file with a stand-in for lz4, which the image lacks.

`--context` takes a detached value here, and `--label` replaces the file's
name. The reference handles neither. An option that grep does not know is
reported by this command, not by grep.
