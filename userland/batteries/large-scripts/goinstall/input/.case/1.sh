export PATH=/work/.case/bin:$PATH
export SHELL=/bin/bash; bash goinstall.sh --help; echo $?; bash goinstall.sh --nosuch; echo $?; bash goinstall.sh --version 1.21.0; echo $?; cat ~/.bashrc; bash goinstall.sh; echo $?; bash goinstall.sh --remove; echo $?; cat ~/.bashrc; ls -A ~; SHELL=/bin/zsh bash goinstall.sh --version; echo $?; rm -f /tmp/*/go.tar.gz  # holds the time
