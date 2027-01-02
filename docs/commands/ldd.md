<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ldd.1. Do not edit it by hand. -->

# ldd

Resolve shared library names without running a program.

Compared with **GNU C Library 2.41**, the version in Debian 13, in 8 of its [9 test cases](../../userland/ldd/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

List the libraries that a program needs, and where they are.

```sh
ldd /bin/ls
```

## Usage

```
ldd [OPTIONS] FILE ...
```

Read the ELF dynamic segment and follow dependencies in breadth-first order. Neither the inspected file nor its interpreter is started. A file that loads no library, or that is no program at all, is "not a dynamic executable", and the status is 1. A name containing a slash names a path directly. Other names use the applicable RPATH, `LD_LIBRARY_PATH`, and RUNPATH, then `/etc/ld.so.cache`, and then the standard library directories, as the loader does.

ldconfig(8) puts the libraries of the folders into the cache that `/etc/ld.so.conf`, and the files that it includes, name. The loader does not read those files itself. So a library in a folder that was added there is not found until ldconfig has run, by a program and by ldd. ORIGIN expands relative to the object containing the name.

## Options

- **`-v`**, **`--verbose`**\
  After the dependency list, group version requirements by requesting object. Each row names a library, the required version, and the file providing it. An unresolved requirement appears as not found.

- **`-d`**, **`--data-relocs`**\
  Process the data relocations, and name each symbol that no library has.

- **`-r`**, **`--function-relocs`**\
  Process the data and the function relocations.

- **`-u`**, **`--unused`**\
  Report direct libraries that supplied no referenced symbol.

- **`--version`**\
  Print the version of the GNU C library of the system as the last word of the first line, as installers look for it, and the version of this command. Without such a library, print only the latter.

## Limits

Results describe a static search. The address in parentheses is one that the library could have: the system chooses another in each process. For the Linux dynamic interpreter, the virtual shared object name is inferred. Version reporting uses the ELF section directory. The search omits the libraries for processors with more features, in directories such as glibc-hwcaps. A cache in the form of glibc before 2.32 is not read. Relocation checks use dynamic symbol names. They do not simulate loader binding rules, runtime loading, or constructor side effects.

[Manual page](../../userland/man/pages/man1/ldd.1) · [All commands](README.md)
