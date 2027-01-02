for t in log4sh*_test.sh log4sh_test_*.sh; do for s in sh bash; do echo "== $s $t"; $s ./$t; echo "= $?"; done; done 2>&1 | head -800
