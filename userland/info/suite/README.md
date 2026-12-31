The manuals in the fixture were written for the suite: `tea`, with a table of
nodes, an index, and a footnote; `snack`, without a table; `split`, in two files
with an anchor in the second; and three that are compressed.

The cases on a terminal read a window of 14 rows and 60 columns. Each wait names
the line that the cursor is on, because the reference draws the text, the mode
line, and the cursor one after the other. The first key waits for the first
page, or the terminal echoes it.

The reference sets the terminal's literal-next character to byte 255. macOS and
FreeBSD use that value for "disabled", and breplay prints 0 for it, so
`hosts/macos` and `hosts/freebsd` hold the same goldens with that one field
changed.

The man of `pages` is a shell script in the case's own folder, so the expected output has no page of
the machine. The reference prints a page only in its reader: without a terminal, a name with
only a manual page has the message and status 1.

`keys` has files of keys, written for the suite. Of the cases with several windows, commands by name,
and variables, each starts with the first page and compares the screens after it, because that one has
the reference's welcome line. `strategy` has two manuals with the same name.

Observed, and followed:

- A window that is split leaves the cursor in the upper half, and the lower one gets half of its lines
  less one. A window that closes gives its lines to the next one, or to the one before when it is
  the last. C-x ^ does all that the count says, or nothing when a window would have less than two lines.
- A `(manual)node` of `--node` is looked for in the directories of INFOPATH, and beside the manual of
  `--file` only when it is in none of them, whatever `follow-strategy` is.
- TAB writes what all names share, and shows the names when there is nothing to add. They stand below
  the window, or in its place when there is no room. C-g takes the answer back first, and then ends it.
- Of several lines in a file of keys for the same key, the first one counts.

- When the output is not a terminal, the nodes in the menus are printed too,
  each once and in the order of the menus. An index's menu is not followed. `-o`
  prints only the node, unless `--subnodes` is given.
- Without a word, only the first `dir` file on the path is printed. On a
  terminal, the menus of all of them are shown.
- A word that is no menu entry prints the last node that was found, and then the
  error, with status 1. `(manual)node` with no such node prints only the error,
  with status 0, and so does an output file that cannot be made.
- `-w` puts `./` before a path that is relative, and prints nothing for a manual
  that is not found, with status 0.
- An index is searched for entries that are the text, then for those that start
  with it, both in the same letters, and then for the others that have it in any.
  An entry that is the text shows as it is; the others show it in capitals, or in
  small letters when it has a capital there.
- A word after the manual's name is a menu entry, else an index entry in the same
  letters, else the start of a menu entry, else the start of an index entry. Of
  several words, each is only a menu entry.
- `-O` takes the last word for the program, and the key `O` asks for it. From the top of the manual it goes to the
  first node named `NAME invocation` or `Invoking NAME`, and then on through menus, each
  time by the first of these that starts an entry: those two, `Invocation`, `NAME
  options`, `Options`, `Option Summary`, and `Invoking`, or by the entry `NAME`. `O` starts
  at the top from any node. A node named `Running NAME` is not looked for.
- `--index-search` counts only for the reader. When the output is not a terminal,
  the whole manual is printed, whatever the text.
- In the C locale, the text of a manual that names UTF-8 as its coding is in ASCII, with a question
  mark for each byte of a character without such a form. Names are still those of the manual: `-n`
  takes them with their curly quotes, and `-k` prints them so. The reference reads the coding of
  the first file alone, from its last lines. It also converts manuals in other codings, and
  Wonderland does not.
- Moving the cursor past either end of a node, by line or by character, goes on
  to the next node or the one before. After the last one, the way does not go on
  through the top's Next.
- C-s looks from the start of the match for a longer text, and puts the cursor after the match. C-r
  puts it at the start. C-s and C-r again look from there, so C-s finds a match that starts
  where the last one ended, and after C-r it finds the same match again. In a node without a newline
  at its end, the search goes on behind the last match, though the cursor is on it. The first of them that looks for the text of the search before takes a
  match at the cursor, also C-r. DEL takes the last letter back, with
  the moves to other matches after it. C-g takes back the letters without a match, or else all.
