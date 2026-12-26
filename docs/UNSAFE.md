# What the unsafe code rests on

Wonderland's commands are Rust, and the compiler refuses `unsafe` in every crate but one,
[`userland/crates/bu-sys`](../userland/crates/bu-sys). That crate talks to the operating
system, holds two allocators, and has the vector code of a few hot loops. This page is for a
reader who takes none of it on trust. It lists what has to be true for that code to be sound,
says how each statement is backed, and shows how to check it.

## What is claimed

Each use of `unsafe` begins its comment with the claims that it rests on:

```rust
// SAFETY: [A5] the call writes at most the length of the exclusive buffer.
```

- An **axiom** (A) is about the world outside our code: a system call, a C library, a
  processor, or Rust itself. It names the document that says so.
- A **promise** (P) is an axiom about Breenix, the operating system that is developed beside
  Wonderland. It names the places in Breenix's source that keep it.
- An **invariant** (I) is something that our own code keeps true. It names the one place that
  owns the state, and every place that could break it, safe code included.
- `[local]` means that the reason is a few lines away and rests on nothing in the list, and
  `[caller]` that a function's own `# Safety` section asks for it.

Each claim is backed in one of three ways:

- **proved**: a tool tried every case within the bounds that the claim gives;
- **tested**: the test that the claim names fails when the claim is false for what the test
  does;
- **argued**: somebody read the document and our code, and nothing more.

A use counts by its weakest claim. One that compiles for four systems counts four times,
because a call can keep its word on one system and break it on another. A test on one system
says nothing about the others.

## What is not claimed

- Nobody has shown that this code is safe. A tag shows that the bookkeeping is complete. It
  does not show that the claim is true, or that it is the right one.
- Most uses rest on at least one claim that is only argued. For most calls, that is the manual:
  we did not read the source of any system but Breenix.
- Silence is the weakest promise. No manual says that a call keeps none of the addresses that it
  was given, for example. We take it that a call which did would say so.
- FreeBSD's headers were compared, and the code compiles for it. No test of this page ran on it.
- Breenix's promises were read in its source. Its tests are its own, and this repository does
  not run them.
- The checks know the calls that a use makes by their names. A call through a pointer, or a
  wrong length in the right call, is for a reader to find.
- Vector code is proved nowhere. Miri runs it for x86-64 without AVX2. The ARM64 code and the
  wide loops only have ordinary tests.
- A constant under a name of our own that the header check does not know is not compared.

## The versions

The systems below are not ours, and they change. For a later version, run the same checks
again.

| System | What was compared or run |
|---|---|
| macOS | the headers of the macOS 27.3 SDK for both processors; the tests on macOS 27.3.1, ARM64 |
| Linux with glibc | the headers of Debian 13: glibc 2.41-12+deb13u6 and Linux 6.12.122, for both processors; the tests with that glibc on ARM64 |
| Linux with musl | the headers of musl 1.2.5 and Linux 4.19.88, for both processors; the tests on ARM64 |
| the kernel under both | the tests ran in a container, so 7.0.14-linuxkit answered, and not Debian's kernel |
| FreeBSD | the headers of 15.2-RELEASE for both processors, and the manual pages of 15.0; nothing ran |
| Breenix | the source at `f09b8dfdc007aab84e133a83294f19369bda80ec`, and the headers that it has |

## How to check it

`docs/unsafe-claims.toml` holds the claims, with each call that an axiom speaks of: what it
reads, what it writes, what it returns, and the page that says so. The list below is written
from that file and the source.

- `python3 scripts/check.py policy` reads the source as each of the four systems compiles it,
  on both processors, whichever machine this is. It fails when a use has no claim, when a claim
  says nothing about a system that compiles the use, when a C function belongs to no claim, when
  a use calls a function and does not name its claim, when nothing uses a claim, when a test or
  a place that a claim names is gone, and when this page is out of date.
- `python3 tests/unsafe_headers_test.py` compares the functions, records, and constants with this
  machine's headers, and says at its top how to compare them with those of another system.
- `cargo test -p bu-sys --test guard`, in `userland`, makes the calls themselves. Each buffer has
  guard bytes after it, or ends where a closed page begins, and the edge sizes and refused calls
  are among them.
