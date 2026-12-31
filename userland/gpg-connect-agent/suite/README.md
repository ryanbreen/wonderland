# gpg-connect-agent cases

The reference is gpg-connect-agent 2.4.7 from Debian 13. A case has an agent of its own at the other end of a pipe, so
that no socket has a place and no process number is shown:

    gpg-connect-agent -q --exec -- /bin/sh -c 'exec gpg-agent --server'

breplay takes `gpg-agent` from the folder of the program that it tests. The keys are those of
[gpg's suite](../../gpg/suite/README.md).

| Cases | What they hold |
| --- | --- |
| `commands`, `arguments`, `bye`, `ends`, `long` | Lines for the server, and the end of the talk |
| `data*`, `hex`, `decode` | The forms in which data is printed, and data that goes to a file |
| `variables`, `functions`, `numbers`, `if`, `while`, `last` | Variables, what is worked out from them, and blocks of lines |
| `asked*`, `answers` | Questions of the server, answered from a variable, a file, a program, and the input |
| `run*` | Lines from files |
| `mistakes`, `bogus`, `no-server`, `no-start`, `no-program` | What goes wrong |

`golden/ORACLE` gives the reason for each case that is written by hand.
