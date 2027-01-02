export PATH=/work/.case/bin:$PATH
bin/elixirc; echo $?; bin/elixirc -h; bin/elixirc --werl a.ex; bin/iex -h; ELIXIR_CLI_DRY_RUN=1 bin/iex -S mix; TERM=dumb bin/iex a; bin/mix a; bin/elixir --boot x --boot-var a b --logger-sasl-reports true --vm-args f g; ERL_FLAGS=x bash bin/elixir -pa p -r a -S mix; ln -s $PWD/bin/elixir /tmp/el; /tmp/el q
