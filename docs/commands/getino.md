<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/getino.1. Do not edit it by hand. -->

# getino

Print the inode number of a process's pidfd or namespace.

Compared with **util-linux 2.42.4** in all of its [16 test cases](../../userland/getino/suite).

## Examples

Print the number that stands for this process and no other.

```sh
getino -p $$
```

Print the number of a namespace of process 1.

```sh
getino --utsns 1
```

## Usage

```
getino [options] PID[:INODE]...
```

Print one inode number for each process: that of its pidfd, or that of one of its namespaces. The inode number of a pidfd is never used again while the system runs, so together with the PID it names one process for good, where the PID alone can come to name another.

With PID:INODE, getino first checks that the pidfd of the process has that inode number, and fails with "No such process" if it does not. A process that ends while getino reads its namespace fails in the same way.

## Options

- **`--pidfs`**\
  The pidfd. This is the default.

- **`--cgroupns`**\
  The cgroup namespace.

- **`--ipcns`**\
  The IPC namespace.

- **`--mntns`**\
  The mount namespace.

- **`--netns`**\
  The network namespace.

- **`--pidns`**\
  The PID namespace.

- **`--timens`**\
  The time namespace.

- **`--userns`**\
  The user namespace.

- **`--utsns`**\
  The UTS namespace.

- **`-p`**, **`--print-pid`**\
  Print the PID and a colon before each inode number, in the form that getino takes back as an operand.

- **`-h`**, **`--help`**\
  Show a summary of the options and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Notes

One option at most can choose what to print, though it can be repeated. The inode number of a pidfd, and so also PID:INODE, needs a kernel with pidfs (Linux 6.9). Reading a namespace needs permission to trace the process (ptrace(2)). A kernel without pidfds or namespaces makes getino fail with the reason that the kernel gives.

## Exit status

0 when every process was found, and 1 after the first error.

## Related

[lsns(8)](lsns.md), [nsenter(1)](nsenter.md), pidfd\_open(2), namespaces(7)

[Manual page](../../userland/man/pages/man1/getino.1) · [All commands](README.md)
