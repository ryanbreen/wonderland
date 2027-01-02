<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/patch.1. Do not edit it by hand. -->

# patch

Apply text changes to files.

Compared with **GNU patch 2.8**, the version in Debian 13, in 199 of its [227 test cases](../../userland/patch/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

See whether a change fits, and change nothing.

```sh
patch --dry-run -p1 -i changes.diff
```

Apply it.

```sh
patch -p1 -i changes.diff
```

## Usage

```
patch [OPTION]... [ORIGINAL [PATCH]]
```

Read edits from standard input or a patch file. Give ORIGINAL to specify the file directly. Otherwise the headers supply path names. Inspect a dry run before applying unfamiliar changes.

A patch can have text in front of it and after it. It can also stand further to the right than diff wrote it, as in a mail or in a report: with blanks, tabs, or the letter X in front of each line. patch says by how many columns, and moves it back. It takes off the "`-` " that RFC 934 puts in front of a dash. An ed script can stand further to the right if all of its lines do, and if no text follows it, or with `-e` if text is above it. The lines that it adds stay as they are, also when they show such a patch. Without `-e`, GNU patch applies what they show, and not the script.

## Options

### Finding the file and the patch

- **`-p N`**, **`--strip=N`**\
  Remove N leading path components from the names in the patch. Without this option, patch uses only the last component of each name.

- **`-d DIR`**, **`-i FILE`**\
  Work under DIR, or take edits from FILE.

- **`-u`**, **`-c`**, **`-n`**, **`-e`**\
  Accept only unified, context, normal, or ed input. An ed script can have the commands a, c, d, and i, and the s/.// and s/^\\.// with which diff and diff3 take a dot off again. Another command that would change the text is an error, and nothing in the file changes then. Other lines are passed over as text around the script.

- **`--follow-symlinks`**\
  Read the file that a symbolic link names. The patched file replaces the link. Without this option, patch refuses a link, also as the new name of a file that is renamed or copied, and when the patch is empty and `-o` asks for a copy.

- **`--read-only=ACTION`**\
  Handle a file that you may not write. ACTION is ignore, warn (the default), or fail. With `-o` it does not matter, because the file is only read.

### Applying changes

- **`-R`**, **`-N`**\
  Reverse the changes, or skip a patch that is already applied.

- **`-t`**, **`-f`**\
  Ask nothing. With `-t`, skip a patch whose file is missing, and turn a patch around when it is already applied. With `-f`, apply it as it is. With `-N` too, a patch for a file that is there already, or that is gone already, is skipped.

- **`-F N`**, **`-l`**\
  Allow N lines of context to differ (2 by default), or ignore differences in spaces and tabs, also at the end of a line.

- **`--binary`**\
  Keep the carriage returns of a patch whose headers end in them. Otherwise patch removes them and says so. This does not enable Git binary patches.

- **`--merge[=STYLE]`**\
  Mark conflicting edits in the output. STYLE is merge or diff3, which adds the old text.

- **`-D NAME`**, **`--ifdef=NAME`**\
  Keep both versions of each change between preprocessor lines. A compiler sees the new text when NAME is defined. A patch that deletes a file cannot do so here, because the old lines stay. It is reported, and the exit status is 1.

- **`-Z`**, **`-T`**\
  Set the time of each patched file from its header, which `-Z` reads as UTC and `-T` as local time. A file whose time or contents do not match the old header keeps the current time, unless you also give `-f`.

A line "Prereq: WORD" in front of a patch means that the file must have that word. If it does not, patch asks whether to go on. With `-f` it goes on with a warning, and with `-t` it ends with status 2.

### Git patches

A patch that git made can also rename or copy a file, make or delete an empty one, and set the mode. None of these needs a hunk. The mode changes when some hunks are rejected, but not when all are. The names in a patch that renames or copies are the names before any of it, so two files can change places. Text between two parts, such as the next message in a mailbox, starts another commit, which sees the results of the first. The output of `git show --format=` for several commits has no such text. There, another commit starts where the names go back in the alphabet, if a later part copies or renames a file that an earlier one makes, or renames one that it changes. With `-R` a copy stays, and the change goes to the file it came from. If that file is gone, the copy is copied back.

A folder that a rename or a deletion leaves empty is removed. The parts that follow find the names free, so a patch can delete the link d and make d/file, or empty the folder d and make a file d. A dry run says the same.

In a patch that renames or copies, all of the new files and backups are written, in a folder beside their places whose name starts with `.patch-`, before any file changes. If one cannot be written, or two of them have one place, no file changes, and the exit status is 2. If one cannot take its place, or a mode cannot be set, the files that have changed by then get their old text and mode back. Two names have one place when the file system takes them for one, as README and Readme on most Macs.

### Backups

- **`-b`**\
  Keep the old file under the name plus `.orig`.

- **`-V METHOD`**\
  Choose how to name backups: simple, numbered, or existing, which numbers them only when a numbered one is there.

- **`-B TEXT`**, **`-Y TEXT`**, **`-z TEXT`**\
  Put TEXT before the whole path, before the last component, or after the name. These make simple names, and combine. Missing directories are created. They do not ask for a backup, which takes `-b` or an imperfect match.

A backup or a reject file never replaces a file that the patch names, or that patch has read or written, such as the patch file, another backup, or another reject file. The file system says which file a name has, so the spelling of the name does not matter. The backup is numbered then, as in x.\~1\~, and the reject file for x is x.rej.rej. A file that the patch makes later gets its name too, and the backup or the rejects move to another one.

- **`--backup-if-mismatch`**, **`--no-backup-if-mismatch`**\
  Decide whether a patch that does not fit exactly causes a backup. It does, unless `--posix` is given or `POSIXLY_CORRECT` is set.

- **`--posix`**\
  Keep a file that a patch would delete, empty, unless `-E` is given. Of the old name, the new name, and that of a line "Index:" above them, take the first that exists, and ask when none does, also for a new file. Setting `POSIXLY_CORRECT` does the same.

### Output

- **`-o FILE`**, **`-r FILE`**, **`-E`**\
  Redirect the result or the rejected changes, or remove empty files. A FILE of `-` means standard output, and with `-r` it discards the rejects. The FILE for `-r` cannot be a symbolic link, or a file that the patch names or that patch reads or writes. With `-E`, an empty file that a Git patch renames goes too. A FILE that you may not write is an error, whatever `--read-only` says, and with `-o` nothing is changed then. When `-o` names a FIFO that nobody reads, patch waits for a reader if there is text to write, and fails otherwise. A result in a new file is readable by you alone. The rejects of several patches for one file go into one reject file, one after another.

- **`--reject-format=FORMAT`**\
  Write rejects as context or unified text. The default is the format of the patch.

- **`--dry-run`**\
  Check without modifying files.

- **`-s`**, **`--quiet`**, **`--silent`**, **`--verbose`**\
  Report only problems, or also report the text before each patch and every hunk.

- **`--quoting-style=STYLE`**\
  Quote file names in messages: literal, shell (the default), shell-always, c, or escape. `QUOTING_STYLE` in the environment sets it too.

- **`-g N`**, **`-x N`**\
  Accepted. Patch never gets files from version control, and has no debugging output.

## Exit status

The status is 0 when every hunk applied, 1 when some did not, and 2 for a larger problem.

## Limits

A Git binary patch is reported and changes nothing, and the exit status is then 1. The line "Binary files ... differ", which Git writes in its place without `--binary`, counts as one. The rest of the patch applies. A Git patch for a symbolic link makes, changes, or removes the link itself, wherever it leads. A link that changed only its name is refused, as the patch does not say that it is one. A Git patch for a submodule is one for a text file that names the commit. An ed script cannot be reversed. A name that leads outside the directory or through a link is refused, also when the same patch makes the link. In a reject, a line that ends its file without a newline keeps the marker that says so.

Some cases differ from GNU patch 2.8, which can lose text in them:

- **Renaming or copying over a file**\
  The file that was there is kept as a backup, unless the same patch renames or deletes it, or `--posix` or `--no-backup-if-mismatch` is given. When the rename or the deletion of that file is refused, it is kept too. If it has a backup from earlier in the input, the next one is numbered. A folder or a symbolic link in its place is an error, but see `--follow-symlinks`. A symbolic link that a Git patch renames or copies replaces a link too, whose backup is a link.

- **A backup in the place of a file of the patch**\
  With `-b`, a patch for x and x.orig gives x the backup x.\~1\~. GNU patch writes it over x.orig, also when x.orig is the patch file.

- **A symbolic link in the place of a backup or a reject file**\
  It is an error, unless the backup is a link itself. GNU patch replaces the link, but gives the same error for `-r`.

- **A symbolic link on the way to a backup**\
  With `-B`, `-Y`, or `-z`, no backup goes through a link in the working directory, which this patch or an earlier one can have made. It is an error with status 2, and the file does not change. A link in the text of `-B` itself may lead to another folder in the working directory. GNU patch follows any link that stays in it, and with a whole path in `-B` one that leaves it.

- **A numbered backup in a directory that cannot be listed**\
  It gets the first number that is free. GNU patch writes it over the backup with number 1.

- **The file of another owner**\
  A caller who may not give a file away owns the new one, and its backup. If the caller may not give it its group either, the new group gets no right that all others do not have. GNU patch gives the new group the rights of the old one.

- **A reject file in the place of a file of the patch, or of its own file**\
  With a patch for x that is refused and one for x.rej, the rejects of x go to x.rej.rej. With `-r` ./x they do not replace x, and the exit status is 2. GNU patch writes them over both files, and over the patch file.

- **A name that an earlier part of a Git patch frees**\
  GNU patch refuses a new file in the place of a folder that the patch empties, or below a file that it deletes, and can write one below a deleted link to where the link led.

- **Several commits in one input**\
  They apply one after another when there is text between them. GNU patch loses the first change to a file that a later commit renames. Without text between them, a file that is changed and then copied is copied as it was before.

- **Other commands in an ed script**\
  GNU patch passes over them, also over the s/^\\.// of its own diff3, and the text is then not what the script is for. After the first command, one without a line number is about the current line, so it is an error too.

- **A normal diff that diff made with `--suppress-blank-empty`**\
  A \< or > with nothing after it stands for an empty line. GNU patch refuses such a patch, or ends with status 0 and leaves the empty line out.

- **Lines after a hunk**\
  A hunk that follows text after a hunk of the same file still applies. A line there that starts with +, `-`, \<, >, \*, or ! is more than the hunk counts, and is an error. GNU patch passes over both. Below a unified or context patch, a line of digits alone, or one such as 1a25, is text for both. But a line such as 5d or 1a is an error here: GNU patch runs it as an ed script, which deletes line 5 of the result without a word.

- **Commands without a number**\
  GNU patch takes a line with nothing but the letter d for an ed script, and deletes the last line of the file, also below other hunks. Here it is text. The other way around, 1d with a carriage return at its end is a command here, and text for GNU patch.

- **A patch that ends in the names of a file, or in the line that starts a hunk**\
  The hunk is missing, so the exit status is 2. GNU patch passes over it, and ends with status 0 if an earlier hunk applied. A context hunk that is cut off after its old lines is an error too. GNU patch applies what is left of it.

- **`--merge`**\
  The line numbers in messages are those of the result, also after hunks that added or removed lines.

With `-o`, a file that is there already stays as it is when patch read no file to write in its place, or when it is itself a file whose patch was refused. The exit status is then 1. GNU patch 2.8 leaves the file empty. A file whose patch was skipped is written to FILE as it was. GNU patch writes nothing of it.

Where `-p` leaves nothing of the names in a patch for a file that was named, its rejects keep the whole names. GNU patch writes `/dev/null` in their place.

A file that takes nothing from its patch keeps its mode, also when `--merge` marks every hunk as a conflict. GNU patch 2.8 sets the mode that the patch gives, which can let others read a private file.

## Related

[diff(1)](diff.md)

[Manual page](../../userland/man/pages/man1/patch.1) · [All commands](README.md)