- `cargo kani -p bu-sys --harness NAME` runs the proofs in `src/hoard/proofs.rs`, each in less
  than a minute.
- `cargo +nightly miri test -p bu-sys --lib blocks_stay_apart`, with
  `MIRIFLAGS=-Zmiri-ignore-leaks`, runs the allocators' tests in Miri in four minutes. One of the
  two allocators gives nothing back, on purpose. `--test vectors` does it for the vector code, with
  `RUSTFLAGS="-Ctarget-feature=+aes,+pclmulqdq,+ssse3,+sha,+sse4.1"` for x86-64.

To change the unsafe code, give a new use the claims that it rests on, or write a new claim. A
number is never used again. Then run `python3 scripts/check.py unsafe --write`.

## The claims

<!-- claims: written by `python3 scripts/check.py unsafe --write` -->

| | macOS | Linux | FreeBSD | Breenix |
|---|---:|---:|---:|---:|
| Uses of unsafe | 478 | 464 | 429 | 332 |
| of these, only in tests and proofs | 67 | 61 | 65 | 25 |
| Uses with a local reason only | 75 | 68 | 66 | 44 |
| Uses whose claims are all tested | 98 | 90 | 28 | 13 |
| Uses whose claims are all tested, and one at least proved | 4 | 4 | 4 | 4 |
| Uses with a claim that is only argued | 301 | 302 | 331 | 271 |
| Axioms used | 46 | 42 | 41 | 33 |
| Invariants used | 20 | 18 | 18 | 14 |
| Functions that ask something of their callers | 25 | 23 | 23 | 17 |

### Axioms

**A1.** Each C function and record that bu-sys declares has the types, sizes, and offsets that
the system's headers give it, and a constant has the value of the header's constant of that
name.

- macOS, Linux, and FreeBSD: the headers that tests/unsafe_headers_test.py names. *Tested:
  tests/unsafe_headers_test.py.*
- Breenix: see P1.

**A2.** A call whose arguments are only numbers, or null, changes no byte of the memory of the
process that makes it.

- macOS, Linux, and FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P2.

**A3.** A call that takes a name reads it up to its first NUL, writes none of it, and keeps no
address of it.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested: guard::names,
  for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P3.

**A4.** A call that takes bytes with their number, or one record, reads no byte after them,
writes none of them, and keeps no address of them.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested: guard::input,
  for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P3.

**A5.** A call that fills a buffer writes no byte after the length that it was given, and a
result that counts bytes counts bytes that it wrote.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested: guard::fill,
  for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P4.

**A6.** A call that reads a clock or a timer writes one record of its type and no more, and
fills it when it succeeds.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested:
  guard::records, for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P5.

**A7.** A call that describes a file or a volume writes one record of its type and no more, and
fills it when it succeeds.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested:
  guard::records, for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P5.

**A8.** A call that describes a process, its limits, or its locks writes one record of its type
and no more, and fills it when it succeeds.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested:
  guard::records, for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P5.

**A9.** A call that changes or reads signals writes one signal set, action, or list of events
of its type and no more.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested: guard::waits,
  for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P5.

**A10.** A call that waits for descriptors or receives data writes only the records, sets,
times, and buffers that it was given, each within its length.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested: guard::waits,
  for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P5.

**A11.** A call that reads the state of a terminal writes one record of its type and no more.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested: guard::waits,
  for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P5.

**A12.** A call that reads the state of a System V object or a message queue writes one record
of its type and no more.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested: guard::queues,
  for some of these calls.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P5.

**A13.** uname writes one utsname and no more, and every field of it holds a NUL.

- macOS and Linux: uname(3), DESCRIPTION. *Tested: guard::records.*
- FreeBSD: uname(3), DESCRIPTION. *Argued.*
- Breenix: see P5.

**A14.** A lookup of an account writes one record and at most the buffer's length, and every
string of a record that it found lies in that buffer.

- macOS and Linux: the page of each call, DESCRIPTION and RETURN VALUE. *Tested:
  guard::accounts.*
- FreeBSD: the page of each call, DESCRIPTION and RETURN VALUE. *Argued.*

