# mke2fs on Breenix

Linux clears the inode tables later, and mke2fs marks a group for that by what the running kernel
can do. Breenix does not, so the tree of `default-tables` is that of the original with
lazy_itable_init=0. On x86-64 the disk differs only in the flag that says whether char has a sign.
