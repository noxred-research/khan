#!/usr/bin/env python3
"""Generates gpu-tile-v1.json. Expected values are computed here from closed-form tile
arithmetic, independently of khan/src/gpu_tile_plan.rs. Run: python3 gpu-tile-v1.gen.py > gpu-tile-v1.json"""
import json, math
T = 8
CAP = 1_048_576
def shape(m, k, n, batch=1, rank=2):
    return {"rank": rank, "batch": batch, "m": m, "k": k, "n": n}
def expect(rank, batch, m, k, n):
    elements = [batch*m*k, batch*k*n, batch*m*n]
    if m == 0 or n == 0 or batch == 0:
        return {"empty": True, "elements": elements}
    gx, gy = math.ceil(n/T), math.ceil(m/T)
    kb = math.ceil(k/T)
    wg = gx*gy*batch
    slots = wg*kb*64
    a_loads = batch*m*k*gx
    b_loads = batch*k*n*gy
    return {"empty": False, "grid": [gx, gy, batch], "k_blocks": kb, "elements": elements,
            "a_loads": a_loads, "a_masked_off": slots - a_loads,
            "b_loads": b_loads, "b_masked_off": slots - b_loads,
            "stores": batch*m*n, "stores_masked_off": wg*64 - batch*m*n,
            "barriers_per_workgroup": 2*kb, "shared_bytes": 512}
masks = []
for (m, k, n) in [(1,1,1),(1,5,1),(1,0,1),(0,5,5),(5,5,0),(7,9,5),(8,8,8),(9,9,9),(16,17,15),
                  (17,7,33),(1,64,1),(64,1,64),(33,129,31),(1,8,1),(1,9,1),(3,2,2),(40,3,1),(2,2,40)]:
    masks.append({"id": f"rank2-m{m}-k{k}-n{n}", "shape": shape(m,k,n), "expect": expect(2,1,m,k,n)})
for (b, m, k, n) in [(3,5,7,9),(2,1,1,1),(4,0,3,3),(0,3,3,3),(2,9,0,9),(5,8,8,8),(2,17,9,10)]:
    masks.append({"id": f"rank3-b{b}-m{m}-k{k}-n{n}", "shape": shape(m,k,n,b,3), "expect": expect(3,b,m,k,n)})
M32 = 2**32 - 1
rejections = [
  {"id":"a-over-cap","shape":shape(2048,1025,1),"code":"E0514","contains":"exceeds the target cap"},
  {"id":"b-over-cap","shape":shape(1,1025,1025),"code":"E0514","contains":"exceeds the target cap"},
  {"id":"c-over-cap","shape":shape(1025,1,1025),"code":"E0514","contains":"exceeds the target cap"},
  {"id":"u32-max-dims","shape":shape(M32,M32,M32),"code":"E0514","contains":"exceeds the target cap"},
  {"id":"u32-max-k-zero-output-ok-b-over","shape":shape(0,5,M32),"code":"E0514","contains":"exceeds the target cap"},
  {"id":"mk-overflows-u32","shape":shape(65536,65536,1),"code":"E0514","contains":"exceeds the target cap"},
  {"id":"overflows-u64","shape":shape(M32,M32,1,M32,3),"code":"E0514","contains":"batch exceeds"},
  {"id":"overflows-u64-batch-ok","shape":shape(M32,M32,1,65535,3),"code":"E0514","contains":"overflow"},
  {"id":"batch-over-grid-z","shape":shape(1,1,1,65536,3),"code":"E0514","contains":"batch exceeds"},
  {"id":"rank2-batch-two","shape":shape(1,1,1,2,2),"code":"E0514","contains":"exactly one batch"},
  {"id":"rank-four","shape":shape(1,1,1,1,4),"code":"E0514","contains":"rank must be two or three"},
  {"id":"rank-one","shape":shape(1,1,1,1,1),"code":"E0514","contains":"rank must be two or three"},
]
def t(name, shp, role, el="f32"): return {"name": name, "shape": shp, "element": el, "role": role}
def mm(l, r, o): return {"op": "matmul", "left": l, "right": r, "output": o}
def mr(l, r, o): return {"op": "matmul_relu", "left": l, "right": r, "output": o}
def rl(i, o): return {"op": "relu", "input": i, "output": o}
fusion = []
def case(id, tensors, steps, **exp): fusion.append({"id": id, "tensors": tensors, "steps": steps, "expect": exp})
A = t("a",[5,7],"input"); B = t("b",[7,9],"input")
case("legal-chain", [A,B,t("t",[5,9],"scratch"),t("c",[5,9],"output")], [mm("a","b","t"),rl("t","c")],
     verdicts=["fused"], eliminated=["t"])
case("legal-rank3", [t("a",[3,5,7],"input"),t("b",[3,7,9],"input"),t("t",[3,5,9],"scratch"),t("c",[3,5,9],"output")],
     [mm("a","b","t"),rl("t","c")], verdicts=["fused"], eliminated=["t"])
case("legal-two-pairs", [A,B,t("b2",[9,4],"input"),t("t1",[5,9],"scratch"),t("c1",[5,9],"output"),t("t2",[5,4],"scratch"),t("c2",[5,4],"output")],
     [mm("a","b","t1"),rl("t1","c1"),mm("c1","b2","t2"),rl("t2","c2")], verdicts=["fused","fused"], eliminated=["t1","t2"])