**A15.** The record that getpwent or getgrent gives, with its strings, stays unchanged until
the next call of the same family in the process.

- macOS, Linux, and FreeBSD: getpwent(3) and getgrent(3); POSIX.1-2024 XSH getpwent and
  getgrent, APPLICATION USAGE. *Argued.*

**A16.** The record that getutxent gives stays unchanged until the next call of its family in
the process, and getlastlogx writes one record.

- macOS and FreeBSD: getutxent(3) and endutxent(3), DESCRIPTION. *Argued.*
- macOS: endutxent(3), DESCRIPTION. *Argued.*

**A17.** The list of mounted volumes has as many records as the call returns, and stays until
the next call on FreeBSD, and until free on macOS.

- macOS: getmntinfo(3), DESCRIPTION. *Argued.*
- FreeBSD: getmntinfo(3), DESCRIPTION and BUGS. *Argued.*

**A18.** A list from getaddrinfo or getifaddrs, with all that its records point to, stays
unchanged until it is freed, and ends in a null pointer.

- macOS, Linux, and FreeBSD: getaddrinfo(3) and getifaddrs(3), DESCRIPTION. *Argued.*

**A19.** gai_strerror gives a string with a NUL at its end that lasts as long as the process.

- macOS, Linux, and FreeBSD: gai_strerror(3); POSIX.1-2024 XSH gai_strerror. *Argued.*

**A20.** The entry that readdir gives stays unchanged until the next readdir on the same
stream, or its closedir, and its name ends in a NUL.

- macOS, Linux, and FreeBSD: readdir(3) or directory(3); POSIX.1-2024 XSH readdir. *Argued.*

**A21.** The access list calls take and give lists that live until acl_free, and
acl_copy_ext_native writes at most the length that it was given.

- macOS: acl(3), and the page of each call. *Argued.*

**A22.** A symbol of a loaded library stays at its address, and crypt_r writes only its data
record and gives a string inside it.

- macOS: dlopen(3) and dlsym(3); the library is never closed. *Argued.*
- Linux: crypt_r(3), DESCRIPTION. *Argued.*
- Breenix: see P1.

**A23.** The functions of Security and CoreFoundation keep the Create Rule: what a Create or
Copy function gives is live until CFRelease, and any thread may use it.

- macOS: Memory Management Programming Guide for Core Foundation, Ownership Policy; the headers
  of both frameworks. *Argued.*

**A24.** The Mach host calls write at most the count that they were given, and the list that
host_processor_info gives is mapped until vm_deallocate.

- macOS: the headers of <mach/mach.h>. *Argued.*

**A25.** The number that such a call returns names a descriptor that was not open before, so
nothing else owns it.

- macOS, Linux, and FreeBSD: the page of each call; POSIX.1-2024 XSH 2.6 File Descriptor
  Allocation. *Argued.*
- Breenix: see P7.

**A26.** The address that sem_open gives stays good until sem_close.

- macOS: sem_open(2), DESCRIPTION. *Argued.*
- FreeBSD: sem_open(3), DESCRIPTION. *Argued.*

**A27.** fork copies the calling thread alone, and in a process with one thread the child may
do whatever the parent may.

- macOS, Linux, and FreeBSD: fork(2); POSIX.1-2024 XSH fork, DESCRIPTION. *Argued.*
- Breenix: see P8.

**A28.** clone with SIGCHLD and namespace flags, and without CLONE_VM, gives the child a copy
of the memory, as fork does.

- Linux: clone(2), DESCRIPTION and C library/kernel differences. *Argued.*

**A29.** Between fork and exec, the child of a process with several threads may make the calls
that are async-signal-safe, and system calls by number.

- macOS, Linux, and FreeBSD: std::os::unix::process::CommandExt::pre_exec; POSIX.1-2024 XSH
  2.4.3; signal-safety(7) or sigaction(2). *Argued.*
- Breenix: see P8.

**A30.** execve reads the path and two lists of strings that each end in a null pointer, and
returns only when it fails, with the memory as it was.

- macOS, Linux, and FreeBSD: execve(2), DESCRIPTION and RETURN VALUE. *Argued.*
- Breenix: see P8.

**A31.** posix_spawn reads its attributes and two lists of strings, and keeps no address after
it returns.

