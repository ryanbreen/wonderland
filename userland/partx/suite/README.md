The reference is util-linux 2.41.5's partx in the pinned Debian image. The
fixtures are disk images: a 1 MiB MBR disk with three partitions and a
disk signature, a 128-sector GPT disk with two named partitions, and a
zeroed image. The listing cases run on every host. `-a`, `-d`, and `-u`
need a block device and root, which the container lacks, so their cases
record what the reference prints for an image file. The GPT layout and the
handling of entries past a disk's end were checked against the reference
before the fixtures were fixed; host tests cover the readers and the
column layout (`cargo test -p partx` and `-p bu-part`).

Breenix serves BLKPG on a whole disk to root (need K42). Adding the
partitions of an image file needs a loop device, which Breenix lacks until
need K40, so `-a` on an image is refused there.
