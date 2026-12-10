#!/bin/bash
# Racecheck/synccheck sensitivity control for the scheduled kernels: the Khan kernel (LLVM from
# examples/gpu_sched_dump.rs) vs the same PTX with every bar.sync deleted. For cp.async kernels the
# cp.async commit/wait stay; only the CTA barrier is removed, which is what publishes another
# thread's staged tile. Usage: D=/tmp/dir ./run.sh   (needs control.c next to it, DUMP=binary)
set -u
D=${D:-/tmp/gpuopt/ctl}; DUMP=${DUMP:?path to gpu_sched_dump}; HERE=$(cd "$(dirname "$0")" && pwd); mkdir -p $D; cd $D
export PATH=/buildspace/workspace/khan-offline-toolchains-2026-10-14/llvm22-source-sdk/bin:/usr/local/cuda/bin:$PATH
gcc -O1 -I/usr/local/cuda/include $HERE/control.c -o control -l:libcuda.so.1 || exit 1
M=70; K=75; N=66
while read -r id gx gy block right; do
  entry=$($DUMP $id $M $K $N 1 $right $D/$id.ll) || exit 1
  llc -mtriple=nvptx64-nvidia-cuda -mcpu=sm_120 -mattr=+ptx87 -fp-contract=off -nvptx-fma-level=0 $id.ll -o $id.ptx || exit 1
  grep -v 'bar\.sync' $id.ptx > $id.mutant.ptx
  echo "== $id (right-transposed=$right): $(grep -c 'bar\.sync' $id.ptx) bar.sync in Khan PTX, $(grep -c 'bar\.sync' $id.mutant.ptx) in mutant"
  for v in "" .mutant; do
    ptxas --gpu-name=sm_120 --machine=64 --fmad=false --opt-level=3 --warning-as-error $id$v.ptx --output-file $id$v.cubin || exit 1
    for tool in racecheck synccheck; do
      echo "-- $id$v $tool"
      compute-sanitizer --tool $tool --target-processes application-only ./control $id$v.cubin $entry $M $K $N $gx $gy $block 2>&1 | grep -E "^khan|SUMMARY" | head -14
    done
  done
done <<'L'
tiled-32x32x16-t2x2-sync-padded 3 3 256 0
tiled-32x32x16-t2x2-cpasync2-padded 3 3 256 0
tiled-32x32x16-t2x2-cpasync2-padded 3 3 256 1
mma-f16-32x32x32-w2x2 3 3 128 0
mma-bf16-32x32x16-w2x2 3 3 128 1
L
