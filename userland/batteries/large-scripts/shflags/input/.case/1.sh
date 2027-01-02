for t in shflags_defines_test.sh; do for s in sh bash; do echo "== $s $t"; $s ./$t; echo "= $?"; done; done; sh ./shflags_parsing_test.sh
