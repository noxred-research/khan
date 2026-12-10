#!/bin/bash
# Racecheck sensitivity control: Khan barrier kernels vs the same PTX with every bar.sync deleted.
set -u
D=/tmp/gk-ctl; cd $D
export PATH=/buildspace/workspace/khan-offline-toolchains-2026-10-14/llvm22-source-sdk/bin:/usr/local/cuda/bin:$PATH
gcc -O1 -I/usr/local/cuda/include control.c -o control -l:libcuda.so.1 || exit 1
for pair in reduce:reduce scan0:scan transpose:transpose; do
  name=${pair%%:*}; kind=${pair##*:}
  llc -mtriple=nvptx64-nvidia-cuda -mcpu=sm_120 -mattr=+ptx87 -fp-contract=off -nvptx-fma-level=0 $name.ll -o $name.ptx || exit 1
  entry=$(grep -o '\.visible \.entry [A-Za-z0-9_]*' $name.ptx | awk '{print $3}')
  grep -v 'bar\.sync' $name.ptx > $name.mutant.ptx
  echo "== $name: $(grep -c 'bar\.sync' $name.ptx) bar.sync in Khan PTX, $(grep -c 'bar\.sync' $name.mutant.ptx) in mutant"
  for v in "" .mutant; do
    ptxas --gpu-name=sm_120 --machine=64 --fmad=false --opt-level=3 --warning-as-error $name$v.ptx --output-file $name$v.cubin || exit 1
    for tool in racecheck synccheck; do
      echo "-- $name$v $tool"
      compute-sanitizer --tool $tool --target-processes application-only ./control $name$v.cubin $entry $kind 2>&1 | grep -E "^$kind|SUMMARY|Race reported|hazard|========= (Error|Warn)" | sort | uniq -c | sort -rn | head -14
    done
  done
done
