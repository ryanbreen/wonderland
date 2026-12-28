# ZIP inputs

Format fields follow [PKWARE APPNOTE 6.3.10](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT),
sections 4.3 through 4.6, and 5.8. The command interface follows
[unzip(1)](https://manpages.debian.org/trixie/unzip/unzip.1.en.html), and what it does in each
case comes from runs of the program.

The `gnu` rows and their tree records come from `bcapture --linux` with the
image and unzip package in `golden/ORACLE`. The same image supplied the
input streams of four fixtures through separate captures of zip 3.0-15+deb13u1 and
xz-utils 5.8.1-1+deb13u2. Their payload is the ten bytes
`427265656e697800ff0a` repeated 64 times. Files have mode 0751 and
mtime 946684800. The directory has mode 0755.

| Fixture | Command producing the archive bytes |
| --- | --- |
| mixed | `zip -q - src/ src/text café` with the payload in src/text and 00 fe in café |
| stored | `zip -q -0 - src/text` |
| bzip | `zip -q -Z bzip2 - src/text` |
| zip64 | `zip -q - -` with the payload on stdin |

The pipe captures exercise data descriptors. The last uses Zip64 local
sizes with a conventional end record. Times taken from the capture
environment are outside the assertions.

The other archives are built field by field from APPNOTE, since no program writes
most of what they test:

| Fixture | What is in the archive |
| --- | --- |
| tree, present | files and directories, and beside them older and newer files that are in the way |
| text-members | members marked as text or not, with MS-DOS, Unix, and Macintosh line ends |
| deflate64, deflate64-damaged | what `7z a -tzip -mm=Deflate64` made of a file with matches from over 48 KiB away and over 258 bytes long, and the same with one bit changed |
| dos-names, dos-names-kept | names and comments in code page 850 from MS-DOS, OS/2, and Windows NT 5.0, and names that stay as they are |
| locked-ask, locked-dos, locked-empty | members with two passwords, with one in code page 850, and with an empty one |
| held | members for a directory where nothing can be made |
| split, split-missing, split-last | an archive in three volumes of 400 bytes, whole, without the second one, and with the last one alone |
| aes, aes-128, aes-changed | what 7z (AE-2, 256 bits) and bsdtar (AE-1, 128 bits) wrote, and the first with one bit changed in an authentication code |
| shrunk, imploded | members packed as in PKZIP 1, by an encoder written from sections 5.1 and 5.3 of APPNOTE: codes of 9 to 13 bits with a partial clearing, and both windows with two and with three trees |
| old-damaged | a tree and a code of such members, changed, and a good member |
| damaged, unsupported, locked | bad data, checksums, methods, and passwords, each before a good member |
| methods | every method number and its flags |
| links, linked-folders | links to anywhere, and members below folders that are links there already |
| pages | a directory with mode 0700, a link into it, and files for a second screenful |
| systems, cases, set-id | permissions, owners, and names as other systems write them |
| names, outside, unicode | control characters, versions, parent directories, absolute paths, and Unicode names |
| comments, front, short-directory, void, several | comments, bytes in front of the archive, a cut directory, no archive, and two archives |

The `manual` rows cover behavior the reference cannot supply. In `set-id`, the archive names
an owner that the user is not, and the set-ID bits stay away, where the reference gives them to
whoever unpacks. Method 95
wraps the output of `xz -c`. Method 14 uses `xz --format=lzma -c`,
replacing the standalone size with APPNOTE's version and property length
and setting the end-marker bit. Both must recover the stored golden.
`encrypted` and `method` set the method or encryption bit in both headers.
These and the seeded cases read the archive from standard input, which the reference can not.
The seeded cases mutate a stored member on stdin. The flip seed selects
payload bytes, and the length mutation changes the local unpacked size, which is
a warning, since the one in the directory counts.
The native case selects and extracts the two-byte name 61 ff verbatim.
The pinned unzip returned success but left that byte path missing.
The `aes` and `split` rows go further than the reference, which opens neither. Those that ask for a password
ran in the pinned image on a terminal, and the reference shows the same lines there. `dos-names-kept` has names
that the reference makes unreadable.
The `cve-` rows among them are the ones where ours is stricter on purpose, as the limits of
[unzip(1)](../../../docs/commands/unzip.md) say. So is `pager-quits`, where q at the prompt of -M comes before the links are made. The `option-` and `help` rows have our own words,
because the reference answers with its usage text.

Run the independent Zip64, descriptor, and hostile extraction checks
with `python3 userland/crates/bu-archive/zip_host.py PATH_TO_BUILT_UNZIP`.