- macOS, Linux, and FreeBSD: posix_spawn(2) or (3), and the pages of its attributes. *Argued.*

**A32.** atexit keeps the address of a function, and calls it once with the C calling
convention when the process exits.

- macOS, Linux, and FreeBSD: atexit(3), DESCRIPTION. *Argued.*
- Breenix: see P1.

**A33.** A handler that was installed with SA_SIGINFO gets the address of a siginfo_t that is
readable for its whole size while the handler runs.

- macOS, Linux, and FreeBSD: sigaction(2); POSIX.1-2024 XSH 2.4.3. *Argued.*
- Breenix: see P10.

**A34.** openlog keeps the address of the tag, no document says until when, and syslog reads
the tag, its format, and the strings that the format names.

- macOS: syslog(3); POSIX.1-2024 XSH closelog. *Argued.*

**A35.** setproctitle reads a format and the strings that it names, and keeps none of their
addresses.

- FreeBSD: setproctitle(3), DESCRIPTION. *Argued.*

**A36.** A successful mmap gives readable pages of the length that was asked for, which stay
until munmap and which nothing else in the process uses.

- macOS, Linux, and FreeBSD: mmap(2) and munmap(2), DESCRIPTION. *Argued.*
- Breenix: see P11.

**A37.** mincore writes one byte for each page of the system that the range touches, and no
more.

- macOS and Linux: mincore(2), DESCRIPTION. *Tested: guard::residency.*
- FreeBSD: mincore(2), DESCRIPTION. *Argued.*
- Breenix: see P11.

**A38.** The values of the auxiliary vector stay good as long as the process, and AT_EXECFN and
AT_RANDOM are addresses of a string and of 16 bytes.

- Linux: getauxval(3), DESCRIPTION. *Argued.*
- Breenix: see P9.

**A39.** The C library gives the address of an int that is this thread's errno and lasts as
long as the thread.

- macOS and FreeBSD: intro(2), and <errno.h>. *Argued.*
- Linux: errno(3). *Argued.*
- Breenix: see P1.

**A40.** _NSGetArgv gives the address of main's argv, whose strings the program may change as
long as it runs.

- macOS: <crt_externs.h>; ISO C 5.1.2.2.1. *Argued.*

**A41.** Each request to a file, disk, namespace, or USB device reads and writes only the
record that its header names, and what that record points to.

- macOS and FreeBSD: tty(4), for FIONREAD; I1 for every other request. *Argued.*
- Linux: the page or the header of each request. *Argued.*
- Breenix: see P6.

**A42.** Each request to a hardware clock or a watchdog reads and writes only the record that
its header names.

- macOS and FreeBSD: see I1.
- Linux: rtc(4); the kernel's watchdog-api document. *Argued.*
- Breenix: see P6.

**A43.** Each request to a console, a keyboard, a font, or a frame buffer reads and writes only
the record that its header names, and what that record points to.

- Linux: ioctl_console(2); the kernel's framebuffer document. *Argued.*
- Breenix: see P6.

**A44.** Each request to a network interface reads and writes only the record that its header
names, and what that record points to.

- macOS and FreeBSD: see I1.
- Linux: netdevice(7), arp(7), ipv6(7), and <linux/if_tun.h>. *Argued.*
- Breenix: see P6.

**A45.** The dynamic linker or the C library's start code calls each function of the section
that bu-sys names, once, before main and before a second thread.

- macOS: dyld(1); mach-o/loader.h, S_MOD_INIT_FUNC_POINTERS. *Tested: process_and_descriptors.*
- Linux: System V gABI, Initialization and Termination Functions. *Tested:
  process_and_descriptors.*
- FreeBSD: System V gABI, Initialization and Termination Functions. *Argued.*
- Breenix: see P13.

**A46.** Rust's System allocator gives, resizes, and frees blocks as the GlobalAlloc trait
says, and from any thread.

- macOS, Linux, FreeBSD, and Breenix: std::alloc::System and core::alloc::GlobalAlloc, Safety.
  *Argued.*

**A47.** A function whose only demand is a target feature is defined on a processor that has
the feature.

