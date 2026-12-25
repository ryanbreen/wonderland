<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hardlink.1. Do not edit it by hand. -->

# hardlink

Share storage between identical regular files.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [3 test cases](../../userland/hardlink/suite).

## Usage

```
hardlink [OPTIONS] FILE|DIRECTORY...
```

Work on idle trees. Compare bytes before replacing a duplicate by a hard link. By default mode, owner, group, and modification time must match. Use `-c` for content alone or `-t` to ignore timestamps. Inspect first with `-n`. Use `-q` for silence, `-v` for detail, and `-l` to list groups. Linked names share later writes.

## Options

```
-c, --content
-b ARG, --io-size ARG
-d, --respect-dir
-f, --respect-name
-F, --prioritize-trees
-i ARG, --include ARG
-l, --list-duplicates
-m, --maximize
-M, --minimize
--mount
-n, --dry-run
-o, --ignore-owner
-O, --keep-oldest
-p, --ignore-mode
-q, --quiet
-r ARG, --cache-size ARG
--reflink[=VALUE]
--skip-reflinks
--real-size
-s ARG, --minimum-size ARG
-S ARG, --maximum-size ARG
-t, --ignore-time
-v, --verbose
-x ARG, --exclude ARG
--exclude-subtree ARG
-X, --respect-xattrs
-y ARG, --method ARG
-z, --zero
-h, --help
-V, --version
```

[Manual page](../../userland/man/pages/man1/hardlink.1) · [All commands](README.md)
