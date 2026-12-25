# zip cases

The GNU rows come from `bcapture --linux --cross-decode unzip` with the image and
zip package in `golden/ORACLE`.

The interface follows
[zip(1)](https://manpages.debian.org/trixie/zip/zip.1.en.html), and the archives
[PKWARE APPNOTE 6.3.10](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT).
`force-zip64` lists no archive: with `-fz` we give the central record both sizes in its
ZIP64 field, and the reference only one.
Rows that list an archive in `tree` compare it byte for byte. They use `-X` and files
too small to compress, so that no time zone, owner, or encoder shows. `deflate`,
`stream`, and `fast` record our own bytes after the reference's unzip has read them.
They store a file and not standard input, which gets the time of the run.

zip writes its diagnostics in forms of its own, which the goldens keep: a warning is
a tab and `zip warning: `, and an error is an empty line and `zip error: `, both on
standard output.

`other-sort` has a file in the place of a folder that the archive holds, and the reverse. It lists
no archive, because the reference writes the size of what is there now for the entries that it
keeps, and so damages them. The table in `crates/bu-archive/src/zip/tools/place.rs` has every
other pair of a name and what it leads to.

`move-missing` proves that a failure with `-m` leaves the files whole.
`tests/command.rs` holds what a capture cannot:

- logs (`-lf`, `-la`, and `-li`), which hold the time;
- `-FI`, since a fixture cannot hold a named pipe;
- `-h`, `-h2`, `-so`, `-L`, `-v` alone, and `-sc`, which print our own text or end with
  status 9;
- a failed `-T` with `-m`, where the reference stops on a memory error of its own;
- `-m` with a file that cannot be read, which the capture's superuser can always read;
- `-m` with a file that was replaced or written to after it was read, also when its
  length and modification time are the same. We keep it and end with status 18;
- the archive that `-FF` writes, which the reference leaves with mode 0600;
- splitting into several volumes, and joining them with `-s 0`, where the reference
  damages the data of an entry that crosses volumes;
- `-TT` with several volumes, which gets a path that has them all beside it;
- an archive that would replace one of its inputs, even an excluded one, or, with
  `-O`, the archive that it reads. We refuse it with status 15 or 16, and the
  reference loses the file;
- `-m` and `-y` with a link to the archive, which the new archive replaces. We leave
  the link out of the inputs, as we do the archive;
- an archive with the name of its own temporary file, which we refuse with status 15;
- a volume that cannot be placed. We put back what the others replaced;
- `-FS -y` with a link that got another target of the same length within a second. We take the new
  one, and the reference keeps the old;
- a directory that cannot be listed, a file that `-q` leaves out, and a socket. We name
  each on standard error, go on, and end with status 18. The reference says nothing about
  the first with `-q`, and ends with 0;
- `-FS` with such a directory. We keep its entries, and the reference deletes them;
- standard output that cannot be written while the archive goes to a file.

Encrypted data starts with random bytes, so no row lists an encrypted archive in
`tree`. `sealed`, `sealed-tree`, and `sealed-empty` compare what zip prints with `-P`.
`sealed-ask` and `sealed-differ` type the password that `-e` asks for, and
`golden/ORACLE` says why a capture cannot hold them. The test
`a_password_opens_what_it_sealed` in `crates/bu-archive` reads the data back.

`volumes-wait` compares the question that `-sp` and `-sb` ask before the second volume.

The reference rejects `-AC`, `-AS`, and `-B` on Unix, and reads `-ic` as `-i c`. So does
our zip.
