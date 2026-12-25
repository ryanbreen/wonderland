#!/bin/bash
# at.sh TIME COMMAND...: run COMMAND where date(1) tells the TIME, in seconds since 1970, unless
# it is asked about another. The date program itself, Debian's or ours, still does the work.
time=$1
shift
PATH=/usr/bin:/bin mkdir /box/clock
printf '#!/bin/bash\nPATH=%q exec date -d @%s "$@"\n' "$PATH" "$time" > /box/clock/date
PATH=/usr/bin:/bin chmod 755 /box/clock/date
PATH=/box/clock:$PATH exec "$@"
