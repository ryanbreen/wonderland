# fstrim on Breenix

The folder of a case is on BreenFS, which can discard, and only root may ask for that (EPERM), as
on ext4. The shared goldens come from tmpfs, which cannot.