- A count is a number of lines for the keys that move by a screen, and the number of a node for `<`
  and `>`. `n`, `p`, `u`, `l`, `}`, and `{` move once, whatever the count.
- `}` looks from the end of the match that `/` or `}` went to, so matches do not share letters, and
  `{` from its start. When the cursor was moved, `/` and `}` pass over a match that starts at it.
- Links are underlined, the one that RET follows is bold, and the matches of the last search are in
  reverse video, those in the header too. The goldens have no attributes, so a host test holds this.

Scrolling is covered by host tests in `src/reader.rs`, with the positions that
the reference showed for the same number of lines. It scrolls by asking the
terminal to move lines, and btest's terminal shows cells left over from that, so
its screens could not be captured. The keys for `--vi-keys`, which the manual
does not list, were read from the reference's help window.

Different on purpose, and covered by host tests in `tests/cli.rs` unless another
place is named:

- With no `dir` file, the reference prints nothing, with status 0. Wonderland
  says that there is none, with status 1.
- `-a` prints every manual with the name, and follows the words, `-n`, and `-O` in
  each of them. When several manuals match, the reference prints
  the first one from its top, whatever the words. On a terminal, `--index-search` offers
  the first entry's place in each of them, and the reference the entries of the first one.
- `-a -w` prints each file once. The reference prints a file twice when its
  directory is relative.
- `--index-search` with a text that no entry has opens the manual and says so. The
  reference ends at once. With a node or words that lead from the menu of manuals to one, the
  search is in that manual, and the reference looks in none and ends. `O` says when nothing is
  found, and the reference shows the top.
- `-O` with `-f` and no word names the program by the manual. The reference asks for a
  name. Menus that lead back to a node end the search, which the reference goes on with
  for ever. A manual that names itself by another path is the same manual.
- The files of a manual can have 64 MiB together. A larger one is an error, and so is a file
  that has no node, which the reference prints as nothing, with status 0.
- The welcome line, the help page, and the head of the merged `dir` page are in
  Wonderland's own words, so no case has them on its screen.
- When it quits, the reference clears the last line of the screen that was there
  before, and leaves the cursor on it. Wonderland leaves that screen as it was,
  so the cases do not compare it.
- `-x`, `-R`, `--raw-escapes`, `--no-raw-escapes`, `--show-malformed-multibytes`, `--debug`,
  `--restore`, `--dribble`, and `--speech-friendly` are not provided.
- The descriptions of commands and variables, the heads of the pages that the reader writes, and the
  version are in Wonderland's own words too. A page of the reader has no pointers of its own.
- The mode line of a window that cuts long lines has the `$` that the manual describes.
- `set-variable` shows the nodes on view anew. The reference uses `nodeline` and
  `hide-note-references` for nodes that it reads later. A value that a variable cannot have is an
  error with status 1 for every kind, but `-v` goes on after the message when it is no number.
- ESC and an arrow or a page key are the keys that the manual lists for them.
- C-u in an answer cuts what is before the cursor. The reference starts a count.
- When the screen changes its size, the window with the cursor gets the new lines, and the largest one
  gives those that are gone. Windows without room for two lines close, the last one first.
- `visit-menu` opens as many windows as there is room for, and says when that is not enough.
- `}` and `{` go on with a search that C-s or C-r began, and those with one that `/` began. The
  reference keeps the two apart. The match of either kind is the last one for the other too: after
  C-s and RET, `}` finds a match that starts where the last one ended, and `{` the one before it.
  Only a move of the cursor ends this, and not a key such as `=`.
- A move with a count goes to at most as many nodes as the manual has, because nodes can point at
  each other in a loop. It leaves one node for `l`, the last one that it passed. C-g ends it.
- M- and a number is a count before every key. The reference takes it before keys such as Down, and
  calls it unknown before a letter.
- A search back from the start of the first node starts at the end of the manual. For some
  expressions, the reference passes over the matches in the last node.
