# x86-64 results

Of an invalid operation, x86-64 makes a NaN with its sign bit set, and ARM64 one without. gawk
prints the sign. The shared goldens of `special` and `intdiv-infinite` were captured on ARM64.
These two are the same cases run with gawk 1:5.2.1-2+b1 on the linux/amd64 platform of the
pinned Debian base,
`debian@sha256:44d3090379a2b9c3035efbb6c4176fcd8f10c4ee8cb929b545126f6dc320b02f`. Their
stderr and status equal the shared goldens'.
