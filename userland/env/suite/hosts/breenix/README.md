# env on Breenix

glibc keeps two real-time signals for itself, so RTMIN is 34 on Debian. Breenix's C library
keeps one, so it is 33 there, and RTMIN+1 is 34.
