#!/bin/bash
# Barrier-deletion control for the structured-workgroup-0 examples (K014-AC04 evidence).
# For each example and workgroup size: build the Khan native image through the production CLI,
# build a mutant from the Khan-emitted PTX with every `bar.sync` line deleted (same pinned
# ptxas flags as Khan), then run both under compute-sanitizer racecheck and synccheck.
# Usage: run.sh <khan binary> <khan dir> <work dir> > output.txt
set -u
KHAN=$1; ROOT=$2; D=$3; mkdir -p "$D"; cd "$D" || exit 1
export CUDA_DISABLE_PTX_JIT=1
export PATH=${KHAN_MLIR_PREFIX:?set KHAN_MLIR_PREFIX to the pinned LLVM SDK}/bin:/usr/local/cuda/bin:$PATH
gcc -O1 -I/usr/local/cuda/include "$ROOT/evidence/gpu-structured/racecheck-control/control.c" -o control -l:libcuda.so.1 || exit 1
ptxas --version | tail -1; compute-sanitizer --version | head -1; llc --version | grep -m1 "LLVM version"
# name:file:nscalars:scalars...
for spec in reverse:tile-reverse-u32:0 sum:tile-sum-u32:0 scan:tile-scan-u32:0 phases:tile-phases-u32:1:1 first:tile-phase-workgroup-u32:0; do
  IFS=: read -r name file nscalar s0 <<< "$spec"
  for wg in 64 256; do
    base=$name-$wg
    "$KHAN" build "$ROOT/examples/gpu-structured/$file.kh" --target nvptx64 --gpu-arch sm_120 --workgroup-size $wg --emit ptx -o $base.ptx >/dev/null || exit 1
    "$KHAN" build "$ROOT/examples/gpu-structured/$file.kh" --target nvptx64 --gpu-arch sm_120 --workgroup-size $wg --emit cubin -o $base.cubin >/dev/null || exit 1
    entry=$(grep -o '\.visible \.entry [A-Za-z0-9_]*' $base.ptx | awk '{print $3}')
    grep -v 'bar\.sync' $base.ptx > $base.mutant.ptx
    echo "== $base: $(grep -c 'bar\.sync' $base.ptx) bar.sync in Khan PTX, $(grep -c 'bar\.sync' $base.mutant.ptx) in mutant"
    ptxas --gpu-name=sm_120 --machine=64 --fmad=false --opt-level=3 --warning-as-error $base.mutant.ptx --output-file $base.mutant.cubin || exit 1
    for v in "" .mutant; do
      echo "-- $base$v plain run"
      ./control $base$v.cubin $entry $wg 1000 2 $nscalar ${s0:-} 2>&1 | tail -2
      for tool in racecheck synccheck; do
        echo "-- $base$v $tool"
        compute-sanitizer --tool $tool --target-processes application-only ./control $base$v.cubin $entry $wg 1000 2 $nscalar ${s0:-} 2>&1 | grep -E "SUMMARY|ERROR SUMMARY|RACECHECK SUMMARY|Race reported|hazard" | sort | uniq -c | sort -rn | head -6
      done
    done
  done
done
