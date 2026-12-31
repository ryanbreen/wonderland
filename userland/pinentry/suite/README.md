# pinentry cases

The reference is the manual of pinentry 1.3.1, whose options these are. pinentry says its process number first and then asks at a
terminal, which no case can show. So the cases hold the help and the version alone, and both are written by hand.

What it asks, shows, and answers was compared with Debian's `pinentry-tty` at a terminal of a container. The unit
tests of `src` hold how a text is made safe for a terminal, and how a choice gets its letter.
