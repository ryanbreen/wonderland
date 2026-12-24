# file fixtures

Capture with `bcapture --linux userland/file/suite`, with the image ID in
`golden/ORACLE`. The reference is file 1:5.46-5. The sample files were built
from the specifications in [docs/file-formats.md](../../../docs/file-formats.md),
and not taken from another project's tests.

Run the reference with `-l`, `-c`, `-C`, or `-d` only together with `-m` and a
pattern file of our own. Without `-m`, those options print its database of
patterns, which our code must not be based on. The pattern files here were
written for these tests from magic(5).

## Where ours differs

These rows are manual:

- `own-answers`. The reference names only some paths of an interpreter. It calls
  `#!/usr/bin/sh` and `#!/usr/bin/env sh` "a /usr/bin/sh script" and "a sh script".
  Ours goes by the interpreter's own name in any directory, also after `env -S`.
  Ours shows the stored name of a gzip file that also has an extra field. HTML,
  JSON, and C source are text, and UTF-32 text, Java classes, and old Zstandard
  streams are data, because they are not among our formats.
- `list-formats` and `compile-none`. Our formats are code and not patterns, so `-l`
  without `-m` names them, and there is nothing for `-C` to compile.
- `compile` and `compiled-elsewhere`. Our compiled file is the text of the patterns
  without comments. We do not read or write the reference's database.
- `compile-over-source` and `compile-same-name`. The reference writes over a pattern
  file that has the name of its result, and lets the last of two results with one name
  win. Ours refuses both before it writes anything.
- `magic-file-bad-option`. As in the reference, `-m` still counts for a list that comes
  before a wrong option or `--version`. The message is ours.
- `checking-printout-messages`. The reference prints control characters in a message
  as they are, leaves out `&` before a relative offset and `-` before one from the end,
  and in some cases says `*unknown*` in place of the file name.
- `debug`. `-d` prints a trace of our own.
- `magic-file-wrong` and `magic-file-missing`. The warnings are in our words. The same
  lines are refused.
- `exclude-unknown`, `no-operand`, `bad-option`, and `ambiguous`. The reference
  prints its usage.
- `files-from-bad-option`. As in the reference, lists that come before a wrong option
  are answered. The message is ours.
- `unreadable`. bcapture cannot copy a file without read permission. The
  expected lines match a separate run of the reference.

Other differences have no row:

- `NAME.mgc` is only read if there is no `NAME`. The reference prefers it.
- In patterns, `qwdate` is always UTC. After a line that counts from the end, relative
  offsets count from the true place of the match, and offsets from the start still count
  from the start. After a `!` that holds because the file is too short, `default` does
  not hold. With `-P bytes`, `offset` never shows more than that limit for an 8-bit
  text. Two patterns with one name in a file get no warning, and as in the reference the
  first counts. `octal` shows the value of a number with a
  leading 0, where the reference shows 0. We also take byte orders before `guid`. The
  type `der` is refused, and `beid3` and `leid3` work, where the reference warns
  about all three.
- With `-k -i` and patterns, the reference can print an empty first answer.

- Formats outside the list are text or data. A document in a ZIP file, such as
  an EPUB file, is a ZIP file. Less common ELF machines are `*unknown arch*`.
- MIPS, SPARC, and m68k files have no architecture level. Exif data has no
  details.
- A truncated header gives no answer for its format. The reference prints the
  missing fields as zeros.
- The PDF header has to start the file. The page count comes from the root of
  the page tree, where the reference takes the first count.
- The fields of a cpio header need valid digits.
- A ZIP file that has only local headers is still a ZIP file. The reference can
  call it data.
- With `-e tar`, the reference adds fields of the first member.
- The word in `BuildID[...]` follows from the length alone, as in the reference. A
  linker can be given any bytes, so 8 of them are called `xxHash` by convention.
- `-k` puts the same words in the first answer as without it. The reference
  drops the kind of text from a script's first answer.
- `--extension` lists `gz/tgz` for gzip, where the reference adds names of other
  formats. It lists `zip` for ZIP files, which the reference does not. Directories
  and pipes give `???`.
- With `-z`, the messages for damaged data are our own. For Zstandard the
  reference shows a few bytes of what `zstd` prints, and which ones changes from run
  to run (`uncompress-zstd-damaged`). The reference calls the outside of a ZIP file
  `data`, where ours names it (`uncompress-refused`).
- lzip, LZMA, and `compress` files are data, also with `-z`. The reference names
  them, and looks inside.
- If the first 64 KiB end inside the first multibyte character, the text is still
  UTF-8.
- `bytes` is 7 MiB by default, as `file --help` says. file(1) says 1 MiB. A
  negative value counts as 0. An ELF file and the size at the end of a gzip file
  are read past the limit, as in the reference, which needs a little more than
  the ELF header to do so.
- `-s` describes a pipe. The reference fails.
- `-f` aligns a long list in parts, each of at most 1 MiB of names, and cuts a
  name after 8192 bytes.
