# strace cases

The reference is strace 6.13 of Debian 13, whose output `tools/bcapture` recorded in its
Linux container on ARM64.

What is traced is `calls`, an example of `bu-sys`: it makes the system calls that its
arguments name, and no other ones that a case shows. So a trace holds the same
calls on every machine, and a case says itself what it traces:

```
strace -e trace=openat,read,close calls 'openat -100 "poem" 0' 'read $0 *64 64' 'close $0'
```

`$0` is the result of the first call, `*64` an address with room for 64 bytes, and
`{4:1 8:"x"}` a structure with a number of 4 bytes and a pointer to a string. The start
of [calls.rs](../../crates/bu-sys/examples/calls.rs) has the rest. Process IDs, user IDs,
and times are tokens in the goldens. `{pid}` stands for the process ID in `[pid 17]`: from the
sixth digit on, each one takes a space from those before the result, as strace keeps its column.

| Cases | What they hold |
| --- | --- |
| `reads`, `string-*`, `escapes`, `hex-*`, `errors` | Strings, where they are cut, and the errors |
| `open-flags`, `file-status`, `directory-calls`, `descriptors`, `vectors`, `arrays-cut`, `attribute-size`, `ioctls` | Files |
| `bpf*`, `performance*`, `rings`, `requests`, `processors`, `signal-events`, `disk-priority` | Structures of calls that most systems keep for root. Their results are injected, so none is really made |
| `own-names`, `descriptors-of-others` | Processes and descriptors that belong to others |
| `times`, `memory`, `limits`, `signals-masked`, `select`, `epoll` | Structures and sets |
| `addresses`, `socket-options`, `sockets`, `connect-again`, `netlink*` | Sockets. Results are injected or loopback is used, so that no case needs a network |
| `exec-*`, `raw`, `constants-verbose`, `structures-off`, `column`, `paths`, `devices`, `dumps`, `dumps-messages`, `times-*` | The options for how a value or a line looks |
| `class-file`, `expression`, `old-names`, `other-size`, `path-only`, `only-*`, `call-limit*`, `quiet-exit` | The options for what is shown |
| `fault*`, `made-up-result`, `poke`, `signal*` | Changed calls, and signals |
| `children*`, `child-ends`, `threads`, `unfinished`, `filter` | Children, threads, calls that end later, and `--seccomp-bpf` |
| `counts*`, `output-*` | The tables, and where the trace goes |
| `exit-status`, `nothing-to-do`, `no-*`, `bad-*`, `both-tables`, `separate-without-file` | The exit status, and what is refused |
| `stack*`, `bad-frame-limit` | `-k`, which strace of Debian has only on other processors. Where a function is differs with every build, so `sed` takes the places out |
| `tip*`, `help`, `version` | Our own words, written by hand |

On Breenix, a program's start asks for the limit of its stack and for its signal mask. So
the first line of `limits` and `signals-masked` is another one there, in `hosts/breenix/golden`. It has no sockets for the netlink
families NETLINK_GENERIC and NETLINK_NETFILTER, so `netlink-generic` and `netlink-firewall` show text there.

macOS and FreeBSD have no ptrace(2) of this form. Only the cases about the command line
itself run there.
