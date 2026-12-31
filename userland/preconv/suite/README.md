# preconv cases

The daily options are `-e -D`. Full coverage adds `-d -r -v -h`. See
[preconv(1)](https://manpages.debian.org/trixie/groff-base/preconv.1.en.html).

The cases give text in many encodings, with a byte-order mark, with a comment that names the
encoding, and with an option that does.

The reference is groff 1.23.0's. Most are recorded from the reference. These are marked
`manual`: the help text, the usage, the version, two messages that are worded in another way,
and `found-without-a-word`, because text without any word about its encoding is UTF-8 when it is
valid as such, else what `-D` says, else Latin-1. The reference goes by the locale.

These differ on purpose, and no case records them:

- bytes that mean nothing in the encoding become one U+FFFD for each sequence;
- a folder is an error.