- macOS, Linux, FreeBSD, and Breenix: The Rust Reference, the target_feature attribute;
  core::arch. *Argued.*

**A48.** An unaligned vector load or store touches exactly the 16 or 32 bytes at its address,
and needs no alignment.

- macOS, Linux, FreeBSD, and Breenix: Intel Intrinsics Guide, loadu and storeu; Arm C Language
  Extensions, vld1q and vst1q. *Tested by Miri: vectors::what_is_sealed_opens, for x86-64
  without AVX2.*

**A49.** A prefetch never faults, whatever its address is.

- macOS, Linux, FreeBSD, and Breenix: Intel SDM volume 2, PREFETCHh; Arm Architecture Reference
  Manual, PRFM. *Argued.*

**A50.** Every x86-64 processor has CPUID, and it changes no memory.

- macOS, Linux, FreeBSD, and Breenix: Intel SDM volume 2, CPUID; AMD64 Architecture
  Programmer's Manual volume 3. *Argued.*

**A51.** A program may read CTR_EL0 on this system, and the read changes nothing.

- Linux: Arm Architecture Reference Manual, CTR_EL0; the kernel's cpu-feature-registers
  document. *Argued.*

**A52.** A relaxed atomic load of at most 8 aligned bytes from memory that is only readable is
defined.

- Breenix: core::sync::atomic, Atomic accesses to read-only memory. *Argued.*

### Promises that Breenix must keep

**P1.** libbreenix-libc defines each C function that bu-sys declares for Breenix with the same
arguments, results, and records, which are those of Linux.

- Kept in `libs/libbreenix-libc/src/lib.rs` and `libs/libbreenix-libc/include`.
- *Tested: tests/unsafe_headers_test.py, for what its headers have.*

**P2.** A system call whose arguments are only numbers, or null, changes no byte of the memory
of the process that makes it.

- Kept in `kernel/src/syscall/userptr.rs::write_user_bytes`.
- *Argued.*

**P3.** A system call reads a name up to its NUL and a buffer up to its length, writes none of
it, and keeps no address of it.

- Kept in `kernel/src/syscall/userptr.rs::copy_cstr_from_user` and
  `kernel/src/syscall/userptr.rs::copy_from_user`.
- *Argued.*

**P4.** A system call that fills a buffer writes at most the length that it was given, and a
result that counts bytes counts bytes that it wrote.

- Kept in `kernel/src/syscall/userptr.rs::write_user_prefix` and
  `kernel/src/syscall/fs.rs::sys_getdents64`.
- *Argued.*

**P5.** A record that a system call writes has the size and the offsets that Linux gives it on
the same processor.

- Kept in `kernel/src/syscall/userptr.rs::copy_to_user`, `kernel/src/syscall/fs.rs::sys_fstat`,
  and `kernel/src/syscall/handlers.rs::sys_select`.
- *Argued.*

**P6.** An ioctl request writes no more than the record that Linux's header gives it, and one
that the kernel lacks fails and touches no memory.

- Kept in `kernel/src/syscall/ioctl.rs::sys_ioctl` and `kernel/src/syscall/file_ioctl.rs`.
- *Argued.*

**P7.** The number that a call returns for a new descriptor names one that was not open before.

- Kept in `kernel/src/ipc/fd.rs::install_reserved`.
- *Argued.*

**P8.** fork gives the child a copy of the memory and the calling thread alone, and a call that
execve refuses leaves the memory as it was.

- Kept in `kernel/src/syscall/handlers.rs::sys_fork_with_frame` and
  `kernel/src/syscall/handlers.rs::sys_execv_with_frame`.
- *Argued.*

**P9.** The auxiliary vector has AT_BREENIX_CLOCK, or no entry of that number, and its values
stay as they are until the process ends or calls exec.

- Kept in `kernel/src/time/user_clock.rs::map`.
- *Argued.*

**P10.** A handler with SA_SIGINFO gets the address of a siginfo_t with Linux's offsets on its
own stack.

- Kept in `kernel/src/signal/delivery.rs`.
- *Argued.*

**P11.** A file mapping that the kernel grants has the length that was asked for and stays
until munmap, and mincore writes one byte for each 4,096 bytes of its range.

