cd tests; sh ./run-tests; for s in dash bash; do ESH_SHELL=$s ESH_AWK=gawk sh ./run-tests; done
