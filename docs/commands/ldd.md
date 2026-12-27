<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ldd.1. Do not edit it by hand. -->

# ldd

Resolve shared library names without running a program.

Compared with **GNU C Library 2.41**, the version in Debian 13, in 8 of its [9 test cases](../../userland/ldd/suite).

> [!NOTE]
> **What's missing:** The loader's cache, so a library that only the cache names is not found.
>
> **Limits:** Results describe a static search. There are no runtime addresses. For the Linux dynamic interpreter, the virtual shared object name is inferred. Version reporting uses the ELF section directory. The search omits the loader cache and hardware-specific directories. Relocation checks use dynamic symbol names. They do not simulate loader binding rules, runtime loading, or constructor side effects.

## Examples

List the libraries that a program needs, and where they are.

```sh
ldd /bin/ls
```

## Usage

```
ldd [OPTIONS] FILE ...
```

Read the ELF dynamic segment and follow dependencies in breadth-first order. Neither the inspected file nor its interpreter is started. A file that loads no library, or that is no program at all, is "not a dynamic executable", and the status is 1. A name containing a slash names a path directly. Other names use the applicable RPATH, `LD_LIBRARY_PATH`, RUNPATH, and standard library directories. ORIGIN expands relative to the object containing the name.

## Options

- **`-v`**\
  After the dependency list, group version requirements by requesting object. Each row names a library, the required version, and the file providing it. An unresolved requirement appears as not found.

- **`-d`**, **`-r`**\
  Check data references or include function references in the check.

- **`-u`**\
  Report direct libraries that supplied no referenced symbol.

[Manual page](../../userland/man/pages/man1/ldd.1) · [All commands](README.md)
