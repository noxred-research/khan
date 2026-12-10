---
normative: true
language_profile: row-effects-experiment-0
date: 2026-10-10
---

# Experimental execution effects

The `row-effects-experiment-0` profile separates execution effects from operand
stack rows, type capabilities and host/device authority. This implements a
bounded contribution to K002/P001-T03; it does not qualify a platform, establish
termination, implement higher-order effect polymorphism or complete that plan.
Old-profile source keeps its existing syntax. The new profile recognizes an
optional declaration after a concrete or inferred signature:

```text
fn main() effects [trap host-io] { 42 println }
```

The separately selected [annotated-generics-experiment-0 profile](generics.md)
uses the same six effects and concrete verification. Generic templates require
declared bounds and conservatively join primitive effects across their complete
capability domains; each selected concrete instance still receives independent
source/KIR analysis. Numeric division therefore requires `trap` in the template
even when only a float instance is requested. Calls retain declared interface
bounds, including conservative overannotation and possible nontermination.

Both experiments can use the explicitly selected [module route](modules.md) or
a matching [v3 package manifest](packages.md). The package profile comes from
the immutable anchored snapshot and remains bound to transitive compatibility,
lock bytes and cache identity. Imported calls retain their declared interface
effects; module visibility and specialization do not narrow a published bound.

`Effect` has exactly six labels, in deterministic order: `allocation`, `trap`,
`nontermination-possible`, `host-io`, `device-launch`, `unsafe-contract`.
`EffectSet` has private bits and only closed enum-based constructors. An absent
declaration differs from an explicit empty `effects []` upper bound. Export
selection and module interfaces must retain that distinction; inferred effects
do not supply an explicitly declared public interface.

## Primitive contract

| Actual operation | Contribution |
| --- | --- |
| Constants, scalar shuffles, wrapping add/subtract/multiply/negate, bit operations, comparisons and boolean operations | Empty |
| Integer division, remainder and shifts | Trap |
| Float division and other current float arithmetic | Empty; NaN/infinity remain ordinary values under the scalar contract |
| i64→i32, float→integer, f64→f32 | Trap |
| Same-type casts, i32→i64, integers→float, f32→f64 | Empty |
| buffer.new | Allocation and trap |
| buffer.get/set | Trap |
| Verified buffer move/len/drop | Empty |
| print/println | Host-I/O and trap |
| Explicit trap | Trap; no normal successor |
| Source while with continuing condition and body, concrete CFG cycle, recursive call SCC | Nontermination-possible |
| ForeignCall | All six effects |

These are conservative operation summaries, not value-range analysis: a literal
safe integer division still contributes trap, and a while with a false literal
condition still contributes possible nontermination when its body can continue.
A terminal condition or body creates no cycle. [Omitted source](bottom.md)
remains statically validated but contributes no execution effects. Device-launch is a reserved
recognized effect; the scalar language gains no invented launch instruction.
An imported C implementation is unknown. A source clause cannot narrow its
all-six contract, even when the import is unused. Typed scalar signatures do
not establish foreign purity, termination or lack of device work.

Mandatory [omitted-resource validation](bottom.md) is a static source judgment.
Its logical constructors, call results, moves, loans and cleanup contribute no
execution effects and create no guest resources. Prefix effects and conservative
normal call interfaces retain their existing rules. The actual executable
source/KIR effect comparison remains independent of the private ownership-source
witness.

Effects describe language operations, not immunity from compiler budgets,
reference fuel, allocation/OS failure, defensive handle checks or backend
failures. Empty effects do not imply a process cannot fail. Allocation and
possible trap/nontermination need not forbid bounded constant evaluation;
host-I/O, device-launch and unsafe-contract do. Constant execution retains its
independent exhaustive instruction policy and execution limits.

## Independent derivation and interface bounds

`analyze_source` receives the elaborated concrete AST after normal checking. It
walks every executable branch and loop path, tracking concrete operand types with the existing
checker primitive adapter. It only computes effects; it is not a second type,
name or ownership certificate. Source operations are separately classified by
type so float division does not inherit integer trap behavior. A newly added
primitive without a reviewed classification fails closed.

`analyze_kir` independently inspects concrete instructions, all CFG edges and
local call edges. It accepts a separate map of declared local-function bounds;
unknown map entries or call targets fail. Its classification is exhaustive over
IR instruction variants. The ordinary KIR verifier must separately establish
valid types, SSA, modes and ownership. Foreign declarations are absent from KIR,
so reports contain body-bearing local functions only; each ForeignCall itself
contributes all effects without trusting declaration metadata.

Both paths use iterative call-SCC analysis and a monotone reverse-call worklist.
Every recursive SCC contributes possible nontermination. A function's `body`
contains direct effects plus each callee's `interface`; its `interface` is its
declared upper bound when present, otherwise its computed body. Thus a pure body
with a declared host-I/O upper bound makes callers conservatively host-I/O.
Bodies must remain subsets of their declared interfaces, including recursive
functions. Declarations never erase effects from instructions.

`validate_consistency` compares source and canonical pre-optimization KIR
function reports, including declaration provenance. Independent work counters
may differ and are not compared. Optimizations must reverify actual IR and
respect its fixed published upper bounds; removal of an effect does not rewrite
source inference or silently widen an interface. Reports are inspectable values,
not authenticated artifacts or execution certificates; only the normal sealed
compiler boundary decides whether to consume them.

## Limits and diagnostics

Defaults are 4096 functions, one million analysis work units, source nesting 128
and 65,536 stack/binding entries. Configuration rejects zero or excessive limits;
the hard work ceiling is 100 million. Graph SCC traversal and propagation are
iterative. Source nesting is separately bounded. Work charges include functions,
source nodes, owned name bytes, call operand transfer, branch-state copies, graph edges and
fixed-point updates. Branch and loop copies charge every binding entry and its
owned key bytes before copying; a long unused binding cannot multiply uncharged
work across otherwise empty branches. The ordered function-name index also
charges its owned name copies. These are deterministic work units, not a wall-clock guarantee; exhausting the counter returns EF900. Increasing a budget
can allow an exhausted input to finish, but does not change a completed summary.

EF001 reports invalid or unsupported analysis input, EF002 a declared bound that
omits a computed effect, EF003 inconsistent source/KIR reports, and EF900 invalid
limits or exhaustion. Ordinary checker diagnostics still identify invalid source
primitive operand types. The analyses have no filesystem, environment, clock,
network, native-call or device-execution authority.

`tests/effects.rs` exercises actual parser/checker/KIR paths, numeric distinctions,
allocation versus access, I/O, loops and recursive propagation, declared-bound
conservatism, unknown foreign effects and bounded work. A mutation adds a real
Print to verified concrete IR while keeping the source pure; consistency rejects
the false empty source claim. Another test rejects a forged empty bound over
actual Print. These are local software checks, not full language qualification.
