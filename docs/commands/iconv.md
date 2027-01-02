<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/iconv.1. Do not edit it by hand. -->

# iconv

Convert text between character encodings.

Compared with **GNU C Library 2.41**, the version in Debian 13, in all of its [106 test cases](../../userland/iconv/suite).

> [!NOTE]
> See [Differences](#differences) for what is missing or different.
>
> **Limits:** Only the encodings that `-l` lists are here, which are those of Debian's program. Any other name is refused as not supported.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Encodings](#encodings) · [East Asian encodings](#east-asian-encodings) · [Differences](#differences) · [Exit status](#exit-status) · [Related](#related)

## Examples

Turn a file from Windows into UTF-8.

```sh
iconv -f WINDOWS-1252 -t UTF-8 -o notes.utf8 notes.txt
```

## Usage

```
iconv [-cs] [-f FROM] [-t TO] [-o OUTPUT] [FILE ...]
iconv -l
```

Read each FILE in turn, decode its bytes, and write the characters in the requested encoding. A dash or an empty list of files selects standard input. By default the result goes to standard output.

An omitted encoding, or one with only a mode such as //TRANSLIT, comes from `LC_CTYPE`. `LC_ALL` overrides that setting, and LANG supplies its default. The C locale uses ASCII.

## Options

- **`-f FROM`**, **`--from-code=FROM`**\
  Decode the input in FROM. For UTF-16, UTF-32, and UNICODE, a byte order mark at the start of a FILE sets the order. A FILE without one has the order of the FILE before it, and the first FILE is little endian then. An explicit LE or BE suffix makes any mark part of the input text.

- **`-t TO`**, **`--to-code=TO`**\
  Encode the result in TO. UTF-16, UTF-32, and UNICODE output begins with a byte order mark unless an LE or BE suffix specifies the order. Append //TRANSLIT to approximate common Latin letters and punctuation, using a question mark when no approximation is available. Append //IGNORE to drop characters that cannot be represented and report the loss at the end.

- **`-c`**\
  Continue past illegal input and unrepresentable characters without a diagnostic. The exit status still indicates lost data.

- **`-o OUTPUT`**, **`--output=OUTPUT`**\
  Write to OUTPUT, which stays as it was when a FILE cannot be opened. OUTPUT can be one of the input files: it changes after all of them were read, and it stays as it was when the conversion fails. With `-c`, an incomplete character at the end does not prevent the change. The result goes to a temporary file in TMPDIR, or `/tmp`, first. When OUTPUT cannot hold it, as on a full disk, that file is kept, and a message names it. A signal such as that of `Ctrl-C` waits until the whole result is in OUTPUT. The original loses the text in both cases. The temporary file is also used when OUTPUT holds something, and there are more than 64 files, more files than can be open at once (ulimit `-n`), or a pipe after the first one.

- **`-l`**, **`--list`**\
  List every name of every encoding, in the order of their bytes. Several names can mean one encoding. The tables are built in, and conversion uses no external modules.

- **`-s`**, **`--silent`**\
  Accepted for compatibility.

- **`--verbose`**\
  Identify inputs on standard error.

- **`-?`**, **`--help`**, **`--usage`**, **`-V`**, **`--version`**\
  Show the option summary, synopsis, or release.

## Encodings

In the sets of this section and the next, each character is that of the GNU C library, in both directions.

- **ISO-8859-1 to ISO-8859-16, and CP1250 to CP1258**\
  The sets of ISO 8859, and the code pages of Windows. In CP1255 and CP1258, a letter and the mark after it become one character where Unicode has it, and the output takes such a character apart.

- **IBM437, IBM850, IBM852, IBM855, and others**\
  The code pages of DOS and OS/2. IBM858 is IBM850 with the euro sign. CP770 to CP774 are Lithuanian and Latvian, MIK is Bulgarian, and CWI is Hungarian.

- **IBM037, IBM500, IBM1047, IBM1140, and others**\
  EBCDIC, in the code pages of many countries. A newline is byte 25. The files of a mainframe often end a line with byte 15 instead, which is U+0085.

- **MACINTOSH, MAC-CENTRALEUROPE, MAC-CYRILLIC, and MAC-IS**\
  The sets of the Macintosh before Mac OS X.

- **KOI8-R, KOI8-U, KOI8-RU, KOI8-T, PT154, and RK1048**\
  Russian, Ukrainian, Belarusian, Tajik, and Kazakh.

- **TIS-620, VISCII, and TCVN**\
  Thai and Vietnamese. TCVN puts letters and marks together as CP1258 does.

- **CP1046, IBM420, IBM864, IBM868, CP1097, ISIRI-3342, and others**\
  Arabic, Urdu, and Persian. Some of them have a byte for each form of a letter. That form is the character here too, not the letter.

- **ARMSCII-8, GEORGIAN-PS, GEORGIAN-ACADEMY, IBM1133, CP1137, and BRF**\
  Armenian, Georgian, Lao, Hindi, and Braille.

- **`ISO_6937`, `ISO_6937-2`, T.61, and `ANSI_X3.110`**\
  Teletext, digital television, and old certificates. An accent comes before its letter, and the two are one character.

- **ISO646-DE, ISO646-FR, ISO646-JP, and others**\
  The national variants of ASCII, which have letters in place of some signs.

- **UTF-7 and UTF-7-IMAP**\
  Unicode in the characters of ASCII, for mail, and for the names of mailboxes.

- **UCS-2, UCS-2BE, and UNICODE**\
  Two bytes for each character up to U+FFFF. UCS-2 is little endian and has no mark.

## East Asian encodings

- **`Shift_JIS`, CP932, EUC-JP, EUC-JP-MS, and ISO-2022-JP**\
  Japanese. In `Shift_JIS` the bytes of a backslash and a tilde are a yen sign and an overline. CP932, also called Windows-31J, keeps the two, and adds characters of NEC and IBM. EUC-JP has JIS X 0212 too, and EUC-JP-MS has both the additions and the private characters of CP932.

- **GB2312, GBK, and GB18030**\
  Simplified Chinese. GB2312 is also called EUC-CN, and GBK is also called CP936. GB18030 has every character of Unicode.

- **Big5, Big5-HKSCS, and EUC-TW**\
  Traditional Chinese. CP950 is a name of Big5. Big5-HKSCS has the characters of Hong Kong, and four of its codes stand for two characters each.

- **EUC-KR, CP949, JOHAB, and ISO-2022-KR**\
  Korean. CP949, also called UHC, adds the other syllables of modern Hangul. JOHAB builds each syllable from the numbers of its letters.

- **EUC-JISX0213, `Shift_JISX0213`, and ISO-2022-JP-3**\
  Japanese, with the characters of JIS X 0213:2004. Some of its codes stand for a letter and a mark.

- **`ISO-2022-JP-2`**\
  Text of several languages in seven bits, by RFC 1554: the sets of ISO-2022-JP, JIS X 0212, GB 2312, KS X 1001, and the upper halves of ISO 8859-1 and ISO 8859-7. Where more than one set has a character, the language tags of Unicode in the text choose between them.

- **ISO-2022-CN and ISO-2022-CN-EXT**\
  Chinese in seven bits, by RFC 1922: GB 2312 and the planes 1 and 2 of CNS 11643. The second one adds ISO-IR-165 and the planes 3 to 7.

- **`TSCII`**\
  Tamil, in the order in which it is written. A vowel sign that stands on the left of its letter comes before it.

### EBCDIC with characters of two bytes

SO and SI, the bytes 0E and 0F, stand around the characters of two bytes. IBM930, IBM939, IBM1390, and IBM1399 are Japanese, IBM933 and IBM1364 are Korean, IBM935 and IBM1388 are simplified Chinese, and IBM937 and IBM1371 are traditional Chinese. IBM932 and IBM943 are IBM's pages for `Shift_JIS` on a personal computer, with no SO and SI.

UTF-7, Big5-HKSCS, TSCII, the sets of JIS X 0213, those of EBCDIC with two bytes, and those that start with ISO-2022 depend on what came before. The state goes on from one FILE to the next, and the output returns to ASCII at its end.

## Differences

In these places this differs from the iconv of the GNU C library:

- With `-c`, bytes that are no character in CP932 or UCS-2BE count as lost data, as they do in the other encodings. There the exit status is zero.
- A number above U+10FFFF in UCS-4 or UTF-8, such as the bytes F5 93 A2 9A, is no character, and the exit status is 1. There it passes from UCS-4 to UCS-4 and to some other sets, and from UTF-8 to UTF-8, UCS-4, and `WCHAR_T`, with status zero.
- With `-c`, a letter and a mark in CP1255 or CP1258 stay two characters when a byte between them is dropped. There they become one.
- When the character after an escape sequence of ISO-2022-JP cannot be written, the position in the message is that of the character. There it is that of the escape sequence.
- In EUC-JP-MS, byte 8E before one of E0 to FF is no character. There the two are U+FFFD.
- Half of a character above U+FFFF in UTF-7 is refused at the byte that shows it. There the position differs.
- Input in UTF-7 that ends inside a character is reported, and the exit status is 1. There the character is dropped with status zero.
- With //TRANSLIT, a question mark in a national variant of ASCII does not change the exit status, as in the other encodings. There it is 1.
- With //TRANSLIT, the output in ISO-2022-KR has its header once. There the header can come again before a replacement.
- With //TRANSLIT, a replacement in ISO-2022-JP has its escape sequence. There it can be missing, which makes other characters of the text after it.
- With //TRANSLIT, the tag characters of Unicode are left out in ISO-2022-JP, as in the other encodings. There each is a question mark.
- When the second character of a pair in Big5-HKSCS cannot be written, the position in the message is that of the pair. There it is the one after it.
- In UTF-16 and UTF-32 the mark of each FILE sets its order. There only that of the first FILE does, and a FILE in the other order becomes other characters.
- In ISO-2022-CN and ISO-2022-CN-EXT, SS2 or SS3 is before each character of the sets that they lead to, and SO comes again after a new designation, as RFC 1922 describes. There the bytes differ.
- In TSCII, the vowel sign on the left of a cluster such as SRI is before its first letter. There it is before the last one.
- With //IGNORE, a long text is converted to its end before the loss is reported. There the conversion can stop within the first few kilobytes, and the rest is lost.

## Exit status

Zero indicates success. Failure includes an incomplete character at end of input and a conversion that discarded data.

## Related

[locale(1)](locale.md), [localedef(1)](localedef.md)

[Manual page](../../userland/man/pages/man1/iconv.1) · [All commands](README.md)
