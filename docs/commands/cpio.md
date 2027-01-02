<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cpio.1. Do not edit it by hand. -->

# cpio

Copy files into an archive, out of one, or to another directory.

Compared with **GNU cpio 2.15**, the version in Debian 13, in 143 of its [158 test cases](../../userland/cpio/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Modes](#modes) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Put a tree into an archive.

```sh
find src -print0 | cpio -o0 -H newc > src.cpio
```

List what is in it.

```sh
cpio -it < src.cpio
```

Unpack it here, and make the directories that it needs.

```sh
cpio -idm --no-absolute-filenames < src.cpio
```

Copy a tree to another place, without an archive.

```sh
find src -print0 | cpio -p0dm /backup
```

## Usage

```
cpio -o [option...]
cpio {-i|-t} [option...] [pattern...]
cpio -p [option...] directory
```

Copy-out reads one path per line from standard input and writes an archive to standard output. Include directory entries explicitly. Copy-in and listing read the archive on standard input. Optional shell patterns select members by full name. Quote patterns to prevent shell expansion. Copy-pass reads paths as copy-out does and copies the files straight into *directory*. A block count goes to standard error.

## Options

- **`-0`**, **`--null`**\
  Separate input names with NUL bytes. This preserves newlines within names. With `-t` and without `-v`, the names that cpio writes end with one too.

- **`-a`**, **`--reset-access-time`**\
  Put back the access time of each file after reading it.

- **`-A`**, **`--append`**\
  Add members to the end of the archive that `-O` or `-F` names. They take the format the archive already has. An archive with more data after its end, such as a Linux initramfs made of several archives, is refused and left as it was. GNU cpio writes over that data. A damaged member in front of the end marker stays in the archive, with a warning.

- **`-b`**, **`--swap`**\
  Swap both the halfwords of each word and the bytes of each halfword in the data of extracted files.

- **`-B`**\
  Use blocks of 5120 bytes.

- **`-C N`**, **`--io-size=N`**\
  Use blocks of N bytes.

- **`--block-size=N`**\
  Use blocks of N times 512 bytes. Output is padded to a whole block.

- **`-c`**\
  Use the odc format.

- **`-d`**, **`--make-directories`**\
  Create missing parents while unpacking or copying.

- **`-D DIR`**, **`--directory=DIR`**\
  Change to DIR first. The archive's own name is still taken from the starting directory. `-i` with `-d` makes DIR if it is not there.

- **`-E FILE`**, **`--pattern-file=FILE`**\
  Read more patterns from FILE, one per line.

- **`-f`**, **`--nonmatching`**\
  Select the members that match none of the patterns.

- **`-F FILE`**, **`--file=FILE`**\
  Use FILE for archive data.

- **`--force-local`**\
  Take an archive name with a colon as a local file.

- **`-H FORMAT`**, **`--format=FORMAT`**\
  Choose a format. In copy-in, cpio finds the format of the archive by itself, and this option names the one to expect. Capital letters mean the same.

  - **`bin`**\
    The old binary format, which copy-out writes unless told otherwise.

  - **`odc`**\
    The old portable format of POSIX.1.

  - **`newc`**\
    The portable format of System V release 4, which a Linux initramfs has.

  - **`crc`**\
    The same with a sum of each file's bytes, which copy-in checks.

  - **`tar`**\
    The tar format of Unix version 7. It holds only files, directories, and links.

  - **`ustar`**\
    The tar format of POSIX.1. It has the names of owners.

  - **`hpbin`**, **`hpodc`**\
    bin and odc as HP-UX writes them, which differ in how device files are stored.

- **`-I FILE`**\
  Read the archive from FILE.

- **`--ignore-devno`**\
  Store zero as the device number.

- **`--ignore-dirnlink`**\
  Store 2 as the link count of every directory.

- **`-l`**, **`--link`**\
  Link files instead of copying them where the file system allows it.

- **`-L`**, **`--dereference`**\
  Copy the files that symbolic links refer to.

- **`-m`**, **`--preserve-modification-time`**\
  Keep the modification times of the originals.

- **`-M TEXT`**, **`--message=TEXT`**\
  Accept a prompt for the next volume. Wonderland never asks for one.

- **`-n`**, **`--numeric-uid-gid`**\
  Show numbers for owners in a verbose listing.

- **`--no-absolute-filenames`**\
  Take the leading slashes away from names, and everything through the last parent component, in copy-out and copy-in. Without this option, copy-in still removes the slashes, and leaves out a name with a parent component.

- **`--absolute-filenames`**\
  Create files under the exact names in the archive, even outside the current directory. Use it only with an archive you trust. With `-p`, follow symbolic links to directories below the destination.

- **`--no-preserve-owner`**\
  Leave new files with the owner who runs cpio.

- **`-O FILE`**\
  Write the archive to FILE.

- **`--only-verify-crc`**\
  Read the archive and check data sums without creating files.

- **`--quiet`**\
  Omit the block count.

- **`-r`**, **`--rename`**\
  Ask on the terminal for a new name for each member. An empty answer skips the member.

- **`--rename-batch-file=FILE`**\
  Take the new names from FILE, a line for each member that is selected. An empty line, or the end of FILE, skips the member.

- **`-R USER[:GROUP]`**, **`--owner=USER[:GROUP]`**\
  Set the owner. Without the right to do so, extracted files keep the owner that they get, and that is no error. Names and numbers both work, and a dot can stand for the colon. A colon with no group means the login group of USER. Without a colon the group stays as it was. This option conflicts with `--no-preserve-owner`.

- **`--renumber-inodes`**\
  Number the files from zero in the archive.

- **`--reproducible`**, **`--device-independent`**\
  Combine `--ignore-devno`, `--ignore-dirnlink`, and `--renumber-inodes`.

- **`-s`**, **`--swap-bytes`**\
  Swap the bytes of each halfword in extracted files.

- **`-S`**, **`--swap-halfwords`**\
  Swap the halfwords of each word in extracted files.

- **`--sparse`**\
  Leave holes for long runs of zero bytes.

- **`--to-stdout`**\
  Write the data of members to standard output.

- **`-u`**, **`--unconditional`**\
  Replace files even when the destination has the same or a newer timestamp.

- **`-v`**, **`--verbose`**\
  Show copied paths or add file details to a listing.

- **`-V`**, **`--dot`**\
  Print a dot for each file.

- **`-W FLAG`**, **`--warning=FLAG`**\
  Accept none, truncate, or all.

- **`--help`**, **`--usage`**\
  Print a summary of the options.

- **`--version`**\
  Print the version.

## Modes

- **`-o`**, **`--create`**\
  Write the named files to the archive.

- **`-i`**, **`--extract`**\
  Restore selected members, with the set-user-ID, set-group-ID, and sticky bits. A file gets the set-user-ID bit only if it has the owner that the archive gives, and the set-group-ID bit only if it has that group. With `--no-preserve-owner`, or without the right to change owners, the bits would be those of another user. GNU cpio sets them.

- **`-p`**, **`--pass-through`**\
  Copy the named files below a directory without an archive.

- **`-t`**, **`--list`**\
  Print selected names without extracting them. On a terminal, control characters in names appear as backslash escapes. Other output keeps the exact bytes.

Reading skips bytes before a member that begin no header of the archive's format, and a warning counts them. The first member settles the format, unless `-H` gives it.

## Limits

Archives on another machine and archives split over several volumes are not supported, so `--rsh-command` has no effect.

The tar formats have no room for a name of more than 100 bytes, or in ustar one of more than about 255 that has no slash in the right place, for the target of a symbolic link of 100 bytes or more, or for an owner above 2097151. The tar format has none for devices and pipes. Copy-out names each file that it leaves out for such a reason, and still ends with status 0, like GNU cpio. For a file of 8 GiB or more, whose size GNU cpio stores wrong, the status is 2. A name with too long a path to link to gets the data once more, where GNU cpio cuts the path.

Copy-in reads the archives of [tar(1)](tar.md), with long names, the pax format, and sparse files. GNU cpio cuts long names, and takes the headers that hold them for files. A hard link whose file is missing is reported, and the status is 2 where GNU cpio has 0. In a later volume of a tar backup, the rest of a file from the volume before is reported and left out, with status 2, and a volume label makes no file. GNU cpio replaces a file that has the name with that rest, or empties it.

In the tar formats, `--no-absolute-filenames` also shortens the names that hard links lead to, so that they are those of members. GNU cpio leaves them whole.

An owner above 65535 does not fit the bin format, nor one above 262143 the odc format. Copy-out leaves such a file out with status 2. GNU cpio stores another owner.

Unless `--absolute-filenames` is given, copy-in writes only below the destination: it removes leading slashes, rejects parent components, and creates symbolic links last. Copy-pass refuses names that lead out of its directory, and names below a symbolic link in it. GNU cpio follows such a link.

A header that has something else than digits where a number belongs, or whose name does not end where it should, loses its member. It is reported, the members behind it are read, and cpio ends with status 2. GNU cpio takes what it can of such a header, and ends with status 0.

A file whose checksum is wrong is extracted and reported, and cpio ends with status 2. GNU cpio ends with status 0.

Copy-in stops behind the last block of an archive on standard input, so that another cpio can read the archive that follows. With `-B` or `-C` that is a block of the size given.

Copy-out leaves out a file that it cannot read, whatever the format. GNU cpio can store such a file with several links as an empty one.

A time stamp before 1970 does not fit any format, nor does one after February 2106 in newc, crc, bin, and hpbin, or after March 2242 in the others. In newc, crc, odc, bin, hpbin, and hpodc, copy-out says so, and stores the nearest time that fits. GNU cpio stores a wrong one without a word, such as 2106 for a file from 1969. In tar and ustar, copy-out leaves the file out and says so, and the exit status stays 0, as with GNU cpio.

Copy-pass refuses to copy a file onto itself and leaves it alone. GNU cpio removes the file.

When some names of a file with several are left out, or cannot be made, as with the answer . to `-r`, the others still get its data. GNU cpio can leave them empty.

## Where it works

On macOS the names of owners come from the directory service. A device file whose number is too large for macOS is reported, and is not made.

On Linux, names also come from the other sources of `/etc/nsswitch.conf`, such as a directory. [id(1)](id.md) says how each is asked. If one cannot be asked and no other has the name, cpio says so once for each name, because the number in the archive can be another account's here. The file is made and keeps the owner that it gets, without a set-user-ID or set-group-ID bit, and the status is 2. A member that is not made, such as one that `--rename-batch-file` leaves out, does not count.

## Related

[find(1)](find.md), [tar(1)](tar.md)

[Manual page](../../userland/man/pages/man1/cpio.1) · [All commands](README.md)
