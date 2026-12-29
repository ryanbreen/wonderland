# filefrag on Breenix

The shared goldens come from tmpfs, which does not tell where the parts of a file are. BreenFS
does, as ext4 does. The goldens of `unsupported`, `missing-first`, `missing-last`, and
`bare-block` are the output of filefrag from e2fsprogs 1.47.2-3+b12 on ext4. That of `verbose` has
the number of BreenFS in place of ext4's. That of `xattr` has the error for a file system that knows
extents, but does not map extended attributes.

That of `verbose-file` has the row of e2fsprogs for a file whose bytes have no place on the disk yet.
