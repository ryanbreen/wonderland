export PATH=/work/.case/bin:$PATH
bash ./tldr -h; echo $?; bash ./tldr -v; bash ./tldr; echo $?; bash ./tldr tar; bash ./tldr --render ~/.tldrc/tldr/pages/common/tar.md; bash ./tldr --list; bash ./tldr --list common | head; bash ./tldr -s tar; TLDR_HEADER='red' TLDR_QUOTE=italic bash ./tldr -o linux tar; bash ./tldr nosuch; echo $?; bash ./tldr --clear-cache; bash test 2>&1 | tail -12
