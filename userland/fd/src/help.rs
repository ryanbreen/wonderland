//! What --help says.
pub const TEXT: &str = "\
Usage: fd [OPTION]... [PATTERN [PATH...]]
Show the files and folders below each PATH, or below the current folder, whose
names PATTERN matches somewhere. Hidden files and those that .gitignore and its
relatives name are passed over. A pattern with a capital letter minds the case.

What PATTERN is:
      --regex                a regular expression (the default)
  -g, --glob                 a glob, for the whole name
  -F, --fixed-strings        plain text; also --literal
      --and=PATTERN          another pattern that has to match as well
  -i, --ignore-case          letters match in either case
  -s, --case-sensitive       letters match only as they are
  -p, --full-path            match against the whole absolute path

Where to look:
  -H, --hidden               take in hidden files and folders
  -I, --no-ignore            read none of the files that name what is ignored
      --no-ignore-vcs        not .gitignore and what else belongs to git
      --no-ignore-parent     not those of the folders above
      --no-global-ignore-file
                             not the user's own file, fd/ignore in the settings
      --no-require-git       heed .gitignore outside a repository too
  -u, --unrestricted         the same as -H -I
      --ignore-file=FILE     read what is ignored from FILE too
  -E, --exclude=GLOB         pass over what matches GLOB
  -L, --follow               follow links
      --one-file-system      stay on the file system of each PATH; also --xdev
                             and --mount
  -d, --max-depth=N          go no more than N folders down
      --min-depth=N          show nothing that is less than N folders down
      --exact-depth=N        show only what is N folders down
      --prune                do not look into a folder that matches
      --base-directory=DIR   start in DIR and not in the current folder
      --search-path=PATH     look here; in place of PATH, and more than once

What to show:
  -t, --type=TYPE            f or file, d or directory, l or symlink, s or socket,
                             p or pipe, b or block-device, c or char-device,
                             x or executable, e or empty; more than one goes too
  -e, --extension=EXT        names that end with a dot and EXT
  -S, --size=SIZE            files of SIZE; +SIZE is at least, -SIZE at most. A
                             unit has to follow: b, k, m, g, t, or ki, mi, gi, ti
      --changed-within=TIME  changed after TIME: a length such as 2weeks or
                             \"1h 30min\", a date, a date with a time, or @SECONDS
      --changed-before=TIME  changed before TIME
  -o, --owner=USER:GROUP     of this owner and this group, by name or number, each
                             of which can be left out or have a ! for not

What to do with it:
  -x, --exec COMMAND [;]     run COMMAND for each, many at once
  -X, --exec-batch COMMAND [;]
                             run COMMAND once with all
      --batch-size=N         no more than N in one run of -X
  -l, --list-details         run ls -l for all
      --format=TEXT          show TEXT for each
In COMMAND and TEXT, {} is the path, {/} the name, {//} the folder, {.} the path
without the extension, and {/.} the name without it. {{ and }} are braces. The
path goes to the end of a COMMAND that has none of them.

How to show it:
  -a, --absolute-path        show absolute paths; --relative-path takes it back
  -0, --print0               end each with a NUL and not with an LF
  -c, --color=WHEN           auto, always, or never, with the colors of LS_COLORS
      --strip-cwd-prefix[=WHEN]
                             show ./ before what is in the current folder: auto
                             (with -0, -x, -X, and -l), always leave it out, or
                             never
      --path-separator=TEXT  put this in the place of each slash
      --max-results=N        stop after N
  -1, --max-one-result       stop after one
  -q, --quiet                show nothing, and exit with 0 only if there is one
      --show-errors          tell which folders cannot be read
  -j, --threads=N            work with N threads
      --max-buffer-time=MS   sort what is found in so many milliseconds
  -h, --help                 show this help
  -V, --version              show the version

The options --no-hidden, --ignore, --ignore-vcs, --require-git, and --no-follow
take others back. --hyperlink and --gen-completions are not supported.

The status is 0 if all went well, 1 if something failed or -q found nothing, and
2 for wrong options.
";
