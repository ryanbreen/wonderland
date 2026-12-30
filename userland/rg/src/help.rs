//! What --help says.
pub const TEXT: &str = "\
Usage: rg [OPTION]... PATTERN [PATH]...
  or:  rg [OPTION]... -e PATTERN... [PATH]...
  or:  rg [OPTION]... -f FILE... [PATH]...
  or:  rg [OPTION]... --files [PATH]...
  or:  rg [OPTION]... --type-list
Look for lines with a match of PATTERN, in all files below each PATH, or below
the current folder. Files that .gitignore and its relatives name, hidden files,
and binary files are passed over.

What to look for:
  -e, --regexp=PATTERN       look for this; can be given more than once
  -f, --file=FILE            look for each line of FILE; - is standard input
  -F, --fixed-strings        patterns are plain texts
  -i, --ignore-case          letters match in either case
  -s, --case-sensitive       letters match only as they are (the default)
  -S, --smart-case           as -i, unless a pattern has a capital letter
  -w, --word-regexp          a match has no part of a word beside it
  -x, --line-regexp          a match is a whole line
  -v, --invert-match         look for lines without a match
  -U, --multiline            a match can go over the ends of lines
      --multiline-dotall     with -U, a . matches the end of a line too
  -P, --pcre2                patterns as Perl has them, with look-around
      --engine=ENGINE        default, pcre2, or auto: -P only where it is needed
      --auto-hybrid-regex    the same as --engine=auto
      --no-unicode           classes and case are those of ASCII alone
      --crlf                 lines may end with CR LF
      --null-data            lines end with NUL
      --stop-on-nonmatch     leave a file at the first line without a match
                             after one with a match
  -m, --max-count=N          leave a file after N lines with a match
      --regex-size-limit=N, --dfa-size-limit=N
                             read, but the bounds are fixed

Where to look:
  -g, --glob=GLOB            only files that match GLOB, or with ! before it only
                             others; the last one that matches counts
      --iglob=GLOB           the same in either case of letters
      --glob-case-insensitive
                             every -g is an --iglob
  -t, --type=TYPE            only files of TYPE
  -T, --type-not=TYPE        no files of TYPE
      --type-add=TYPE:GLOB   add a glob to a type for this run
      --type-clear=TYPE      take all globs from a type for this run
      --type-list            show the types and their globs
      --files                show the files that would be searched
  -d, --max-depth=N          go no more than N folders down
      --max-filesize=SIZE    pass over files larger than this; K, M, or G follow
      --one-file-system      stay on the file system of each PATH
  -L, --follow               follow links
  -., --hidden               search hidden files too
      --no-ignore            read none of the files that name what is ignored
      --no-ignore-dot        not .ignore and .rgignore
      --no-ignore-exclude    not .git/info/exclude
      --no-ignore-files      not those of --ignore-file
      --no-ignore-global     not the global one of git
      --no-ignore-parent     not those of the folders above
      --no-ignore-vcs        not .gitignore and what else belongs to git
      --no-require-git       heed .gitignore outside a repository too
      --ignore-file=FILE     read FILE as if it were a .gitignore
      --ignore-file-case-insensitive
                             these files match names in either case
  -u, --unrestricted         once: --no-ignore; twice: --hidden too; three
                             times: --binary too
      --binary               search binary files until the first match
  -a, --text                 search binary files as if they were text
  -E, --encoding=NAME        the files are encoded so; auto looks for a mark
                             of UTF-8 or UTF-16, and none takes bytes
  -z, --search-zip           search what is in gz, bz2, xz, lz4, lzma, br, zst,
                             and Z files
      --pre=COMMAND          search what COMMAND prints for each file
      --pre-glob=GLOB        only for files that match GLOB

What to show:
  -A, --after-context=N      N lines after each match too
  -B, --before-context=N     N lines before
  -C, --context=N            N lines before and after
      --passthru             all lines
  -o, --only-matching        only what matched, each on its own line
  -r, --replace=TEXT         TEXT for each match; $1 and ${name} are groups
  -c, --count                how many lines match in each file
      --count-matches        how many matches each file has
      --include-zero         with -c, also files without a match
  -l, --files-with-matches   only the names of files with a match
      --files-without-match  only the names of files without one
  -q, --quiet                nothing; the exit status tells
  -n, --line-number          the numbers of lines (the default on a terminal)
  -N, --no-line-number       no numbers
      --column               the column of the first match, in bytes from 1
  -b, --byte-offset          the place in the file, in bytes from 0
  -H, --with-filename        the name of the file (the default for many files)
  -I, --no-filename          no names
      --heading              names above their lines (the default on a terminal)
      --no-heading           names before each line
      --vimgrep              a line for each match, with name, number, and column
      --json                 messages in JSON, one on each line
      --stats                how much was searched and found, at the end
      --trim                 no spaces at the start of lines
  -M, --max-columns=N        not the text of lines with more than N bytes
      --max-columns-preview  but their start
  -0, --null                 a NUL after each name
      --color=WHEN           never, auto, always, or ansi
      --colors=PART:STYLE    colors for path, line, column, or match, such as
                             match:fg:magenta, line:style:bold, or path:none
  -p, --pretty               the same as --color=always --heading -n
      --context-separator=TEXT
                             what stands between lines apart (--)
      --no-context-separator nothing stands there
      --field-match-separator=TEXT, --field-context-separator=TEXT
                             what follows names and numbers (: and -)
      --path-separator=C     what stands between the parts of a name
      --sort=ORDER           by path, modified, accessed, or created; none is
                             the default and the fastest
      --sortr=ORDER          the same from the last to the first
      --no-messages          do not say which files cannot be read
      --no-ignore-messages   do not say what is wrong in ignore files

Other:
  -j, --threads=N            use N threads; 0 lets rg choose
      --line-buffered        write each line at once
      --block-buffered       write much at once
      --mmap, --no-mmap      read, but without effect
      --no-config            do not read the file of settings
      --pcre2-version        say what matches the patterns of -P
  -h, --help                 show this help
  -V, --version              show the version

Most of the long names have a no- form (or the other way round) that takes them
back. RIPGREP_CONFIG_PATH names a file with an option on each line, which are
read before the others.

The exit status is 0 if there was a match, 1 if there was none, and 2 if
something went wrong.
";
