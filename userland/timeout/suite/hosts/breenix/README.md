# timeout on Breenix

glibc keeps two real-time signals for itself, so RTMIN+16 is 50 on Debian, which the shell catches.
Breenix's C library keeps one, so it is 49 there. That ends the shell, and it is as near to RTMAX
as to RTMIN, which timeout names it by from there on.
