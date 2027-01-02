. ./concurrent.lib.sh; concurrent 2>&1; concurrent - x nosuchcommand; echo "st $?"; concurrent - a true --require z --before a
