# Translations

Some of the commands speak the language of your locale: `ls`, `dir`, `vdir`, `cp`, `mv`, `install`, `grep`,
`egrep`, `fgrep`, `make`, `wget`, and `useradd` so far. The others speak English until they are
[brought over](#bring-a-command-over).

Our own translations are in German, Spanish, French, Italian, Brazilian Portuguese, Dutch, Polish, Russian,
Ukrainian, Turkish, Japanese, Korean, and simplified and traditional Chinese. An AI wrote them from our English
messages. [A correction](#correct-a-translation) is a change to one line of a text file.

- [Which language you get](#which-language-you-get)
- [Where the words come from](#where-the-words-come-from)
- [What stays English](#what-stays-english)
- [Install the languages](#install-the-languages)
- [Correct a translation](#correct-a-translation)
- [Write a message](#write-a-message)
- [Bring a command over](#bring-a-command-over)
- [Add a language](#add-a-language)
- [The tools](#the-tools)
- [What it costs](#what-it-costs)

## Which language you get

The rules are those of GNU gettext. The first of `LC_ALL`, `LC_MESSAGES`, and `LANG` that is not empty names the
locale. `LANGUAGE` can then name several languages, as in `de:fr`, and each is tried in turn. A name such as
`pt_BR.UTF-8` is tried with and without its country.

In the locales C, POSIX, and C.UTF-8, without any locale, and in English, a command says exactly what it always
said, and looks for no translation. So a script that reads what a command says should set `LC_ALL=C`, as it
should for the original.

The dates of `ls -l` are no messages. Their form and the names of the months come from the locale of `LC_TIME`, where that is
installed. It is English in C, POSIX, and C.UTF-8, and also if any of the variables names a locale that is not installed, whatever
catalogs there are for its language.

`LANGUAGE` has a say in the form of a date, and none in the names of the months. So with `LC_TIME=fr_FR.UTF-8` and `LANGUAGE=de`, a date
has the form of a German one with a French month. That is what the original does on Debian 13. We asked it about 1,728 combinations of the
five variables, with locales that are installed, others that are not, and languages that have only a catalog, and `ls` does the
same in all of them. `LANGUAGE=en:de` gives the German form, because there is no catalog for English. One thing is not the same: with a
Korean or a simplified Chinese date while `LC_CTYPE` is C, the original has question marks for the letters of the form, and `ls` has the
English form.

What a command writes is in the character set of the locale. A mark that the set does not have is written in
another way, such as `...` for `…`. A message with a letter that it does not have stays English.

## Where the words come from

For each language, a command asks in this order:

1. the catalog of the original command, if your system has it installed, such as
   `/usr/share/locale/de/LC_MESSAGES/coreutils.mo`, and for errors of the system that of the C library;
2. our own catalog for that language.

Then comes the next language, and English at the end. The catalogs of the originals come first, because a command
then says what the other programs of the system say. We tried it on Debian 13 with 111 mistakes and everyday runs
of the commands above. In German, 101 come out word for word as the originals write them, and the other ten have words or quotation
marks that no catalog of the original has in German and ours has. With our catalogs first, a command
would say nearly everything in other words than its neighbors. Texts of `--help` are always from our catalogs,
because they are not the original's texts.

The catalogs of the originals have licenses of their own. They are used where your system has them, and nothing of them is in
this repository or in anything that it makes. [CLEAN-ROOM.md](../CLEAN-ROOM.md#translations) has the rule.

Our catalogs are files, one for each language, and no program has any of them inside. They are looked for in a folder
`languages` beside the program, in `/usr/local/share/wonderland/languages`, and in
`/usr/share/wonderland/languages`. A command that runs with more rights than its caller, such as one that is
set-user-ID, does not look beside itself. No variable names another folder.

A catalog is data that a command does not trust. One that is damaged can at worst give wrong words: a translation
whose parts are not those of the English message is not used, nor one with a control character that the
message does not have, and a file name in a message is never read as a template.

## What stays English

- The manual pages.
- `--version`, and the names of options.
- What a command writes for other programs, such as the cookies and the archives of `wget`.
- The trace of `wget -d`, and a few names of system calls, such as `unlink:`.

Some words look as if they were for programs, and the originals translate them all the same. So do ours, also in a
pipe or a file: the word `total` of `ls -l`, the names of months there, the headings of `make -p` with the decimal mark of
`LC_NUMERIC`, and the log of `wget -o`. `scripts/compare-languages.py` asked both on Debian 13 in German, Japanese, and Russian.
A script that reads such text sets `LC_ALL=C`, as it has to for the originals.

## Install the languages

`scripts/install.sh DIR` puts them into `DIR/languages`, where the programs in `DIR` find them. The container has them in
`/usr/share/wonderland/languages`. For a command that you built alone, or to install them for the whole system:

```sh
cargo run --manifest-path userland/Cargo.toml --release -p bu-languages -- userland/languages userland/target/languages
sudo mkdir -p /usr/local/share/wonderland
sudo cp -R userland/target/languages /usr/local/share/wonderland/
```

On Linux, give `--target` and `--config` to `cargo run`, as [the README](../README.md#one-command) says for
`cargo build`.

## Correct a translation

The sources are `userland/languages/LANGUAGE/GROUP.po`, in gettext's text format. `GROUP` is the catalog that the original of a
command has: `coreutils`, `grep`, `make`, `wget`, or `shadow`. `shared` has what all commands have in common. Any editor
will do, and so will a program for translators.

```po
msgid "missing destination file operand after %s"
msgstr "Zieldatei fehlt nach %s"
```

Change the `msgstr`, keep its parts (`%s`), and then try it:

```sh
python3 scripts/translations.py
cargo run --manifest-path userland/Cargo.toml -p bu-languages -- userland/languages userland/target/debug/languages
cargo build --manifest-path userland/Cargo.toml -p cp
LC_ALL=de_DE.UTF-8 userland/target/debug/cp one
```

The first command says whether a translation has other parts than its message. Where your system has the catalogs of the
originals, those have the first word.

If the order of the parts has to change, number them: `"%2$s: %1$s"`. An empty `msgstr`, or an entry marked
`#, fuzzy`, is left out, and the message is in English. An entry that two groups have must be the same in both.

The same word is used for the same thing in a language, in all groups. In German, for example, a file is a
`Datei`, a folder is a `Verzeichnis`, and an operand is an `Operand`. Search the files of the language before you choose a
new word. What an option takes, such as `FILE`, is a message too, so that `--help` has the same word in the
column of the options and in the explanation.

Write a translation from our English message, and not from the original's translation.

## Write a message

The crate is `userland/crates/bu-messages`. A message is a template and its parts, and the template is looked up first and
filled in after that:

```rust
use bu_messages::{raw, text, tr, trn, Message};

tr!("cannot access %s", bu_quote::marked(path))                  // a name: escaped, in the marks of the language
tr!("%s: %04lo (%.1f%%)", bu_quote::diagnostic(path), mode, part) // numbers: as the English template says, here 0644 and 9.5
tr!("cannot open %s: %s", bu_quote::marked(path), error)         // an error: an io::Error itself, and not its text
trn!(count, "%d file", "%d files", count)                        // a plural: the form that the language has for this count
// The original writes the value as it is.
tr!("invalid type: %s", raw(value))                              // bytes as they are, and above it why that is right
text!("%s: %s\n", "make", message)                               // the same without a translation: words of ours, and a message
```

A name or a value that is no part does not compile: a `String`, a `&str` that is not `'static`, a `Cow`, a `char`, bytes, a path's
`display()`, and `format_args!`. Parts are numbers, an `io::Error`, literals, other messages, an address, and
what the functions of `bu-quote` return. For `%c`, give the number of the character, as `u32::from(c)`: one that does not print is in octal.

- Each macro gives a `Message`: bytes, in the character set of the locale. Only the words of the template are
  converted. The parts go in as they are, and nothing looks at the finished message again. So a part has to be safe
  before it becomes one.
- `bu_quote::marked` puts a name in the marks of the language, `diagnostic` in those that `cp` and `rm` have for it, and
  `plain` in none unless it needs them. Each of them escapes what a terminal would obey.
- `raw(..)` is for the places where the original writes the bytes as they are, and for text that the program has made
  itself, such as a time. The reason stands in a comment above it, and `scripts/check.py` asks for that. Where a command has many such
  places for one reason, one function of its own has the `raw`, as `seen` in `make` and `wget`.
- A number obeys the English template as in C: `%d`, `%u`, `%o`, `%x`, `%c`, and `%f` with `0`, `-`, `+`, `#`, a width, and a precision. So give the number
  itself, never a text that you made of it. What C could not write here does not compile: an unknown letter, `'`, or a precision for text.
  For `%f`, make a whole number an `f64` first.
  A width counts for text too, in bytes as there. `%s` takes a number as well, as it is. A translation has a say in the order of the parts alone.
- An `io::Error` can have a message inside. As text, by `{error}` or `to_string()`, it would be UTF-8 in every locale.
  `scripts/check.py` names each such place of a command that is brought over. Where an error can have no message, a comment
  `// Display: why` in the line above says so.
- Give a message to `Diagnostics::error` or its neighbors in `bu-diag`, write it with `tell` or `tell_line` to standard
  error, or write its bytes with `write_all`.
- `message + "\n"` and `message += part` add to one.
- `io::Error::other(tr!(..))` carries a message, and `bu_diag::reason(&error)` gives it back. An error type of your own
  around a `Message` does not do that by itself: give it a function that returns the message, and write that.
- A message is no `String` and has no `Display`, because it need not be UTF-8. So `format!` and `eprintln!` with one do not
  compile, and the compiler finds each place to change. `lossy` makes a `String` of one, for the commands that are not
  brought over and speak English. `Diagnostics::error` and its neighbors also take a whole `String`, for the same commands.
- `columns` says how wide a message is on a terminal.
- The template is a literal. A program that gives it another number of parts does not compile.
- A type of your own is a part if it implements `Part`, whose `put` writes a part that is safe already.
- Use the words of the original's template, with its `%s`, `%d`, or `%lu`, because its catalog is asked for
  exactly that. `scripts/installed-catalogs.py` says whether it has it.
- Translate a whole sentence, never pieces that are put together. Other languages have another order.
- `bu_messages::system` translates the words of an error of the system, `library` what the C library says about an option,
  and `help` a whole text of `--help`. `bu-diag`, `bu-opt`, `bu-choice`, and `bu-quote` do it for their callers.
- `words!` marks a literal that is looked up later.
- No program of ours may depend on a translated message. One that reads what another program says sets `LC_ALL=C` for it.

`help` takes the text apart at its lines and columns: `Usage:`, each explanation of an option, each paragraph, and each word in
capital letters that stands for what the user gives. It looks each one up, and sets it again with the
width of the characters in mind. So write `--help` as the other commands do, with two spaces before an explanation.

A command that does not call `bu_messages::begin` speaks English, whatever the shared crates can do.

## Bring a command over

1. Call `bu_messages::begin(&["coreutils"])` first of all, with the name of the original's catalog. `ls /usr/share/locale/de/LC_MESSAGES`
   shows the names on a system that has them.
2. Put each message into `tr!` or `trn!`, and give the text of `--help` to `bu_messages::help`. Do the same in the
   crates that only this command uses, and let their functions give a `Message` where they gave a `String`.
   Quote names with `bu_quote::marked`, and give the `io::Error` itself where `bu_diag::file_error` made a text of it. Where no
   template is around it, `bu_diag::reason` gives the message.
   When a shared crate changes, run `cargo check` on its other users for Linux too, because some of their code is for no other
   system. A function that only English programs call can give them `lossy` text, as those for logins do.
3. Add the command to `COMMANDS` in `scripts/translations.py`, with the folders that have its messages. The script fails for a folder
   that calls `begin` and is not there. From then on, it looks for errors as text in these folders too.
4. Ask which templates the original's catalogs know, and make ours the same where only a part's kind or a mark differs:

   ```sh
   python3 scripts/translations.py templates NAME > questions
   python3 scripts/installed-catalogs.py coreutils < questions
   ```

   The second one runs where the originals are installed. Never open their catalogs, and never print what they say.
5. Replay the command's suite. In English, not a byte changes.
6. `python3 scripts/translations.py missing de` prints the new messages as entries to fill in. Do it for each
   language, and run the script without arguments at the end.
7. Add runs of the command to `scripts/compare-languages.py`. It says whether the original and ours say the same in
   German, Japanese, and Russian, without showing what the original says.
8. Add runs that show names or foreign text to `scripts/compare-parts.py`. They have to give the same bytes for such a part in
   every language and character set.
9. Say on the command's manual page that it follows `LC_MESSAGES`, and add it to the first lines of this page.

## Add a language

Make the folder `userland/languages/LANGUAGE`, with the name that gettext has for it, such as `sv` or `pt_PT`. Each
file begins with a header that has the character set UTF-8 and the rule of the plural. `missing LANGUAGE` prints
everything that there is to translate. Nothing else names the languages but the lists for readers, on this page and in the README.

## The tools

- `scripts/translations.py` finds the messages in the sources, and says what each language lacks, which entries no source has any more,
  and which have other parts than their message. It also finds errors that are written as text, and a `raw(..)` without its reason.
  `scripts/check.py` runs it. A missing translation is named there and is no failure.
- `scripts/installed-catalogs.py` asks the catalogs of the originals about messages of ours, and prints numbers and our
  own messages only.
- `scripts/compare-languages.py` runs the originals and ours in other languages, and prints which lines differ, by number only.
- `scripts/compare-parts.py` runs ours with names and a server that have every byte and many signs in them, in English and in a
  translation that it makes up, and in four character sets. What stands between the words of a template has to be the same.
- `userland/crates/bu-languages` makes the catalogs, and the tables of the other character sets, from the text files.

## What it costs

In English, nothing is opened, and the start of `true`, `ls`, and `cat` takes as long as before, to within three
millionths of a second. In another language, a catalog is opened when the first message is needed and not at the
start, so `cat` and a plain `ls` still open none. That takes a tenth of a millisecond for a catalog of ours, and a quarter for the larger ones of
Debian's coreutils.

Each catalog of ours has 100 to 135 KB with all messages of a language. One file for each language is enough at this size: with twelve times the
messages, a made-up one took half a millisecond to read. A file for each group would save most of that, so look at it again when
most of the commands are brought over. The 14 languages and the tables of 26 other character sets have 2.2 MB together.