- Kept in `kernel/src/syscall/mmap.rs::sys_mmap` and
  `kernel/src/syscall/memory_advice.rs::sys_mincore`.
- *Argued.*

**P12.** The eighth word at AT_BREENIX_CLOCK is an aligned i64 that the kernel changes only
atomically, in a page that stays readable until the process ends or calls exec.

- Kept in `kernel/src/time/user_clock.rs::map` and
  `kernel/src/time/user_clock.rs::publish_wall`.
- *Argued.*

**P13.** The start code of libbreenix-libc calls each function of
__breenix_preinit_array_start, once, before main and before a second thread.

- Kept in `libs/libbreenix-libc/src/crt.rs::run_main`.
- *Argued.*

### Invariants

**I1.** On macOS and FreeBSD, `call` and `calls::ioctl` make no system call and touch no
argument.

- Kept by calls.rs. State: `call`.
- What could break it: `calls.rs::call` and `calls.rs::ioctl`.
- *Argued.*

**I2.** Each block of a list is free, has the layout of the list's size, and is on one list
once.

- Kept by heap.rs. State: `LISTS`.
- What could break it: `heap.rs::put`, `heap.rs::take`, and `heap.rs::drop`.
- *Tested by Miri: heap::blocks_stay_apart, and Kani tried every layout for
  a_size_covers_what_was_asked.*

**I3.** The bytes from `rest` to `rest + left` are the end of a piece that nobody has, and a
multiple of STEP, and each listed block is free and as large as its size.

- Kept by hoard.rs. State: `BLOCKS`.
- What could break it: `hoard.rs::put`, `hoard.rs::take`, `hoard.rs::cut`, and
  `hoard.rs::piece`.
- *Proved: a_block_is_cut_from_a_piece, for one take with every rest of 0 to 1,024 bytes, and
  by Miri for blocks_stay_apart.*

**I4.** Whoever touches PATHS has moved STATE away from IDLE, and nobody else touches it until
STATE is IDLE again.

- Kept by scratch.rs. State: `PATHS` and `STATE`.
- What could break it: `scratch.rs::edit`, `scratch.rs::terminate`, and `scratch.rs::drop`.
- *Argued.*

**I5.** Only the kernel calls a handler that reads a siginfo_t, and only after it was installed
with SA_SIGINFO.

- Kept by types.rs. State: `Handler`.
- What could break it: `types.rs::to_system`, `handlers.rs`, and `signal.rs`.
- *Argued.*

**I6.** The address of a handler that bu-sys installs is that of an `extern "C"` function of
the type that its flags say, or a number of the system.

- Kept by types.rs. State: `Handler`.
- What could break it: `types.rs`, `os/signals.rs`, and `os/posix/notifications.rs`.
- *Argued.*

**I7.** The program has no second thread when it calls `conceal`, so nobody reads the arguments
while they change.

- Kept by callers of conceal.rs::conceal. State: `the arguments of the process`.
- What could break it: `userland/curl/src/options.rs`.
- *Argued.*

**I8.** A value that shows a feature exists only where the processor was asked for that
feature.

- Kept by aes.rs. State: `Keys`, `folds_with`, and `is_newer`.
- What could break it: `aes.rs::ready`, `aes.rs::new`, `cpu.rs::folds_with`, and
  `newer.rs::is_newer`.
- *Argued.*

**I9.** The record that a caller gives to a console request is as long as the request's record,
and what it points to outlives the call.

- Kept by callers of console/mod.rs::request. State: `the record's length`.
- What could break it: `console/mod.rs`, `console/frame.rs`, and `console/speaker.rs`.
- *Argued.*

**I10.** The record that a caller gives to a network request is as long as the request's
record, and what it points to outlives the call.

- Kept by callers of netcfg/linux.rs::ioctl. State: `the record's length`.
- What could break it: `netcfg/mod.rs`.
- *Argued.*

**I11.** The request that a caller gives to `request` is one of the four for tunnels, whose
record is the one that it builds.

- Kept by callers of tunnel.rs::request. State: `request`.
- What could break it: `tunnel.rs::request` and `tunnel.rs::Change`.
- *Argued.*

**I12.** Each operation that a caller gives to `attribute` takes numbers alone.

