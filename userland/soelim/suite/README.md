# soelim cases

The daily option is `-I`. Full coverage adds `-C -r -t -v --help`. See
[soelim(1)](https://manpages.debian.org/trixie/groff-base/soelim.1.en.html).

The cases put files into files: from the folder of the input, from `-I`, from standard input, in
the middle of a line's text, with the names and forms of `.so` that count, and with `-r`, `-t`,
and `-C`.

The reference is groff 1.23.0's. Most are recorded from the reference. These are marked
`manual`: the help text, the usage, the version, and `loop`, since a file that names itself ends
with our own message.

These differ on purpose, and no case records them:

- files may name each other 100 deep, and may have 64 MiB of text in all;
- a folder is an error.
