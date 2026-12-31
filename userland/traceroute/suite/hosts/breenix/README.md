# What differs on Breenix

`tcp`: `traceroute -T` sends the options that the system's own connections have, and names the
size of its packets. Breenix has `tcp_timestamps` at 0, so its packets are 8 bytes shorter.