- Kept by callers of privilege.rs::attribute. State: `operation`.
- What could break it: `privilege.rs`.
- *Argued.*

**I13.** The type of each `Request` is the record of its number.

- Kept by storage.rs. State: `Request`.
- What could break it: `storage.rs::FS_IOC_FIEMAP`, `storage.rs::BLKPG`, and
  `storage.rs::Request`.
- *Argued.*

**I14.** The record that a caller gives to `lock_query` is a flock of its system, which holds
only integers.

- Kept by callers of procinfo/mod.rs. State: `the type of the record`.
- What could break it: `procinfo/macos.rs`, `procinfo/breenix.rs`, and `procinfo/freebsd.rs`.
- *Argued.*

**I15.** No caller names a socket option whose value holds an address.

- Kept by callers of socket.rs::set_bytes. State: `option`.
- What could break it: `icmp.rs`, `icmp6.rs`, `udp.rs`, `netcfg/linux.rs`,
  `userland/socat/src/socket.rs`, and `userland/crates/bu-inet/src/echo/session.rs`.
- *Argued.*

**I16.** No open file, socket, or directory of the process is used after `close_from` has
closed its descriptor.

- Kept by callers of accounts/session.rs::close_from. State: `the descriptors from lowest up`.
- What could break it: `userland/crates/bu-holds/src/patience.rs`,
  `userland/crates/bu-shell/src/redirect.rs`, `userland/logsave/src/lib.rs`,
  `userland/lsfd/src/lib.rs`, `userland/lsof/src/lib.rs`, `userland/sshd/src/command.rs`,
  `userland/sshd/src/session.rs`, `userland/sudo/src/askpass.rs`, `userland/sudo/src/lib.rs`,
  and `userland/sudo/src/notice.rs`.
- *Argued.*

**I17.** The number that a caller gives to `close` or `replace` belongs to no value that closes
it, or is one of the three standard ones.

- Kept by callers of shell.rs::replace. State: `the descriptors by their numbers`.
- What could break it: `shell.rs::close`, `shell.rs::replace`,
  `userland/crates/bu-shell/src/shell.rs`, `userland/crates/bu-login/src/launch.rs`,
  `userland/crates/bu-login/src/job.rs`, `userland/sudo/src/lib.rs`, and
  `userland/socat/src/lib.rs`.
- *Argued.*

**I18.** A process that calls `fork` has one thread, or its child only makes async-signal-safe
calls until it calls exec or ends.

- Kept by callers of shell.rs::fork. State: `the threads of the process`.
- What could break it: `userland/crates/bu-shell/src/shell.rs`,
  `userland/crates/bu-login/src/launch.rs`, `userland/crates/bu-shadow/src/cleanup.rs`,
  `userland/ftpd/src/login.rs`, `userland/sudo/src/lib.rs`, `userland/socat/src/lib.rs`, and
  `userland/sshd/src/session.rs`.
- *Argued.*

**I19.** The tag that openlog holds lives until the next openlog has replaced it.

- Kept by os/posix.rs. State: `LOG`.
- What could break it: `os/posix.rs::system_log`.
- *Tested: the_library_never_holds_a_freed_tag.*

**I20.** One thread at a time goes through the accounts with getpwent or getgrent, and copies
each record before the next call.

- Kept by os/posix/identity.rs. State: `LISTING`.
- What could break it: `os/posix/identity.rs::all_users` and
  `os/posix/identity.rs::all_groups`.
- *Argued.*

**I21.** One thread at a time reads the list of mounted volumes, and copies it before it lets
go of the lock.

- Kept by os/posix/filesystem.rs. State: `LOCK`.
- What could break it: `os/posix/filesystem.rs`.
- *Argued.*

**I22.** One thread at a time goes through the login records, and copies each one before the
next call.

- Kept by utmpx.rs. State: `LOCK`.
- What could break it: `utmpx.rs`.
- *Argued.*

**I23.** The function that runs before main only makes calls that need nothing of Rust's
runtime, and writes only atomic numbers.

- Kept by stdio.rs. State: `PIPE_ACTION` and `CLOSED`.
- What could break it: `stdio.rs::snapshot`.
- *Tested: process_and_descriptors.*
<!-- claims: end -->