case("legal-unrelated-step-between", [A,B,t("a2",[5,7],"input"),t("t",[5,9],"scratch"),t("c",[5,9],"output"),t("u",[5,9],"output")],
     [mm("a","b","t"),mm("a2","b","u"),rl("t","c")], verdicts=["fused"], eliminated=["t"])
case("legal-relu-into-scratch-then-matmul", [A,B,t("b2",[9,4],"input"),t("t",[5,9],"scratch"),t("s",[5,9],"scratch"),t("c",[5,4],"output")],
     [mm("a","b","t"),rl("t","s"),mm("s","b2","c")], verdicts=["fused"], eliminated=["t"])
case("kept-pre-activation-is-output", [A,B,t("t",[5,9],"output"),t("c",[5,9],"output")], [mm("a","b","t"),rl("t","c")],
     verdicts=["kept:pre-activation-observable"], eliminated=[])
case("kept-pre-activation-consumed-twice", [A,B,t("t",[5,9],"scratch"),t("c",[5,9],"output"),t("d",[5,9],"output")],
     [mm("a","b","t"),rl("t","c"),rl("t","d")], verdicts=["kept:pre-activation-consumed","kept:pre-activation-consumed"], eliminated=[])
case("kept-pre-activation-also-read-by-matmul", [A,B,t("b2",[9,4],"input"),t("t",[5,9],"scratch"),t("c",[5,9],"output"),t("d",[5,4],"output")],
     [mm("a","b","t"),rl("t","c"),mm("t","b2","d")], verdicts=["kept:pre-activation-consumed"], eliminated=[])
case("kept-relu-of-input", [A,t("c",[5,7],"output")], [rl("a","c")], verdicts=["kept:no-matmul-producer"], eliminated=[])
case("kept-relu-of-fused-matmul-output", [A,B,t("c",[5,9],"output"),t("d",[5,9],"output")], [mr("a","b","c"),rl("c","d")],
     verdicts=["kept:no-matmul-producer"], eliminated=[])
case("kept-destination-read-between", [A,B,t("b2",[9,4],"input"),t("t",[5,9],"scratch"),t("c",[5,9],"output"),t("d",[5,4],"output")],
     [mm("a","b","t"),mm("c","b2","d"),rl("t","c")], verdicts=["kept:destination-hazard"], eliminated=[])
case("kept-destination-aliases-operand", [A,B,t("b2",[9,9],"input"),t("o",[5,9],"output"),t("p",[5,9],"scratch")],
     [mm("o","b2","p"),rl("p","o")], verdicts=["kept:destination-aliases-operand"], eliminated=[])
case("error-output-two-writers", [A,B,t("a2",[5,7],"input"),t("t",[5,9],"scratch"),t("c",[5,9],"output")],
     [mm("a","b","t"),mm("a2","b","c"),rl("t","c")], error={"code":"E0515","contains":"more than one writer"})
case("error-element-not-f32", [t("a",[5,7],"input","i32"),B,t("c",[5,9],"output")], [mm("a","b","c")], error={"code":"E0515","contains":"requires f32"})
case("error-inner-dimension", [A,t("b",[8,9],"input"),t("c",[5,9],"output")], [mm("a","b","c")], error={"code":"E0515","contains":"dimensions or batches mismatch"})
case("error-batch-broadcast", [t("a",[1,5,7],"input"),t("b",[3,7,9],"input"),t("c",[3,5,9],"output")], [mm("a","b","c")], error={"code":"E0515","contains":"dimensions or batches mismatch"})
case("error-rank-one", [t("a",[7],"input"),t("b",[7],"input"),t("c",[7],"output")], [mm("a","b","c")], error={"code":"E0515","contains":"equal rank two or three"})
case("error-relu-shape", [A,t("c",[5,6],"output")], [rl("a","c")], error={"code":"E0515","contains":"relu shape mismatch"})
case("error-in-place-relu", [A,B,t("c",[5,9],"output")], [mm("a","b","c"),rl("c","c")], error={"code":"E0515","contains":"in-place"})
case("error-write-input", [A,B,t("c",[5,9],"output")], [mm("a","b","a")], error={"code":"E0515","contains":"dimensions or batches mismatch"})
case("error-write-input-relu", [A,t("a2",[5,7],"input")], [rl("a","a2")], error={"code":"E0515","contains":"writes the read-only input"})
case("error-read-unwritten-scratch", [A,B,t("t",[5,9],"scratch"),t("c",[5,9],"output")], [rl("t","c")], error={"code":"E0515","contains":"before it is written"})
case("error-scratch-two-writers", [A,B,t("t",[5,9],"scratch"),t("c",[5,9],"output"),t("d",[5,9],"output")],
     [mm("a","b","t"),rl("t","c"),mm("a","b","t")], error={"code":"E0515","contains":"more than one writer"})
case("error-unknown-tensor", [A,B,t("c",[5,9],"output")], [mm("a","b",99)], error={"code":"E0515","contains":"unknown tensor"})
print(json.dumps({"schema_version":1,"kind":"khan-gpu-tile-corpus","corpus_version":"gpu-tile-plan-1",
  "policy":"Frozen expectations for the fixed 8x8 f32 matmul tile planner and ReLU-epilogue fusion legality. They are computed independently of the Rust planner; a disagreement is a failure, never a corpus edit.",
  "cap_elements":CAP,"mask_cases":masks,"rejections":rejections,"fusion_cases":fusion}, indent=1))
