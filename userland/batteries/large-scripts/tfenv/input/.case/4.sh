export PATH=/work/.case/bin:$PATH
bin/tfenv list-remote; bin/tfenv use latest:^1.5; bin/tfenv use min-required; bin/tfenv resolve-version latest:^0
