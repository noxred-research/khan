#!/bin/bash
# Racecheck/synccheck control: the Khan softmax kernel vs the same PTX with every bar.sync deleted.
# Usage: DUMP=path/to/gpu_softmax_dump D=/tmp/dir ./run.sh
set -u
D=${D:-/tmp/gpuopt/ctl-sm}; DUMP=${DUMP:?path to gpu_softmax_dump}; HERE=$(cd "$(dirname "$0")" && pwd); mkdir -p $D; cd $D
export PATH=/buildspace/workspace/khan-offline-toolchains-2026-10-14/llvm22-source-sdk/bin:/usr/local/cuda/bin:$PATH
gcc -O1 -I/usr/local/cuda/include $HERE/control.c -o control -l:libcuda.so.1 -lm || exit 1
entry=$($DUMP $D/sm.ll) || exit 1
llc -mtriple=nvptx64-nvidia-cuda -mcpu=sm_120 -mattr=+ptx87 -fp-contract=off -nvptx-fma-level=0 sm.ll -o sm.ptx || exit 1
grep -v 'bar\.sync' sm.ptx > sm.mutant.ptx
echo "== softmax: $(grep -c 'bar\.sync' sm.ptx) bar.sync in Khan PTX, $(grep -c 'bar\.sync' sm.mutant.ptx) in mutant"
for v in "" .mutant; do
  ptxas --gpu-name=sm_120 --machine=64 --fmad=false --opt-level=3 --warning-as-error sm$v.ptx --output-file sm$v.cubin || exit 1
  for tool in racecheck synccheck; do
    echo "-- sm$v $tool"
    compute-sanitizer --tool $tool --target-processes application-only ./control sm$v.cubin $entry 5 300 2>&1 | grep -E "^khan|SUMMARY" | head -14
  done
done
