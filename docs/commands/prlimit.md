<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/prlimit.1. Do not edit it by hand. -->

# prlimit

Read or change resource limits.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [6 test cases](../../userland/prlimit/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
prlimit [--RESOURCE[=SOFT:HARD]] [-p PID | COMMAND [ARG]...]
```

List process limits or set them before starting COMMAND. A single value sets both limits. An empty side keeps its previous value. Use `-1` or unlimited for infinity. A short option takes its value with or without an equals sign: `-n=1024` is `-n1024`. Use `-p` to select a process, `-o` for columns, `--noheadings` to omit titles, `--raw` for space separation, and `--verbose` for changes.

## Options

```
--noheadings
-o ARG, --output ARG
-p ARG, --pid ARG
--raw
--verbose
-c[=VALUE], --core[=VALUE]
-d[=VALUE], --data[=VALUE]
-e[=VALUE], --nice[=VALUE]
-f[=VALUE], --fsize[=VALUE]
-i[=VALUE], --sigpending[=VALUE]
-l[=VALUE], --memlock[=VALUE]
-m[=VALUE], --rss[=VALUE]
-n[=VALUE], --nofile[=VALUE]
-q[=VALUE], --msgqueue[=VALUE]
-r[=VALUE], --rtprio[=VALUE]
-s[=VALUE], --stack[=VALUE]
-t[=VALUE], --cpu[=VALUE]
-u[=VALUE], --nproc[=VALUE]
-v[=VALUE], --as[=VALUE]
-x[=VALUE], --locks[=VALUE]
-y[=VALUE], --rttime[=VALUE]
-h, --help
-V, --version
```

## Where it works

Only Linux and Breenix let a process see or change the limits of another one. Elsewhere `--pid` fails, and a COMMAND still starts with the limits given.

[Manual page](../../userland/man/pages/man1/prlimit.1) · [All commands](README.md)
