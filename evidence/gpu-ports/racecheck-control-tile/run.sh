#!/bin/bash
# Racecheck/synccheck sensitivity control: the Khan tile-matmul kernel vs the same PTX with every
# bar.sync deleted. Needs tile.ll (LLVM emitted by gpu_tile_nvptx::lower_ir for 9x11x10 + ReLU).
set -u
D=${D:-/tmp/gk-ctl}; cd $D
export PATH=/buildspace/workspace/khan-offline-toolchains-2026-10-14/llvm22-source-sdk/bin:/usr/local/cuda/bin:$PATH
gcc -O1 -I/usr/local/cuda/include control.c -o control -l:libcuda.so.1 || exit 1
llc -mtriple=nvptx64-nvidia-cuda -mcpu=sm_120 -mattr=+ptx87 -fp-contract=off -nvptx-fma-level=0 tile.ll -o tile.ptx || exit 1
entry=$(grep -o '\.visible \.entry [A-Za-z0-9_]*' tile.ptx | awk '{print $3}')
grep -v 'bar\.sync' tile.ptx > tile.mutant.ptx
echo "== tile: $(grep -c 'bar\.sync' tile.ptx) bar.sync in Khan PTX, $(grep -c 'bar\.sync' tile.mutant.ptx) in mutant"
for v in "" .mutant; do
  ptxas --gpu-name=sm_120 --machine=64 --fmad=false --opt-level=3 --warning-as-error tile$v.ptx --output-file tile$v.cubin || exit 1
  for tool in racecheck synccheck; do
    echo "-- tile$v $tool"
    compute-sanitizer --tool $tool --target-processes application-only ./control tile$v.cubin $entry 2>&1 | grep -E "^khan|SUMMARY" | head -14
  done
done
