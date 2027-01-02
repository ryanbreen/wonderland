export PATH=/work/.case/bin:$PATH
export PATH=$PWD:$PATH; cat pkg/bpkg.json | lib/json/JSON.sh -b 2>/dev/null || cat pkg/bpkg.json | ./bpkg-json -b
