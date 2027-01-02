export PATH=/work/.case/bin:$PATH
bash build.sh; head -3 README.md; md5sum README.md; cat readme_code 2>/dev/null | head -5
