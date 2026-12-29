# What two rsync programs say to each other

This is a description of the conversation between an rsync client and an rsync server, for protocols 27 to 32.
It is meant to be enough to write an rsync from. `userland/crates/bu-rsync` reads and writes it, and the program `rsync` in
`userland/rsync` is written from it.

It was worked out from published pages and from conversations that were recorded between two copies of
rsync 3.5.0, as Debian 13 installs it. The program was run as a black box: a small relay in the place of the
remote shell passed the bytes on in both directions and wrote them down. These are the sources of this description.

Each fact names what shows it:

- A name in this type, such as `first-32`, is a recording in `userland/crates/bu-rsync/tests/recordings`. The file
  `contents.txt` there has the command and the resulting folder of each. To see one in words:

      cargo run -p bu-rsync --bin bu-rsync-decode -- crates/bu-rsync/tests/recordings/first-32.rec

- E1 to E53 are experiments whose recordings are too many, or too big, to keep. Where a small one shows the same, it is
  kept, and named beside the experiment. The section
  [Experiments](#experiments) says how each was made, with `reference/relay.py` and `reference/lab.py` of the crate.
- rsync(1), rsync-ssl(1), and rsyncd.conf(5) are the manual pages of rsync 3.5.0. rsync(5) and rsyncd(5) are the
  manual pages of openrsync, which describe protocol 27 in prose. "The report" is "The rsync algorithm" by Andrew
  Tridgell and Paul Mackerras (1996).

What was not found out has [a section of its own](#not-found-out).

## Words

- The **client** is the program that the user started. The **server** is the one that it started at the other end.
- The **sender** has the files. The **receiver** gets them. Either can be the client. (rsync(5))
- The receiver's side does two things at once. It asks for files, and it puts together what comes. The two do not
  wait for each other, and neither does the sender. (rsync(5))
- An **old file** is what the receiver has already, and builds the new one from.
- **Data** is what stands inside the frames, with the frames taken away.

## Numbers

All are little-endian, unless it says otherwise.

| Name | Form | Seen in |
| --- | --- | --- |
| byte | 1 byte | |
| short | 2 bytes | |
| int | 4 bytes, signed | `first-27` |
| long | An int. From 2^31 on, and below 0, `ff ff ff ff` and then 8 bytes | E1 |
| var(L) | 1 to 9 bytes, as below. L is how many it has at least | `first-30`, `waiting` |
| varint | var(1) for a number of 32 bits. A negative one is sent as its 32 bits without a sign | `first-30`, E1 |
| string | A length and the bytes. The length is a byte up to 127, and otherwise two: `80` plus the high part, and the low byte | `similar`, E1 |

**var(L).** The first byte begins with some bits that are 1, and then one that is 0. L - 1 bytes follow it, and one
more for each 1. These are the low bytes of the number, with the lowest first. The bits of the first byte that are
left, behind the 0, are the next higher part of the number. A writer uses the shortest form, but never fewer
than L bytes in all.

| Number | As | Bytes | Seen in |
| --- | --- | --- | --- |
| 1 | var(3) | `00 01 00` | `deep` |
| 1,000,000,000 | var(4) | `3b 00 ca 9a` | `deep` |
| 4,000,000,000 | var(3) | `c0 00 28 6b ee` | `waiting` |
| 0x1ff | varint | `81 ff` | `first-32` |

**Indexes.** Protocols 27 to 29 send the index of a file, and the negative numbers in its place, as an int
(`first-27`). From 30 on an index has this form (E2):

| Bytes | Meaning |
| --- | --- |
| `00` | -1 |
| `01` to `fd` | So much more than the last one |
| `fe`, and 2 bytes with the high one first and below `80` | The same for a step of 0, or of 254 to 32,767 |
| `fe`, `80` plus the highest byte, and then the lowest three with the lowest first | The index itself, for every other step |
| `ff`, and then one of the forms above | A negative number, without its sign |

Each direction counts for itself. The last index is -1 at first. The negative numbers have a last one of their
own, without its sign, which is 1 at first. -1 changes neither. So -2 is `ff 01`, and then -101 is `ff 63` (`deep`).

## The start

1. Both sides write their version as an int. The client does not wait for the server's. The lower one counts.
   (`first-27`, `first-30`)
2. From 30 on the server writes its flags as a varint. (`first-30`)
3. If the flags have bit 0x80, both sides write names of sums as a string, with one space between two names. They do
   not if `--checksum-choice` is given. (`first-32`, `sum-md4`)
4. If the flags have bit 0x80 and `-z` is on, both sides write names of compressions in the same way. They do not if
   `--compress-choice` is given. (E3, `packed-zstd`)
5. The server writes the seed as an int. It is that of `--checksum-seed` or the time. (`first-27`, rsync(1))

None of this is in frames.

**The names.** Each side takes the first name of its own list that the other list has too. This is how rsync(1) says
it, and it is how the program acts: with the lists "md5 md4" and "md4 md5" the client counted with MD5 and the
server with MD4, and the copy did not succeed (E3). So a program has to list the names in the order that others
use, or offer only one name. With one name both sides take the same one, and
`tests/peer.rs` does that. The lists of rsync 3.5.0 are, in this order (E3):

- Sums: `xxh128 xxh3 xxh64 md5 md4 sha1`, and from a server also `none` at the end.
- Compressions: `zstd lz4 zlibx zlib`, and from a server also `none` at the end.

Without names, 30 and up use MD5, and 27 to 29 use MD4. Compression is then zlib. (`first-29`, `packed-27`, E4)

A side that `RSYNC_CHECKSUM_LIST` or `RSYNC_COMPRESS_LIST` leaves without any name that it knows writes the word `INVALID`. (E3)

**The flags.** The client asks for most of them with letters behind the `.` in the argument `-e`, such as
`-e.iLsfxCIvu`. The server answers with those that it can do. (E4: letters were taken out on the way)

| Bit | Letter | Meaning | Seen in |
| --- | --- | --- | --- |
| 0x01 | `i` | With `-r`, the list comes in parts. The client leaves the letter out where the parts cannot be used: without `-r`, with `--no-inc-recursive`, and, where the client receives, with `-m`, `--delay-updates`, `--delete-before`, or `--delete-after`. A server that receives leaves the bit out for these four itself | `deep`, `not-in-parts`, `warned`, E5, E32 |
| 0x02 | | Always there. Without it a client that prints changes shows a link's time as `T` | E4 |
| 0x04 | | Always there. No effect was found | E4 |
| 0x08 | `f` | An error while a list is made is told in the list | E4, E6 |
| 0x10 | `x` | The item of a hard link has a list of attributes too | E4, E7 |
| 0x20 | `C` | The MD5 of a block takes the seed ahead of the data, also where no names were agreed on | E4, E9 |
| 0x40 | `I` | No effect was found | E4 |
| 0x80 | `v` | Names are agreed on, and the flags in the list are varints | E4 |
| 0x100 | `u` | The name of user 0 and of group 0 is sent | E1, E4 |

The letter `L` has no bit, and no effect was found. The letter `s` has no bit either. With it the server converts
the targets of links with `--iconv` (E4).

**With `-s`,** the server is started with only `--server`, `--sender`, and the letters. The client writes first of all `rsync`,
and then the other arguments, each with a NUL behind it, and an empty one at the end. Then all goes on as ever. (`secluded`)

## The frames

Behind the seed the server writes everything in frames. The client does so from protocol 30 on. In 27 to 29 it writes
bare data, except where it receives with `--remove-source-files`. (`first-29`, `first-30`, E10)

A frame is an int and its bytes. The low 24 bits of the int are the number of the bytes, and the high 8 are 7 plus the
kind. Frames can begin and end anywhere in the data. The longest one that was seen had 60,355 bytes. (rsync(5), E26)

| Kind | Bytes | Meaning | Seen in |
| --- | --- | --- | --- |
| 0 | Any | Data. An empty frame keeps the connection alive | `first-32`, `waiting` |
| 1 | Text | An error, for standard error | E6 |
| 2 | Text | Something else to print | `moved` |
| 3 | Text | A daemon's error, for standard error, such as that it refuses `--iconv` | E44 |
| 4 | Text | A warning, for standard error, such as that `--max-delete` was reached | `warned` |
| 22 | int | The error number of the sender (see [Errors](#errors-and-keep-alives)) | `vanished` |
| 33 | int | The daemon's timeout in seconds, 31 and up | E11 |
| 86 | int | The side ends with this exit status, 31 and up | E10 |
| 100 | int | The file with this index is there, and its source can go, with `--remove-source-files` | `moved` |
| 101 | Name | A server that receives has deleted this. The name of a folder ends in NUL. 29 and up. In 27 and 28 there is only a text of kind 2, with `-v` or `-i` | E10 |
| 102 | int | The file with this index is not sent after all, 30 and up | `vanished` |

A message can stand between any two frames of data. It does not end a field of the data that has begun.

A program that says something about a file while data of its own still waits writes the message first. So the order of the
lines at the user depends on when each side empties what waits. rsync does so ahead of each wait for the other side, and a
receiver with the whole list in one piece does it for the first item by itself as well. (E35)

## What comes ahead of the list

The client sends, in the data, in this order:

1. The filter rules, if it receives, or if it sends and has `-m` or a `--delete` option. In 27 and 28 it does not with
   `--delete-excluded`. (`changed-27`, `first-27`, E8)
2. The names of `--files-from`, if the file is on its side and the server is the sender. (`names-from-us`)

**Filter rules.** Each is an int with the length of the text, and the text. An int of 0 ends them. The forms (`rules-27`,
`rules-32`, E8):

- 29 and up: a rule as `--filter` has it, `- PATTERN` or `+ PATTERN`, with the modifiers behind the first character
  and one space ahead of the pattern: `-! a`, `-/ a`, `-x a`, `-/!s /a/`.
- 27 and 28: the bare pattern for an exclusion, and `+ PATTERN` for an inclusion. The client refuses any other rule
  with "filter rules are too modern for remote rsync." and status 2.
- `hide` is `-s`, `show` is `+s`, `protect` is `-r`, and `risk` is `+r`. The modifier `p` is sent from 30 on, and left
  out before that.
- A rule that concerns only the client's own side is not sent. So `hide` goes to a server that sends, and `protect` goes
  to one that receives. With `--delete-excluded`, a client that sends leaves out the plain rules as well.
- The rules of a merge file (`.`) are read on the client's side and sent one by one. A merge file for each folder (`:`) is
  sent as a rule: `: .rules`, `:- .rules`, `:n .rules`. For `:e .rules` two rules are sent, `- .rules` and `: .rules`.
- The modifiers stand in the order `/`, `!`, `C`, `n`, `w`, the kind of the rules in a merged file (`-` or `+`), `x`, `s`, `r`,
  and `p`. (E29)
- `-F` is `: /.rsync-filter`, and the second `-F` adds `- .rsync-filter`.
- `-C` gives a server that sends nothing but the letter `C`. A server that receives with `--delete` gets
  `:C .cvsignore` and one `-p PATTERN` for each pattern that rsync(1) lists under `--cvs-exclude`. The `p` is missing
  below 30, and in 27 and 28 there are only the patterns. The words of the user's own `.cvsignore` and of `CVSIGNORE` have no
  `p` in any protocol. With `--filter=-C` a server that sends gets `-C` as a rule, or the patterns one by one in 28. (E29)
- With `--delete-excluded` a client that receives sends the plain rules as `-s PATTERN` and `+s PATTERN`. (E29)
- `--partial-dir=DIR` adds `-p DIR/`. (`partial`)

**The names of `--files-from`.** Each has a NUL behind it, and an empty one ends them. If the file is at the server, the
server sends them, ahead of all else. In 27 to 30 the names stand outside of the frames: the client's frames, which
have carried the filter rules, begin again behind them. From 31 on they are data like the rest.
(`names-from-us`, `names-from-us-30`, `names-from-them-28`, E12)

A server that sends is told `--files-from=- --from0`, and one that receives `--files-from NAME`. Both get `--no-relative` with
it if the user turned `-R` off. That folders in the list are made as with `-d` is not told, so the server has to know it. (E28)
A server that reads files with rules, as with `-C` or a merge file, would take `--from0` for these as well. A server takes the
names from the client with a NUL behind each in any case, so ours tells `--from0` then only if the user gave it. (E36)

## The list of files

The sender sends one entry for each thing that is to be copied. Zero in the place of an entry's flags ends the list.

**The flags of an entry** are a byte in 27. In 28 and up a second byte follows if the first has the bit 0x04. With the
server's flag 0x80 they are a varint, and the bit 0x04 is not needed. (`first-27`, `first-28`, `first-32`, E1)

| Bit | Meaning | Seen in |
| --- | --- | --- |
| 0x0001 | A folder that was named, or one ahead of it in its path. `--delete` looks into it | `first-27`, rsync(5) |
| 0x0002 | The mode is the last entry's | rsync(5) |
| 0x0004 | 27: a device number like the last one. 28 and up: a second byte follows | `devices-27`, `devices-28` |
| 0x0008 | The user is the last entry's, or users are not copied | rsync(5) |
| 0x0010 | The group is the last entry's, or groups are not copied | rsync(5) |
| 0x0020 | The name begins like the last one | rsync(5) |
| 0x0040 | The rest of the name has more than 255 bytes | `names` |
| 0x0080 | The time is the last entry's | rsync(5) |
| 0x0100 | A device: the same major number (28 and up). A folder: what is in it is not in the lists (30 and up), as with `-d`, or ahead of a name with `-R` | `devices-28`, `relative`, `names-from-us` |
| 0x0200 | A hard link (28 and up) | `hard-links-28` |
| 0x0400 | 28 and 29: a hard link on the same file system as the last one. 30 and up: the user's name follows | `hard-links-28`, `owners-30` |
| 0x0800 | 28 and 29: the minor number is one byte. 30 and up: the group's name follows | `devices-28`, `owners-30` |
| 0x1000 | The first of several hard links (30 and up) | `hard-links-30` |
| 0x2000 | Nanoseconds follow the time (31 and up) | `times` |
| 0x4000 | The time of the last access is the last entry's (`-U`) | `times` |

"The last entry" is the one before in the order of sending, also across lists that come in parts. Ahead of the first
one, its values are zero, and its name is empty. rsync sends the user and the group of the first entry even if they are 0.
(`owners-27`, `owners-32`)

If an entry comes out with no bit at all, one that says nothing is set, because zero is the end. That is 0x04 in
a varint. In the byte form it is 0x01 for a file, and 0x04 for a folder, with a second byte of zero in 28 and up. (E13)

**The fields** follow in this order. Each stands there only if the condition holds.

| Field | 27 to 29 | 30 and up | Condition |
| --- | --- | --- | --- |
| Shared bytes of the name | byte | byte | 0x0020 |
| Length of the rest | byte, int with 0x0040 | byte, varint with 0x0040 | |
| Rest of the name | bytes | bytes | |
| Index of the first link | | varint | 0x0200 without 0x1000 |
| Size | long | var(3) | |
| Time | int | var(4) | Not 0x0080 |
| Nanoseconds | | varint, from 31 on | 0x2000 |
| Mode | int | int | Not 0x0002 |
| Time of access | var(4) | var(4) | `-U`, not 0x4000, and not a folder |
| User | int | varint | `-o`, not 0x0008 |
| User's name | | byte with the length, and the name | 0x0400 |
| Group | int | varint | `-g`, not 0x0010 |
| Group's name | | byte with the length, and the name | 0x0800 |
| Device number | See below | See below | A device with `-D` or `--devices`, and up to 30 a pipe or a socket with `-D` or `--specials` |
| Target of a symbolic link | int with the length, and the bytes | varint with the length, and the bytes | `-l` |
| File system and inode | long, long | | `-H`: 27 each file, 28 and 29 with 0x0200 |
| Sum of the content | bytes | bytes | `-c`: files. In 27 all others too, as zeros |
| ACLs | | See below | `-A`, and not a symbolic link |
| Extended attributes | | See below | `-X` |

(`first-27`, `first-30`, `times`, `owners-27`, `owners-32`, `devices-27` to `devices-32`, `hard-links-27` to `hard-links-32`,
`sums-in-list-27` to `sums-in-list-32`, `acls`, `xattrs`, and E1)

- The **name** is the path below the folder that was named, with `/` between its parts. The folder itself is `.`
  if it was named with a slash at its end. Up to 255 bytes can be shared. (`first-32`, `names`)
- The **mode** has the type in the usual bits of Unix: 0100000 for a file, 0040000 for a folder, 0120000 for a symbolic
  link, 0020000 and 0060000 for devices, 0010000 for a pipe, and 0140000 for a socket. (`devices-32`)
- The **size** of a folder is what the file system says. (`first-32`)
- The **time** has no sign in 27 to 29: rsync writes its low 32 bits, and one before 1970 comes out in the next century. The
  time of access has all its bits there. (`accessed-28`)
- The **sum** of `-c` is the plain sum of the content, without the seed, in every protocol. If `--checksum-choice` has two
  names, this is the second one. (`sums-in-list-32`, E9)

**Device numbers.** (`devices-27` to `devices-32`, E1)

- 27: an int, unless 0x0004 says that it is the last one's. Its low 8 bits are the low 8 of the minor number, the 12 bits
  above them are the major number, and the highest 12 are the rest of the minor number.
- 28 and 29: the major number as an int, unless 0x0100 is there. Then the minor number, as a byte with 0x0800 and
  otherwise as an int.
- 30 and up: the major number as a varint, unless 0x0100 is there, and the minor number as a varint.
- In 27 an entry that is no device, pipe, or socket sets the last number back to 0. (E1)
- A pipe or a socket has the number 0 in 27 to 30. Its major number is sent as "the same". From 31 on it has none.

**Hard links.** (`hard-links-27` to `hard-links-32`, E7)

- 27 to 29: links to one file have the same file system and inode. The numbers only have to be the same for the
  same file. In 28 and 29 the file system is left out with 0x0400.
- 30 and up: the first link that is sent has 0x1200 and a full entry. Each further one has 0x0200 and the index of the first.
  The index is the start of the first one's list, plus the number of entries that were sent ahead of it there. If the
  first one is in the same list, the entry ends there, but for the ACLs and the extended attributes: all else is the
  same. If it is in an earlier list, the entry is a full one.
- The next entry compares itself with these values too, as if they had been sent. "The same major number" is still that of the
  last device: a further link to a device counts as one, and one to anything else does not. (`linked-devices-30`,
  `linked-devices-32`)

**ACLs.** 30 and up; the program refuses `-A` below that. (`acls`, E6, E14)

- An entry has the ACL for access. A folder has its default ACL as well.
- Each begins with a varint. N above 0 means the ACL number N - 1 of those that were sent in full. 0 means that a new one
  follows, and it gets the next number. Access and default ACLs are counted apart.
- A new one is a byte that says what follows: 1 for the owner, 2 for the group, 4 for the mask, 8 for the others, and
  0x10 for a list of names. Each of the first four is a byte from 0 to 7. What the mode says already is left out, so a file
  without a further ACL has the byte 0. What the mode says is that of the entry, so after `--chmod`. An ACL can be a mask alone.
  (E33)
- The list is a varint with the count. Each member of it is a varint with the ID, and a varint: 4 times the access, plus 2 for a
  user, plus 1 if a name follows. The name is a byte with the length, and the name.
- Names stand here if the list comes in parts. Otherwise they are in the lists of names below.

**Extended attributes.** 30 and up. (`xattrs`, E14)

- A varint begins them. N above 0 means the set number N - 1. 0 means that a new set follows.
- A new set is a varint with the count. Each attribute is a varint with the length of the name and its NUL, a varint with
  the length of the value, the name with a NUL, and the value. A value of more than 32 bytes is replaced by its
  MD5, without the seed. The receiver asks for it later if it needs it. It asks once for each set, and takes the value for
  the other files with that set too. (E33)

**Names ahead of a name.** With `-R` the folders on the way to what was named are entries too. (`relative`, `relative-dot-29`,
`relative-dot-32`, `relative-bare`, E28)

- They have 0x0101 from 30 on. Below that they have no flag that sets them apart from other folders, and a receiver
  deletes nothing in them.
- Of the way to a name, only what is not on the way to the name before it is sent. If the list comes in parts, the way
  begins anew with each new beginning (`/./`).
- A path that begins with `./` has the entry `.` ahead of it, once in a run, also with `--no-implied-dirs`.
- With `--no-implied-dirs` a list in parts has them all the same, because each folder needs an entry ahead of its list, and the
  receiver asks for nothing about them. In one piece they are left out.
- A folder that is named and also stands on the way to another name is one that was named.

**The same name twice.** Both sides leave out the second entry of a name, and the index stays as a gap. If one of the two is a
folder, it is the one that stays. A folder that was left out still counts in F of the lists in parts below. (E28)

**The order.** Entries are sent in any order. Both sides then sort the list, and count its entries.
(`first-27`, `first-29`, E15)

- 27 and 28: by the bytes of the whole path.
- 29 and up: `.` is first. In each folder all that is not a folder comes ahead of the folders. Within each of the two, names
  are compared by their bytes, and that of a folder as if it had a slash at its end. What is in a folder follows it.
- With `--iconv` they are not sorted for this. The indexes count them as they were sent. (`converted`, E16)

**One list.** The first index is 0. (`not-in-parts`, `first-29`)

**The list in parts.** With `-r`, from 30 on, and the server's flag 0x01. (`deep`, `first-32`)

- The first list has what was named and, if it was named with a slash at its end, what is in it. Its first index is 1.
- Each further list has what is in one folder, not deeper. The sender announces it with the number -101 - F in the
  place of an index. F counts all the folders of the lists so far, in the order of their indexes, from 0.
- The first index of a further list is 1 more than the one that follows on the last list. The index that is left out in
  between stands for the folder that this list is of. Index 0 is the one of the first list.
  In `deep` the first list has the indexes 1 to 5, the next one begins at 7, and 6 is the folder that it is of.
- -2 says that there are no more lists.
- rsync sends the list of a folder, then those of the folders in it, and then that of the next folder. (`deep`)
- Lists and files are mixed. rsync sends lists until those behind the one that the receiver is at have 1,000 entries or more. The
  receiver is at the first list that it has not ended, or at a later one of which it has asked for a file. So a receiver has to
  ask for files, or end lists, before it has all of them, or both sides wait for ever. In `parts-asked` another list
  comes behind 999 entries and none behind 1,000, and the request for a file of the next list brings one more, while
  the list ahead of that has no end yet. In 300 folders with 30 files each, 36 lists came ahead of the first file.
  (`parts-asked`, E27, E46)
- While the sender has a part of a message, and waits for the rest of it, it sends lists without this limit. (E47)
- The receiver of rsync 3.5.0 ends no list before it knows what comes behind it: another list, or the -2. So a sender must not
  hold that back because the list itself is long. In `parts-ended` a list has 1,000 entries, and its end comes only when
  the next list is there. The -2 comes right behind the last list. (`parts-ended`, `parts-asked`, E46)

**The end of a list.** (`first-29`, `first-32`, E6)

- 27 to 29: a zero byte, the lists of names, and an int with the error number.
- With the server's flag 0x80: a zero, and a varint with the error number.
- 30 and up without that flag: a zero byte. If there was an error, `04 10` and a varint with the number stand in its place, if
  the server's flag 0x08 is there or the protocol is 31 or up. Otherwise the error comes as a message of kind 22.

**The lists of names.** If the list is in one piece and `--numeric-ids` is not on, the names of the users follow it with
`-o` or `-A`, and then those of the groups with `-g` or `-A`. Each is the ID (an int, from 30 on a varint), a byte with the length,
and the name. ID 0 ends them. With the server's flag 0x100 the 0 is followed by a length and its name too. An ID
without a name is left out. (`owners-27`, `numeric`, E1)

If the list comes in parts, the names stand in the entries instead: the first time that an ID comes, with 0x0400 or
0x0800. (`owners-32`)

## The files

The receiver goes through the lists and says which files it wants. The sender answers with their data. Both speak
of a file in the same way.

**27 and 28:** the index alone. The receiver asks only for files that have to be sent. (`changed-28`)

**29 and up:** the index, a short with flags, and then what the flags ask for. What the receiver says of a file, the sender
says back. This includes files, folders, and links for which nothing is sent, so that both sides can print them.
(`changed-29`, `deep`)

| Bit | Meaning | Letter of `-i` |
| --- | --- | --- |
| 0x0001 | The time of access differs | `u` |
| 0x0002 | The content differs, by `-c`, or the target of a link, or a device number | `c` |
| 0x0004 | The size differs | `s` |
| 0x0008 | The time differs, or is not kept | `t`, `T` |
| 0x0010 | The mode differs | `p` |
| 0x0020 | The user differs | `o` |
| 0x0040 | The group differs | `g` |
| 0x0080 | The ACL differs | `a` |
| 0x0100 | The extended attributes differ. A list follows, as below | `x` |
| 0x0800 | A byte says which file is the old one | |
| 0x1000 | A name follows, as a string | |
| 0x2000 | It is new | `+` |
| 0x4000 | It is changed at the receiver, and no data is sent | `c`, `h` in the first place |
| 0x8000 | Its data is sent. The head and the sums follow | `<`, `>` in the first place |

(E17: each against what `-i` prints. 0x0200 and 0x0400 were never seen.)

- **The old file** (0x0800): `00` and up is the number of the folder of `--compare-dest`, `--copy-dest`, or `--link-dest`, `81` is the
  one in the `--partial-dir`, `82` is the backup copy with `--inplace --backup`, `83` is a similar file in the same
  folder (`-y`), and `84` is one in the first `--compare-dest` folder (`-yy`). With `83` and `84` the name follows. The sender does
  not need any of it but to say it back. (`partial`, `in-place`, `similar`, E18)
- **The name** (0x1000) with 0x4000 is that of the file that a hard link was made to. It is empty if nothing had to be
  done. (`hard-links-32`, E17)
- **Extended attributes** (0x0100, only if `-X` is on and `-n` is not): the receiver lists the long values that it wants. Each is a varint, the
  number of the attribute in its set less the last one, where the first attribute is 1. A varint of 0 ends them. The sender
  repeats each one with a varint for the length and the value behind it. If the item has a name, the list stands there only
  with the server's flag 0x10. (`xattrs`, E7)
- The name of a similar file and that of a hard link are only for the receiver's own lines, and the sender gives them back
  unread. With `--iconv` rsync leaves that of a hard link as it is at the receiver. (E30)
- With `-n`, nothing follows, not even the head. (`dry-run`)

**The head** has four ints: the number of blocks, their length, the length of the strong sum, and the length of the
last block, or 0 if it is as long as the others. All are 0 if there is no old file or it is empty. (`first-27`,
`changed-27`, rsync(5))

**The sums** follow what the receiver asks: for each block an int with the rolling sum, and as many bytes of the strong
sum as the head says. (`changed-27`) The sender repeats the head without them.

**The length of a block** is the square root of the old file's size, rounded down to a multiple of 8, and at least 700.
From 30 on it is at most 131,072. `--block-size` gives it as it is, and from 30 on the client refuses more than that.
(E19)

**The length of the strong sum** is

    max(2, (2 * log2(size of the old file) - log2(length of a block) - 14) / 8)

with each logarithm and the quotient rounded down. When a file is asked for a second time, it is 16, or that of the
whole sum if this is less. (E20: 4,110 pairs of lengths, `again-32`) The head says it, so the sender needs no rule.

### The sums

**The rolling sum.** With every byte as a number from -128 to 127, A is the sum of the bytes and B is the sum of A after each
byte. The low 16 bits are those of A, and the high 16 those of B. (The report, `changed-27`, E9)

**The strong sum of a block, and the sum of the file.** S is the seed as an int, and D is the data.

| Sum | Bytes | Of a block | Of a file |
| --- | --- | --- | --- |
| MD4 of 27 to 29, without `--checksum-choice` | 16 | MD4(D, S) | MD4(S, D) |
| `md4` | 16 | MD4(D, S) | MD4(D) |
| `md5` | 16 | MD5(S, D) | MD5(D) |
| `sha1` | 20 | SHA-1(S, D) | SHA-1(D) |
| `xxh64`, also called `xxhash` | 8 | XXH64(D) with the seed S | XXH64(D) with the seed 0 |
| `xxh3` | 8 | The same with XXH3 | |
| `xxh128` | 16 | The same with XXH128 | |
| `none` | 1 | | A byte of any value |

The XXH sums are written as numbers, with the lowest byte first. Their seed is S with its sign, as 64 bits. MD5(D, S) is the sum
of a block if none was chosen and the server's flags have neither 0x20 nor 0x80. (E9, `sum-md4`, `sum-sha1`,
`sum-xxh64`, `sum-none`)

### The data

Behind the head, the sender describes the new file as pieces: bytes, and blocks of the old file. Then comes the sum of the
whole new file.

**Without compression** each piece begins with an int. Above 0 it is a number of bytes, which follow. 0 is the end.
-1 - B stands for block B. rsync sends at most 32,768 bytes in a piece. (`first-32`, `changed-32`, E26)

**With compression** each begins with a byte. (`packed-zlib` to `packed-zstd`, E21)

| Bytes | Meaning |
| --- | --- |
| `00` | The end |
| `40` plus the high 6 bits of a length, and its low byte | So many packed bytes follow, up to 16,383 |
| `80` plus R | One block |
| `c0` plus R, and a short N | A block, and the N that follow it |
| `20`, and an int | The block with this number |
| `21`, an int, and a short N | The block with this number, and the N that follow it |

R is the number of the block less that of the last block of the piece before, and counts from block 0 at first. The
two forms with an int are for steps back, and for steps of more than 63.

What the packed bytes are:

- **`zlib` and `zlibx`:** a raw stream of DEFLATE (RFC 1951) for each file. Ahead of a block and at the end, the stream
  is flushed to a full byte with an empty stored block, and the four bytes `00 00 ff ff` that end it are left out. The reader puts them
  back. With `zlib`, both sides also put the bytes of each matched block into the window of the stream, as if they
  had been packed. With `zlibx` they do not.
- **`lz4`:** each piece is one block of LZ4 of its own, without a head. A piece knows nothing of the one before it.
- **`zstd`:** all the packed bytes of a whole conversation are one frame of Zstandard (RFC 8878). It is flushed ahead of a
  matched block and at the end of each file, and never ended. Matched blocks are not in it. (`packed-zstd`)

`--compress-level` alone turns compression on, unless the choice is `none`, and the server then gets no letter `z`. With level 0 the
pieces of `zlib` and `zlibx` are plain data in the form without compression, and `zstd` and `lz4` pack as ever. (E31)

The words for them on the command line and in the server's arguments are in rsync(1), under `--compress-choice`.

### The second round

If the sum of the new file is wrong, the receiver asks for it again, with strong sums of 16 bytes. If it is wrong
again, the program gives the file up and ends with status 23. (`again-27`, `again-32`, E3, E22) The second round
begins behind the first "done" in 27 to 29. From 30 on it can also begin ahead of it.

### `--append`

The head describes the old file as ever, but no sums follow it. The sender sends only what is behind the old file's
size, which is that of all blocks. The sum in 27 to 29 is that of the whole file. From 30 on it is that of the new
bytes alone, or of the whole file with `--append-verify`, which the server gets as `--append --append`. A second round is one
with sums, as ever. (`append-27`, `append-32`, `append-verify`, E22)

## The end

-1 in the place of an index is a "done". L is the number of the lists.

| Who | 27, 28 | 29 | 30 | 31, 32 |
| --- | --- | --- | --- | --- |
| Receiver's "done", in all | 3 | 4 | L + 3 | L + 4 |
| Sender's "done", in all | 2 | 3 | L + 2 | L + 3 |

(`first-27` to `first-32`, `deep`)

1. The receiver says one when it has asked for all that it wants of a list. The sender answers it when it has sent the last of
   these files. If the list comes in parts, this goes list by list.
2. One more ends the second round, and from 29 on another one what is done after that. The sender answers each.
3. If a server is the sender, it now sends the statistics: the bytes that it has read, the bytes that it has written, and the
   size of all files. From 29 on also the milliseconds that making the list and sending it took. They are longs up
   to 29, and var(3) from 30 on. (`changed-27`, `changed-30`, rsync(5))
4. In 31 and up, a receiver that has deleted something says -3 and five varints ahead of its last two "done": how many
   files, folders, symbolic links, devices, and others it has deleted. The sender says the same back. (`changed-32`)
5. In 31 and up, the sender says one more "done".
6. The receiver says the last one, and both sides end.

In 30 and up, a receiver that deletes after the copy waits for the sender's answers to the two "done" of step 2 before it does,
because an error number can still come ahead of them. (`vanished`, E10)

**The statistics.** The numbers of step 3 count the heads of the frames, and not what is said ahead of the seed. A client that receives
prints them as they come, the other way around. One that sends counts itself. The last "done" of the receiver is not in what it has received, and from 31
on its own last one is not in what it has sent. (E34)

Deleting is the receiver's business alone. It deletes what is in a folder of the list and not in the list, by its options. The
sender only learns of it from step 4 and from messages of kind 101. (`changed-32`, E10)

## Errors and keep-alives

- **The error number** counts bits: 1 is any error, and 2 is a file that vanished before it was read. It comes at the end of
  a list, or later as a message of kind 22. With 1, `--delete` deletes nothing unless `--ignore-errors` is there
  (rsync(1)). In 27 to 29 nothing tells the receiver of an error that comes after the list. A named source that is missing gives
  a text and status 23, and does not keep `--delete` from working. (`vanished`, E6, E10)
- A file that cannot be opened gives a text. From 30 on also a message of kind 102 with its index, and no data. In 27 to
  29 the file is just not answered. (`vanished`, E6)
- **Keep-alive.** With `--timeout=N`, a side that has written nothing for N/2 seconds writes an empty frame of data,
  `00 00 00 07`. A client without frames cannot, and neither can a side whose next bytes are names of `--files-from` in 27 to 30,
  which stand outside of the frames. (`waiting`, E11) While it reads one big file for its sum, rsync 3.5.0 writes none, so with a short
  timeout the other side ends. (E54) Ours writes them then too, and from the first second on to a daemon that has not told its limit.
- A daemon with a timeout tells it in a message of kind 33, from 31 on: the shorter of its own and the client's. (E11)
- The program refuses with status 2, below 29, `-m`, `-y`, and more than one `--compare-dest`, and below 30, `-A` and
  `-X`. (E18, E14)

## The arguments of the server

The client starts the server with `rsync --server [--sender] LETTERS OPTIONS . PATHS`. `--sender` is there if the server has
the files. Where the server receives there is one path. (E5, with rsync 3.5.0 at both ends)

- The letters are one argument, in the order that the program uses, and end in `e.` with those of the flags from 30 on:
  `-logDtpre.iLsfxCIvu` is `-a`.
- `-a` is not sent as such, but as `-logDtpr`.
- A value of an option stands behind `=`, except for `--backup-dir`, `--compare-dest`, `--copy-dest`, `--files-from` with
  a file at the server, `--link-dest`, `--partial-dir`, and `--temp-dir`, where it is an argument of its own.

| Sent | To whom |
| --- | --- |
| `-v`, `-q`, `-c`, `-r`, `-R`, `-b`, `-u`, `-d`, `-l`, `-H`, `-p`, `-A`, `-X`, `-o`, `-g`, `-D`, `-t`, `-U`, `-S`, `-n`, `-W`, `-x`, `-I`, `-z`, `-C`, `-s` | Each server, as letters. `-A` adds `p` |
| `-B`N, `--append`, `--backup-dir`, `--bwlimit`, `--checksum-choice`, `--checksum-seed`, `--compress-choice`, `--compress-level`, `--copy-unsafe-links`, `--delete-missing-args`, `--iconv`, `--ignore-errors`, `--inplace`, `--list-only`, `--max-alloc`, `--numeric-ids`, `--open-noatime`, `--remove-source-files`, `--safe-links`, `--specials`, `--no-specials`, `--suffix`, `--timeout` | Each server |
| `-E`, `-J`, `-K`, `-m`, `-O`, `-y`, `--compare-dest`, `--copy-dest`, `--link-dest`, `--delay-updates`, `--delete` and its kinds, `--existing`, `--force`, `--fsync`, `--groupmap`, `--usermap`, `--ignore-existing`, `--log-format`, `--max-delete`, `--max-size`, `--min-size`, `--mkpath`, `--modify-window`, `--partial`, `--partial-dir`, `--preallocate`, `--size-only`, `--stats`, `--super`, `--temp-dir`, `--write-devices` | A server that receives |
| `-L`, `-k`, `--copy-devices`, `--ignore-missing-args`, `--skip-compress`, `--files-from=-` with `--from0` | A server that sends |
| `--chmod`, `--fake-super`, `--munge-links`, `--out-format`, `--password-file`, `--progress`, `--stop-after`, `--trust-sender`, `-h`, and the filter rules | Nobody, or in another form |

- `-i` is `--log-format=%i` for a server that receives, and `--progress` or `--out-format` without `%i` is `--log-format=X`. With
  it the server tells the client what it does.
- `--append-verify` is `--append` twice, `-zz` and `--compress-choice=zlibx` are `--new-compress`, `--chown=U:G` is `--usermap=*:U`
  and `--groupmap=*:G`, and `--devices` alone is `-D --no-specials`.
- `--iconv=OURS,THEIRS` is `--iconv=THEIRS`.
- `-M`OPTION sends OPTION as it is.
- The program puts a backslash ahead of a character in a value or a path that a shell would take for its own, unless `-s` is
  on. A daemon gets such a value with the backslash too, but the paths without it. (E23)

**`--iconv`.** The names in the lists and the arguments that `-s` sends are UTF-8 in the conversation, and with `-s` so are
the names of `--files-from`. Each side converts from and to its own. From 30 on so are the targets of links, if the client's
letters have `s`. Filter rules are never converted, and the option itself is not one of the arguments that `-s` sends, but
stands with the letters. Texts and the names of deleted files are UTF-8 as well. (`converted`, E16, E30)

**`--fake-super`** is not told to the other side. It keeps what the program may not set in extended attributes, which a copy can
meet and which rsync(1) names. `user.rsync.%stat` is text: the mode in octal, the device's two numbers, and the two
IDs, as in `100644 0,0 1001:1002`. It is missing if the file itself says the same. `user.rsync.%aacl` and `user.rsync.%dacl` are the access
and the default ACL as ints: the owner, the group, the mask, and the others, with 0x80 for one that is missing, and then two for
each name, its ID and its access, with bit 31 for a user. With one `-X` these three are not copied as attributes. (E33)

## A daemon

A client talks with a daemon over TCP, by default on port 873 (rsync(1)), or over a remote shell with
`rsync --server --daemon .`. rsync-ssl(1) puts the same conversation inside TLS, by default on port 874.
Lines of text come ahead of the conversation. They end in `\n`. (`daemon-32`, `daemon-27`)

1. Both sides send a greeting: `@RSYNCD: 32.0 sha512 sha256 sha1 md5 md4`. The number is the version, and a second number behind
   a point. The names are the digests for passwords, in the order in which they are liked. A client with `--protocol=27` says `27.0`.
   Neither side waits for the other one's. (E40)
2. The server sends its message of the day and an empty line, if it has one.
3. The client sends the name of the module.
4. The server sends any lines, which the client prints, and then one of these:
   - `@RSYNCD: OK`
   - `@RSYNCD: EXIT`, and ends. The client ends with status 0, also if it wanted to copy something (E40)
   - `@ERROR` and a text, and ends. The client prints the line, and ends with status 5. (`daemon-unknown`, E40)
   - `@RSYNCD: AUTHREQD ` and a challenge. The client answers with a line, and gets one of the first two.
5. The client sends the arguments that a server gets, from `--server` on. In 27 to 29 each ends in `\n`, and an empty line ends them.
   From 30 on each ends in NUL, and an empty one ends them. The paths begin with the name of the module. With `-s` only
   `--server`, `--sender`, and the letters are sent so. The rest follows as with any server. (`daemon-32`, `daemon-password-29`)
   Of `--iconv=A,B` only `A` is sent. (E44)
6. The conversation goes on as from the [start](#the-start), but without the two versions. The next thing is the server's
   flags, or the seed below 30.

**The list of modules.** If the client's module is empty, or `#list`, the server sends a line for each one, the name filled
up to 15 characters, a tab, and the comment. Then `@RSYNCD: EXIT`, and it ends. (`daemon-list`, E23)

**Passwords.** The answer is `USER DIGEST`. The digest is that of the password with the text of the challenge behind it, in Base64
without `=` at the end. Each side takes the first name of its own list that the other's greeting has too, as with the
[names](#the-start) of sums. The lists of rsync 3.5.0 are the same, so both take the same one. (`daemon-password`, `daemon-refused`, E24, E40)

- With a greeting of 30 or 31 without names of digests, it is MD5.
- With a greeting of either side below 30, it is the MD4 of four zero bytes, the password, and the challenge. A greeting below 30 with names
  counts by its names. (E24, `daemon-password-29`)
- The challenge is all that stands behind the one space after `AUTHREQD`, spaces among it, without a `\r` at its end. (E40)
- If no name is common, the client ends with status 4 and both lists. (E40)

**Other lines.** (E23)

- `#early_input=N` and N bytes stand ahead of the module for `--early-input`, up to 5K (rsync(1)). Nothing is sent for an empty
  file. It is sent in every protocol, and also ahead of the empty name that asks for the list. (`daemon-early`, E40)
- The server refuses a greeting of 32 without digests, with `@ERROR: your client omitted the digest name list`, and one of 30 or 31
  without a point and a second number.
- If the module refuses an option (`refuse options` in rsyncd.conf(5)), the server sends its flags, and then only its error.

**What the client makes of them.** (E40, each against a daemon of our own that said chosen lines)

- A greeting that does not begin with `@RSYNCD: ` and a number ends the run, and so does one of 30 or up without a point and a
  second number, and one of 32 or up without a name behind a space. The status is 5.
- A line can have 5,118 bytes. A longer one, or one with a NUL, is as if the server had gone. The greeting can be longer.
- A line that begins with `@RSYNCD: ` and is none of those above is a text like any other. `AUTHREQD` without a space is one too.
- `--no-motd` and `-q` hide all texts, the list of modules among them, and never an error.
- Control characters, and bytes that are no text in the user's character set, are shown as `\#` and three octal digits. Each `\r` in
  a line is left out.
- A connection that is reset ahead of the greeting is as one that ends there. (E44)

**The way there.** (E41)

- `RSYNC_PROXY=HOST:PORT` makes the client connect there, and say `CONNECT HOST:PORT HTTP/1.0`, a line
  `Proxy-Authorization: Basic ` with NAME:PASSWORD in Base64 if the variable has them ahead of an `@`, and an empty line. The answer is a line
  that begins with `HTTP/`, a version, and a number from 200 to 299, and then lines up to an empty one. A line can have
  1,023 bytes with its end. Then all goes on as without a proxy.
- `RSYNC_CONNECT_PROG` is a command for a shell, `RSYNC_SHELL` or the usual one, whose standard input and output take the place of the
  connection. `%H` is the host in quotes, and `%%` is a `%`.
- With `-e` the shell gets the host, `rsync --server --daemon .`, and `-l USER` ahead of the host if the user is named and no word of the
  command is `-l`. It finds the port in `RSYNC_PORT`, or 0. `RSYNC_RSH` alone does not make the client do that.

**Spaces in a path.** A daemon takes an argument for more than one path: another begins at each space that has the name of the module and
a slash behind it, in every protocol, but not among the arguments that follow after `-s`. The client sends `[ ]`, a pattern for one space,
for such a space, also with `-s`, and only with `--old-args` the space itself. (`rsync HOST::"m/a m/b"` is the file `a m/b`, and with
`--old-args` it is the files `a` and `b`.) (E45, E49)

### The daemon's side

All of this is from rsyncd.conf(5), and from rsync 3.5.0 as the daemon. A client's lines were written by hand (E48, E49), or a client sent them (E50, E51).

**Ahead of the module.** The daemon says its greeting at once. It takes any version from 19 to 41 in the client's. (E48)

| The client says | The daemon answers |
| --- | --- |
| Something that is no greeting, or nothing | `@ERROR: protocol startup error` |
| 30 or 31 without a second number | `@ERROR: your client omitted the subprotocol value: LINE` |
| 32 without names of digests | `@ERROR: your client omitted the digest name list: LINE` |
| A name that no module has | `@ERROR: Unknown module 'NAME'` |
| `#` and something else than `list` or `early_input=N` | `@ERROR: Unknown command '#NAME'` |
| `#early_input=N` with an N that is no number, or too much | `@ERROR: invalid early_input length` |

A `\r` is left out of each line, and a line of 1,200 bytes ends the connection without an answer. The message of the day is the bytes of its file and
a `\n`. It follows after both greetings, ahead of what the module's name brings.

**The way into a module.** The client's address is looked at first, and then the password. Whatever is wrong ends the connection with one
line. (E48)

| What | The daemon's line |
| --- | --- |
| `hosts allow`, `hosts deny` | `@ERROR: access denied to MODULE from HOST (ADDRESS)` |
| The user or the password | `@ERROR: auth failed on module MODULE`, for each reason alike |
| No digest in common | `@ERROR: your client does not support one of our daemon-auth checksums: NAMES`, and the status 4 |
| `max connections` | `@ERROR: max connections (N) reached -- try again later` |
| `uid`, `gid` | `@ERROR: invalid uid NAME`, `@ERROR: invalid gid NAME` |
| `path` | `@ERROR: no path setting.`, `@ERROR: chdir failed` |
| `early exec` | `@ERROR: early exec failed` |

The challenge is Base64 without `=`: 22 characters for MD5 and MD4, 27 for SHA-1, 43 for SHA-256, and 86 for SHA-512. HOST is `UNDETERMINED`
if nobody asked for the name, and `UNKNOWN` if the address has none.

**Arguments.** Up to the last `.`, a backslash is taken out of each option and of its value, and what stands behind it is kept. It stays in the paths
behind the `.`, where it takes the meaning of a pattern's character away. After `-s` nothing is taken out anywhere. `*`, `?`,
and `[` in a path are patterns for the names in the module, and one that finds nothing stays as it is. Below 30, a client with
`-s` sends all of its options and paths twice: ahead of the empty line, with the word `(null)` behind the letters, and again behind it. (E49)

**Behind the arguments.** The flags, the names of sums, and the seed come first, as with any server, and right after them the TIMEOUT frame of a
module with a `timeout`. An error behind them is a frame: (E48)

- An option that the module or the daemon refuses, a module that is `read only` or `write only`, and a `pre-xfer exec` that fails: kind 3 from 30 on,
  and kind 1 below it. Then the server ends, from 31 on with an EXIT frame. The statuses are 1 for the folder that is only read or only
  written, and 4 for the others. What the hook printed stands behind the error.
- A warning, such as a file that vanished, an argument that is missing, and `--max-delete`: kind 4 from 30 on, and kind 2 below it.
- A file that failed: kind 1. The run goes on, and its end has no EXIT frame, whatever the status is. Ours sends one from 31 on, such as with 25 for
  `--max-delete`, and a client of rsync 3.5.0 ends as it does without it. (E55)

A path in such a text is told as `"NAME" (in MODULE)`, with NAME from the module's folder on.

**Paths.** A path begins at the module's folder. A `/` at its beginning stands for that folder, and a `..` that would leave it stays there. That
goes for the values of options as well, such as `--backup-dir`, `--temp-dir`, `--link-dest`, and `--files-from`. (E49)

**Refusing options.** `refuse options` takes long names, letters, and patterns, and `!` allows again. `delete` refuses every kind of `--delete` and
`--delete-missing-args`, and the text names `--delete`. (E49)

**`incoming chmod` and `outgoing chmod`** change the modes that the module's side makes of the list. The first works without `--perms` too, and only
with `--perms` does `-i` show a `p` for it. (E50)

**Programs.** The hooks run in the folder where the daemon was started, with the variables that rsyncd.conf(5) lists. `RSYNC_REQUEST` is `(NONE)`
for `early exec`. A `name converter` gets lines on its standard input, `uid NUMBER`, `gid NUMBER`, `usr NAME`, or `grp NAME`, and
answers each with a line, empty if there is none. (E49)

**The log** has a line for each file with the default format `%o %h [%a] %m (%u) %f %l`, and an empty `log format` makes none. A control character is
written as `\#` and three octal digits. (E48)

What this repository's daemon does otherwise is in its rsyncd.conf(5).

## A batch file

`--write-batch` writes a file that `--read-batch` reads in the place of a sender. (`batch-27` to `batch-32`, `batch-pulled`, E42)

1. An int with a bit for each option that both runs need alike.
2. The protocol, as an int.
3. From 30 on, the server's flags, as a varint.
4. The seed, as an int.
5. All that the sender said as data, from the first list on, without frames and messages.

If the client is the sender, its statistics stand in the file as well, at the place where a server that sends has them: ahead of its
last "done" in 31 and up, and at the end below that. So a file is the same whichever side was the client. In them, what
was read and what was written are those of the sender. (`batch-32`, `batch-pulled`, E42)

| Bit | Option | Bit | Option | Bit | Option |
| --- | --- | --- | --- | --- | --- |
| 0x01 | `-r` | 0x20 | `-H` | 0x400 | `-A` |
| 0x02 | `-o` | 0x40 | `-c` | 0x800 | `-X` |
| 0x04 | `-g` | 0x80 | `-d`, and with `-r` too | 0x1000 | `--inplace`, and with `--append` too |
| 0x08 | `-l` | 0x100 | `-z`, or another option that packs | 0x2000 | `--append` |
| 0x10 | `--devices` | 0x200 | `--iconv` | 0x4000 | `--append-verify` |

The bits from 0x200 on count from 30 on only. No other option has a bit: `--specials`, `-U`, `--numeric-ids`, and `--checksum-choice` change
what is in the file too, and it does not say so. The script does, as it has the options. (E42: 65 sets of options in 5 protocols)

- **The names.** Nothing is agreed on by names. The client offers only `md5` and `zlib`, and what the file has is
  MD5, or MD4 below 30, and zlib. With `--checksum-choice` or `--compress-choice` it is what was chosen, and the reader has
  to be told the same. `RSYNC_CHECKSUM_LIST` and `RSYNC_COMPRESS_LIST` change nothing in a run with a batch. (`batch-packed`, E42)
- **What does not come.** A file that could not be read has no item in the batch, and nothing says why. (E42)
- **`--only-write-batch`.** A server that receives is told `--only-write-batch=X`. It asks for files and gives the sums of its old ones
  as ever, and changes nothing. The sender says each item back, without a head or data, as with `-n`, but with the long values of
  extended attributes that were asked for. The file has all of it. A server that sends is told nothing. (`batch-only`, E44)
- **Long values.** The receiver asks for the values of a set of extended attributes once, and not at all if a file that it has already
  has that set. (E44)
- With `-n` no file is written. (E42)

**Reading one.** The reader compares the lists with what it has, as any receiver. An item with data that it does not need it skips,
and one that it wants and that does not come is an error, with status 23. It does not matter whether it asks for the same
things as the first receiver did. The length of the blocks, and which file the blocks are of, have to be the same: if the old
file is another one, the sum of the new one is wrong. (E43)
Of the names of a hard link one has the data, and which one depends on the lists that the first receiver had by then: it is the last name
known. A reader has to find the same one. (E44)

- An option with a bit is set to what the bit says, and only `--iconv` has to be given. With `-v` the program tells of each one that it sets,
  and of `-r` and `-d` also if they were given. (E43)
- If the server's flags have 0x01, the reader has to be one that would have asked for lists in parts. (E43)
- A protocol above the reader's own is refused with status 2. The program does not look at bits that it does not know. (E43)

**The script.** `NAME.sh` stands beside the file, and is one command for a shell. (E42)

    'rsync' '-rlpt' '--delete' --read-batch='NAME' ${1:-'dst/'}

- Each argument is as the user gave it, in single quotes, or `--name='value'`. Those that name sources are left out, and so are `--files-from`
  and the options with filter rules and their values. The name of the batch takes `--read-batch`. The destination is that of the
  first run, without its host, unless the script is given another one.
- The first word is the program as it was called.
- If there were such rules, the first argument is `--filter='._-'`, or `--exclude-from='-'` below 29, and the rules follow the command as
  lines behind `<<'#E#'`, up to a line `#E#`. A rule with a line break is refused.
- The batch has the mode 0600, and the script 0700.

## 27 to 32 side by side

| From | What changes |
| --- | --- |
| 28 | A second byte of flags in the list. Major and minor numbers of devices. Hard links have a flag |
| 29 | Files are sorted ahead of folders. Flags follow an index. Filter rules with modifiers. Five statistics. One "done" more. Kind 101 |
| 30 | The server's flags. Lists in parts. The client writes frames. Short forms of numbers and indexes. MD5, and names of sums and compressions. ACLs and extended attributes |
| 31 | Nanoseconds. Counts of what was deleted, and one more "done". Kinds 33 and 86. Pipes and sockets have no number |
| 32 | A daemon wants names of digests in the greeting. No other difference was found (E25) |

## Not found out

- What the server's flags 0x04 and 0x40 and the letters `L` and `I` do. Taking them away changed no byte but their own
  bit, over 36 sets of options (E4).
- Whether the byte `80` for the old file is ever sent. By the row of the others it would be the file itself.
- The time of creation (`--crtimes`). This build of rsync does not have it. How it stands in an entry, and in the flags of an
  item, is not known.
- Whether there are other flags of an item, and other kinds of messages, than those above. No other came up in E36.
- What a receiver does with a longer frame, a longer piece of data, or a longer name than rsync itself sends.
- Whether the length of a block has a limit in 27 to 29. For an old file of 2^36 bytes it was 262,144, and a server
  of rsync 3.5.0 refuses more than 131,072 with `--block-size` (E19).
- What a daemon and a client make of a second number in the greeting other than 0. The client takes any (E40).
- What programs older than 3.5.0 do differently with the same protocol number, and everything below protocol 27.
  All recordings are of 3.5.0 at both ends, with `--protocol` for the older ones.
- rsync-ssl was not recorded. What is said of it is from its page.

## Experiments

Each used `reference/lab.py` to make folders with chosen names, sizes, times, and contents, and `reference/relay.py` to
record. "Both ways" means once with the server as the receiver and once as the sender.

| | What was run |
| --- | --- |
| E1 | Small folders with one thing changed at a time, in 27 to 32: long names, big files with holes, devices with small and large numbers, and IDs from 0 to 2^32 - 2 |
| E2 | A folder of 34,500 files, of which chosen ones differ, so that the indexes have steps of 253, 254, 255, 256, 32,767, and 32,768 |
| E3 | Lists of names from `RSYNC_CHECKSUM_LIST` and `RSYNC_COMPRESS_LIST`, with `&` between the client's and the server's, in equal and in different orders, both ways |
| E4 | The relay took each letter out of the server's `-e` argument, over 36 sets of options, and both directions were compared byte by byte |
| E5 | The arguments of the server for each option of rsync(1), both ways, in 27 and 32 |
| E6 | Folders and files that the sender cannot read, copied by an ordinary user, and files that vanish while a big one is summed, in 27 to 32 |
| E7 | Hard links with ACLs and extended attributes, in one list and across lists, with and without the letter `x` |
| E8 | Some 45 forms of filter rules, and the options that make rules, in 28, 29, and 32, to a server that sends, and with `--delete` to one that receives |
| E9 | Every sum of blocks and files computed again with other programs, for each kind of sum, in 27, 29, 30, and 32, with several seeds |
| E10 | `--remove-source-files`, `--delete` with and without `-v` and `-i`, a missing source, and a missing destination, in 27 to 32 |
| E11 | `--timeout=2` with files of up to 6 GB, which take longer to sum and to compare, both ways, in 27 to 32; and a daemon with a timeout, with a shorter and a longer one at the client |
| E12 | `--files-from` with a file here and a file there, in 28 to 32 |
| E13 | Files and folders that share nothing with the entry before them, and those that random runs made |
| E14 | ACLs with users and groups, with and without names, and default ones; and extended attributes from none to more than 32 bytes long |
| E15 | Names around the slash in the order of bytes, such as `e`, `e-`, and `e/a`, with changed files among them |
| E16 | `--iconv=utf8,latin1` with folders, links, filter rules, and `-s`, both ways, in 27, 30, and 32 |
| E17 | One difference at a time between the two sides, with `-i` |
| E18 | Each option that names another old file, in 28, 29, and 32, both ways |
| E19 | Old files of sizes from 1 to 2^36 bytes with holes, and `--block-size` from 1 to 2^29 |
| E20 | 4,110 pairs of an old file's size and `--block-size`, around each power of two, in 27, 29, and 32 |
| E21 | A new file made of an old one's blocks in a mixed order, with each compression, with 300 and with 40,000 blocks |
| E22 | The relay changed a byte of a file's sum on the way, both ways, in 27 to 32, also with `--append`; and an old file whose beginning differs, with `--append` |
| E23 | Lines written by hand to `rsync --server --daemon .`, with other versions, digests, and commands |
| E24 | A password's digest made in 15 ways for 11 greetings, to see which one the daemon takes, and what the client answers a daemon of our own |
| E25 | The same copies with `--protocol=31` and `--protocol=32`, over 14 sets of options, both ways, compared byte by byte |
| E26 | Random folders, options, and changes, with `reference/random_copies.py` |
| E27 | 60 folders with 100 files each, 20 with 900, and 300 with 30, both ways |
| E28 | `-R` with names that begin with `./`, have `/./` in them, share a part of their way, or are named twice, with `--no-implied-dirs` and `--files-from`, both ways, in 27 to 32 |
| E29 | Each modifier of a filter rule alone and with others, `-C`, and merge files, with `--delete` and `--delete-excluded`, both ways, in 28 to 32 |
| E30 | `--iconv` with and without `-s`, with filter rules, `--files-from`, hard links, similar files, and deletions, both ways |
| E31 | `--compress-level` for each kind of compression, from below its lowest level to above its highest |
| E32 | The server's flags with `-m`, `--delay-updates`, and each form of `--delete`, both ways |
| E33 | ACLs that are a mask alone or change with `--chmod`, long attributes that several files share, and `--fake-super` at either side |
| E34 | The numbers of `--stats` beside the bytes in the recording of the same run, both ways, in 27 to 32 |
| E35 | The order of the lines of `-v` and `-i` and of the frames, with folders of different sizes and with lists in parts and in one piece |
| E36 | Random folders, options, and changes with the program `rsync` of this repository at one end and rsync 3.5.0 at the other, beside two of rsync 3.5.0 |
| E37 | Random folders in which files are replaced, backed up, moved, and deleted, with a full disk and with a signal at some moment, and what is lost with rsync 3.5.0 and with ours (`reference/kept_copies.py`) |
| E38 | Random copies of ours with another end that sends wrong names, lengths, modes, indexes, links, and compressed data, and too much of each (`reference/hostile_copies.py`) |
| E39 | Copies of ours in which one system call fails, or the program ends there: each call of a run in turn, with 53 sets of options (`reference/failed_calls.py`) |
| E40 | A client of rsync 3.5.0 against a daemon of our own that said chosen lines: greetings, texts, errors, challenges, and ends at each place, with `--password-file`, `RSYNC_PASSWORD`, `--early-input`, `--no-motd`, and `--timeout` |
| E41 | The same client with `RSYNC_PROXY`, `RSYNC_CONNECT_PROG`, and `-e`, and with a program or a proxy of our own that wrote down what it was given |
| E42 | Batches beside the recording of the same run, with 65 sets of options, in 27, 28, 29, 30, and 32, to and from a server and on one computer; and the script for 25 command lines |
| E43 | Batches read with other options, with other folders, cut at 20 places, and with other numbers at the start |
| E44 | Random batches, and random copies through a daemon of rsync 3.5.0, with the program `rsync` of this repository and with rsync 3.5.0, and each batch read by both |
| E45 | Paths with spaces and the name of the module in them, with and without `--old-args` and `-s`, to and from a daemon, in 27 to 32 |
| E46 | Folders with 1 to 5,000 files, new and unchanged, from a server that got what the client said in pieces of 32 bytes, each when nothing more came from it |
| E47 | Two to eight folders with 1 to 1,500 files, new and unchanged, with `RELAY_DRIP`: the server got one byte at a time, or all that the client had said, each when nothing more came from either side |
| E48 | Greetings, names, commands, passwords, and arguments, written by hand to a daemon of rsync 3.5.0 over a pipe and at a port, with one parameter of rsyncd.conf(5) after the other, and its log beside them, in 27 to 32 |
| E49 | Chosen arguments by hand, with and without `-s`: backslashes, patterns, `..`, links, spaces, each option that names a path, and each word of `refuse options`; and hooks and a name converter that wrote down what they were given |
| E50 | Random folders, options, parameters, and changes with rsync 3.5.0 as the client and with ours, at a daemon of ours, beside a client and a daemon of rsync 3.5.0, both ways, in 27 to 32, 3,680 times |
| E51 | Each `served-*` case of the suite with rsync 3.5.0 at both ends, and with ours at both ends |
| E52 | Clients that change, repeat, leave out, and cut what a real client sends, or stop in the middle, at our daemon, 50 at a time beside honest copies, 5,000 times, 1,000 of them beside 200 clients that stopped talking (`reference/hostile_guests.py`) |
| E53 | Our daemon with one system call after the other failing, or the program ending there (`reference/failed_calls.py`, `SERVED`) |
| E54 | `-c` with one file of 4 GB and a daemon with `timeout = 2`, both ways, in 30 and 32, with and without `--timeout=2`, and when each piece came |
| E55 | `--max-delete` and files that fail, with each of the two programs at either end, in 30 to 32 |
| E56 | Files with rules in the folders of a module, its rules in several orders, `--link-dest` beside `incoming chmod`, two modules in one command, a port that is taken, and each option in several spellings beside `refuse options`, at both daemons |

**How far it was tested.** After the decoder was finished, `reference/random_copies.py` made conversations
that it had never read: 340 numbers, of which rsync refused 4 before the server was started. It read the 336 others to the
last byte, with nothing left over and nothing unexplained. They have 4,229 entries and 1,485 files, in protocols 27 to 32,
in both directions, and 68 of them with a daemon. The sum of the file was counted again for the 492 files that came as
bytes alone and whose kind of sum `bu-rsync` can count, and each was right. Another 336 were read before that, with the same
result. A conversation that rsync itself broke off with an error is read as far as it goes.

The program `rsync` ran against `reference/hostile_copies.py` with 8,200 numbers, as the client and the server, and as the
sender and the receiver: nothing outside the destination was touched, and it took at most 16 MB of memory. One number did
not end, as backups of backups were deleted without an end. That is repaired. In `reference/kept_copies.py`, 7,200 numbers,
a third of them with a full disk and a third with a signal, it lost no file that rsync 3.5.0 keeps. Two numbers lost one with
both programs, and LIMITS in the manual page names the reasons.

`reference/failed_calls.py` made some 180,000 runs, on one computer and through a shell in both directions. A call failed
once, or each read of a file from there on did, or the disk was full from there on, or the program was killed. No file was
lost, no status was 0 when something was missing, and a second run without a failure finished each copy. Copies with a daemon in both
directions, and batches written and read, had 7,265 such runs more, with the same result.

As the client of `reference/hostile_copies.py` as a daemon, and with its broken batches, the program had 2,000 numbers each: nothing outside
the destination was touched, it took at most 129 MB, and all ended.

Of 2,200 random copies through a daemon of rsync 3.5.0, 14 came out unlike those of its own client, and of 2,080 random batches 83,
in each of which the four ways to write and read one were compared. One of the copies showed a fault, which is repaired. What the others that
were looked at have is in LIMITS in the manual page, is a line of output, or is a failure of rsync 3.5.0 itself.

`tests/peer.rs` has a small sender and a small receiver of our own. With a real `rsync --server` they copy a folder in both
directions, first whole and then changed, in protocols 27, 29, 30, and 32.
