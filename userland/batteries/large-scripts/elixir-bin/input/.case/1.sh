export PATH=/work/.case/bin:$PATH
bin/elixir; echo $?; bin/elixir -h; bin/elixir -v; bin/elixir -e 'IO.puts "a b"' x 'y z'; bin/elixir --erl '-a b' --sname n@h --cookie c --hidden f.exs; ELIXIR_ERL_OPTIONS='-x y' bin/elixir --no-halt f; ELIXIR_CLI_DRY_RUN=1 bin/elixir --pipe-to /tmp/p /tmp/l f; bin/elixir --rpc-eval n; echo $?
