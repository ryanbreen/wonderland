cd tests/testcases; for t in *.test.sh; do echo "== $t"; grep -q -n put $t && { sed -n "/tests:put input/,/^EOF/p" $t | sed -e 1d -e '$d' | ../../shdoc; }; done
