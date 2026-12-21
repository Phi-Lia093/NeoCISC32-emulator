# NeoCISC32 Emulator — Design Baseline

This document defines the v1.0.0 Rust emulator design for
`NeoCISC32-emulator`. The external ISA manual is normative for architectural
behavior. This file records the project's own decisions: library boundary,
host service contract, execution model, CLI behavior, and delivery plan.

**Status:** complete v1.0.0 implementation and hardening, 2026-12-21. All
four stages below are implemented and verified: 55 scalar schemas and 59
vector VOPs, with 134 tests passing.

## Decisions fixed with the maintainer

| Area | Decision |
|:---|:---|
| Language and shape | Rust workspace: reusable `neocisc32-emu` library plus thin `neocisc32-emulator` CLI |
| Coverage | Complete v1.0.0, staged: base integer, privileged scalar/debug, SIMD |
| ISA reuse | Depend on `neocisc32-isa` 0.2.0 from the assembler repository; do not duplicate tables or decode logic |
| Core model | Single-core, sequential, deterministic, architectural; instruction-level, no pipeline/cache/cycle timing |
| Host control | Physical MMIO page at `FFFFF000H`–`FFFFFFFFH`: output console, shutdown, host breakpoint |
| Host input/reset | No input port and no reset port in v1 |
| Guest exit code | Reported by the emulator; CLI still returns 0 for a normal simulation stop |
| Timer | Host `tick_timer(n)` plus optional CLI ticks after each retired instruction; no wall-clock source |
| Memory | Sparse zero-initialized 4 KiB RAM pages, configured capacity, fatal `BusError` on uninstalled physical access |
| Dependencies and license | Rust 1.79+, edition 2021, no third-party crates planned, GPLv3 |

The previous Python assembler route is not part of this repository. The
assembler repository already contains a Rust `neocisc32-isa` crate; that crate
is the compatibility boundary.

## Goals and non-goals

The emulator must:

- execute every instruction defined by NeoCISC32 revision 1.0.0 with the
  architectural state and exception behavior of the manual;
- reuse the shared typed instruction model and canonical decoder instead of
  maintaining another opcode/tag implementation;
- be deterministic and testable without wall-clock time, network access,
  external devices, or the ISA checkout;
- expose a reusable library that can run an isolated machine, inspect/modify
  state, accept host output, inject timer ticks/external interrupts, and
  single-step for tests or debuggers;
- keep host integration (console/exit/break) clearly outside architectural
  traps and normal ISA instructions;
- report unsupported physical memory or MMIO accesses as emulator fatal
  errors rather than inventing architectural exceptions.

The emulator is not:

- a cycle-accurate processor, pipeline, cache, branch predictor, or
  microarchitectural simulator;
- an assembler, disassembler, linker, object loader, compiler, OS, bootloader,
  or device framework;
- an SMP/multi-core machine; the relevant architecture is single-core;
- an external interrupt controller or timer clock source;
- a reimplementation of `neocisc32-isa`'s decode tables or schema validation.

## Shared codec dependency

The emulator will depend on the assembler repository's core crate:

```toml
[dependencies]
neocisc32-isa = { path = "../NeoCISC32-assembler/crates/neocisc32-isa" }
```

`neocisc32-isa` 0.2.0 is `no_std`, allocation-free, and exposes:

- `Instruction`, `Opcode::{Scalar,Vector}`, `Operand`, `Operands`, `Address`,
  `DispSize`, `VectorType`, and `Condition`;
- 55 scalar and 59 vector typed opcode tables (`SCALAR_TABLE`,
  `VECTOR_TABLE`), with forms and type classes;
- `decode_one(bytes) -> Result<Decoded, CodecError>`;
- `encode(&Instruction) -> Result<Encoded, CodecError>` and codec errors.

Execution policy:

1. Fetch a path through the bus, then call `decode_one` on the bytes starting
   at EIP. Its consumed length defines the instruction boundary.
2. Match on the typed instruction/opcode to execute architectural semantics.
   Do not inspect tag bits or VOP tables again in the executor.
3. Missing shared metadata must be added in the assembler repository's
   `neocisc32-isa` crate (with assembler review/tests), not copied here.
4. The assembler crate may be a **dev-dependency** for constructing test
   programs. The emulator runtime must not depend on the assembler front end
   or CLI crates.

The assembler workspace currently has no integration changes for the
emulator. This design defines the intended dependency direction: emulator →
`neocisc32-isa`; never the reverse.

## Workspace and API

### Crate layout

```text
crates/
  neocisc32-emu/
    Cargo.toml
    src/
      lib.rs            public machine/step/state API
      emulator.rs       config, step loop, scalar execution, traps, bus dispatch
      flags.rs          explicit integer flag and condition rules
      memory.rs         sparse RAM
      host.rs           host control page and HostConsole output trait
      state.rs          GPRs, EFLAGS, privileged/control/debug/vector-control state
      tlb.rs            translation cache and invalidation
      vector.rs         vector execution, masks, memory, conversions, constants
      float.rs          exact software IEEE-754 arithmetic and conversions
      bigint.rs         arbitrary-precision integer engine for float rounding
      error.rs          Bus/config/load errors, outcomes, fatal/stop types
    tests/
      binary_ops.rs, data_and_control.rs, cmpxchg.rs, host_and_bus.rs
      privileged.rs, interrupts.rs, mmu.rs, debug.rs
      vector_memory.rs, vector_integer.rs, vector_float.rs
      common/mod.rs     shared assembler-backed test helpers
      vector_common/mod.rs
  neocisc32-emulator/
    Cargo.toml
    src/main.rs         CLI argument/file/report handling
    tests/cli.rs        binary integration tests
```

The implementation may split execution into more modules as it evolves. The API boundary is the
requirement: library logic has no stdout/stderr/file-argument dependencies,
and the CLI has no instruction semantics.

### Public library shape

The implemented shape is:

```rust
pub struct EmulatorConfig {
    pub memory_size: u32,             // default 64 MiB; multiple of 4 KiB; <= FFFFF000H
    pub entry: u32,                   // default 0
}

pub trait HostConsole {
    fn write_byte(&mut self, byte: u8);
}

pub struct Emulator<H: HostConsole = Vec<u8>> { /* state, memory, host, ... */ }

impl Emulator<Vec<u8>> {
    pub fn new(config: EmulatorConfig) -> Result<Self, ConfigError>;
}

impl<H: HostConsole> Emulator<H> {
    pub fn with_host(config: EmulatorConfig, host: H) -> Result<Self, ConfigError>;
    pub fn load_image(&mut self, address: u32, bytes: &[u8]) -> Result<(), LoadError>;
    pub fn step(&mut self) -> StepOutcome;
    pub fn add_breakpoint(&mut self, address: u32);
    pub fn remove_breakpoint(&mut self, address: u32) -> bool;
    pub fn clear_breakpoints(&mut self);
    pub fn tick_timer(&mut self, ticks: u64);
    pub fn raise_interrupt(&mut self, vector: u8) -> Result<(), InterruptError>;
    pub fn tlb_entry_count(&self) -> usize;
    pub fn state(&self) -> &MachineState;
    pub fn state_mut(&mut self) -> &mut MachineState;
}
```

`MachineState` exposes GPRs, EIP, EFLAGS, CPL/GIE/PE and saved trap state,
trap cause/PF address, all 256 gates, timer and PT_BASE state, debug
control/address/status registers, `VFP_CSR`, and the four 64-bit masks.
It also exposes the 32 512-bit vector data registers. The host console is available via
`host()`/`host_mut()`/`into_host()` alongside the retired-instruction counter,
config, memory, breakpoint management, timer ticks, external interrupt
injection, and the TLB entry count. Mutating state is intended for test
setup/debugger integration; it is not a backdoor used by the executor to
skip normal semantics.

`HostConsole` is an output-only callback/trait, for example
`fn write_byte(&mut self, byte: u8)`. The library never writes to stdout; a
CLI adapter forwards bytes to stdout, and tests collect them in a buffer.

### Step outcomes

Reference outcome vocabulary:

```rust
pub enum StepOutcome {
    Retired,                         // one instruction completed without a trap
    TrapDelivered(TrapInfo),         // synchronous exception/software trap delivered
    InterruptDelivered { vector: u8 },
    Stopped(StopReason),             // host breakpoint or guest shutdown
    Fatal(FatalReason),              // fatal architectural or bus/MMIO condition
}

pub enum StopReason {
    Shutdown { code: u8 },
    HostBreakpoint,                  // guest HOST_BREAK or host prefetch breakpoint
    AddressBreakpoint { address: u32 },
}
```

`TrapInfo` records the vector, error code, faulting/return EIP and, for
`#PF`, the faulting virtual address, so a debugger/tracer may inspect it.
The API produces `Retired`, `TrapDelivered`, `InterruptDelivered`, `Stopped`,
and `Fatal`. The distinctions must remain:
interrupt delivery, trap delivery, instruction retirement, host stop, and
fatal condition are not conflated.

The machine also exposes an `instructions_retired` counter. It increments
only when an instruction completes architecturally (including a completion
that immediately reports a host stop); trap/interrupt deliveries and
pre-fetch address breakpoints do not increment it.

## Initial state and state machine

There is no runtime reset in v1. Constructing a new `Emulator` produces the
initial state; a shutdown or fatal machine is terminal.

Initial state follows the manual's reset section and adds the choices needed
for a standalone image runner where the manual leaves values unspecified:

- CPL 0; `GIE=0`, `PE=0`, `SAVED_GIE=0`, `RET_CPL=0`, `DBG_EN=0`, `SIMD_EN=0`;
- CPUID fields, trap state, `PT_BASE`, timer state, debug registers/status
  zero; all gates disabled;
- `v0`–`v31` zero, all four masks zero, `VFP_CSR=0` (RND nearest-even, flags
  clear);
- GPRs `r0`–`r31` zero and `EFLAGS=0` (emulator convention);
- `EIP` set to the configured entry address; timer and external-interrupt
  pending sets empty; TLB empty;
- physical RAM empty/sparse-zero within capacity, host-control page
  initialized with ID/status behavior.

The initial EIP is not an ISA reset register value in the manual; it is a
host-selected startup address for this flat-image environment. A new machine
always reinitializes it from configuration.

Run conditions:

- **Runnable:** `step()` may execute/deliver.
- **Host breakpoint stop:** resumable by another `step()` unless the same
  prefetch breakpoint is still installed. A `HOST_BREAK` port stop is
  resumable and does not alter architecture state.
- **Shutdown:** terminal. Further `step()` calls report the same stop and do
  not fetch, execute, or tick.
- **Fatal:** terminal. Further `step()` calls report the same fatal reason
  and do not execute.

## Step algorithm and boundary ordering

`step()` is the single architectural boundary. It performs one boundary
action, not an unbounded run loop. At the start of a call:

1. If Shutdown/Fatal, return the existing stop/fatal outcome.
2. If EIP matches an installed host prefetch breakpoint, return
   `Stopped(AddressBreakpoint)` without changing EIP/registers/memory. These
   host debugger breakpoints are outside the architecture's debug mechanism.
3. Deliver at most one pending eligible hardware interrupt (timer/external)
   as `InterruptDelivered`. Delivery uses the normal gate/trap entry sequence
   and clears the source's pending state; no instruction is fetched or
   retired in this step.
4. Otherwise fetch/decode/execute one instruction.

Stage 2 implements step 3 and synchronous/software/hardware trap delivery.
An exception that cannot enter its gate becomes
`FatalReason::Architectural` at the faulting instruction address. Fetch
completion, predicate skipping, scalar read/write order, host-stop handling,
and retirement counting follow this ordering.

Instruction execution follows the manual's priority:

1. Fetch/decode the complete instruction; fetch starts at EIP and may cross
   pages/boundaries. Decode and schema errors produce `#UD` (or fetch errors
   `#PF`); fetch cannot cross into the host MMIO page.
2. Evaluate the predicate from current EFLAGS. A false predicate advances EIP
   by the complete valid length and performs no data access or data-dependent
   fault. Decode validation still happened.
3. Execute with architectural operand-read ordering, alignment/lock checks,
   paging, and arithmetic checks. Synchronous exceptions go through the gate
   delivery rules or become fatal if the gate is not usable.
4. Commit architectural results and post-instruction host requests. For a
   synchronous exception/trap or debug trap, effects are limited to what the
   manual specifies (including A/D page-walk metadata).

Post-instruction ordering:

1. A `HOST_EXIT`/`HOST_BREAK` request latched by a normally completed
   instruction is serviced before post-instruction architectural debug events.
   Exit takes priority over break. The outcome is `Stopped`; the instruction
   still counts as retired. The port requests do not set `DBG_STATUS` or
   `TRAP_CAUSE`.
2. Otherwise, if post-instruction data breakpoints or single-step produce
   `#DB`, deliver that synchronous debug trap and return `TrapDelivered`.
   The instruction's completed state changes remain (it is a trap).
3. Otherwise return `Retired`.

If the writing instruction faults or takes a software trap after writing
`HOST_EXIT`/`HOST_BREAK`, its pending exit/break request is discarded, and
normal architectural exception/trap handling wins. `HOST_TX` bytes already
emitted are side effects of the host device and are not rolled back. The
device registers themselves are not architectural CPU state.

Neither the library nor the CLI imposes an instruction-count limit. The CLI
continues until a shutdown/host-break request, an address breakpoint, a fatal
condition, or user interruption; a non-terminating guest therefore keeps
running.

## Timer, interrupts, and host event injection

Stage 2 implements the timer state, `tick_timer`, external-interrupt queue,
and gate delivery described here.

- `tick_timer(n)` applies `n` core-timer ticks in order. A tick increments
  `TIMER_COUNT` modulo 2^32 while `ENABLE=1`; on a compare match it sets
  `PENDING`, clears `ENABLE` for one-shot, or resets count to zero for
  periodic mode. Subsequent ticks observe the updated state. Host writes to
  `TIMER_COUNT`, `TIMER_COMPARE`, and `TIMER_CTRL_STATUS` behave per manual.
- A timer interrupt is requested only while `PENDING=1`, `IRQ_ENABLE=1`, and
  `VECTOR` is 16–255. Delivery requires `GIE=1`, an enabled gate, and
  target CPL not greater than current CPL. It uses the normal trap entry and
  clears `PENDING` when delivered.
- `raise_interrupt(vector)` queues an external hardware interrupt. Valid
  vectors are 16–255. External sources have no device semantics; they simply
  contribute pending vectors. No CLI flag is planned for external interrupt
  injection in v1; it is a library hook for tests/hosts.
- At a `step()` boundary, select the lowest vector among pending *eligible*
  timer/external sources. Ineligible sources remain pending. Delivery is one
  boundary action and does not retire an instruction.
- An instruction that writes timer/control state takes effect before the
  next boundary. Timer ticks from the CLI happen after a `Retired` outcome;
  they may set PENDING and make an interrupt eligible at the next step.
- Synchronous exceptions do not require `GIE`; gate DPL/TARGET rules and
  fatal cases follow Volume 2. Software `INT` ignores `GIE`; `INT 6` raises
  `#GP`, never `#VC`.
- Host-prefetch breakpoints are checked before interrupt delivery. Timer/
  external hardware interrupts are not delivered while a resumable host
  stop is being reported; after resumption, the next `step()` re-evaluates
  the boundary.

## Physical memory

### Sparse RAM

- RAM consists of lazily allocated, zero-initialized 4 KiB pages. Reading an
  unallocated page returns zero; writing allocates the page. The default
  installed size is 64 MiB; configuration requires a nonzero multiple of
  4096 bytes no larger than `FFFFF000H`.
- RAM covers physical addresses `[0, memory_size)`. The host MMIO page starts
  at `FFFFF000H` and is never backed by RAM. More than one MMIO page or a
  configurable MMIO base is not planned for v1.
- An access is checked as a complete architectural access (byte, dword, or
  vector component) against the selected region before side effects are
  committed. Unaligned ordinary RAM byte/dword accesses are allowed if the
  entire range is in RAM; they may span sparse pages. `CMPXCHG` retains its
  ISA-mandated locked-dword alignment check.
- An access that crosses the RAM end, wraps past `FFFFFFFFH`, or targets an
  invalid region raises fatal `BusError { access, address, size }`.
  `BusError` is not `#GP/#PF/#UD` and has no trap vector. The machine becomes
  terminal-fatal.
- Image loading uses the same capacity rules as RAM but never loads into the
  MMIO page. Overflow, load-address-plus-length outside RAM, or a configuration
  violating size/alignment is rejected before execution.

### Memory transactions and precision

- Ordinary multi-memory instructions perform source reads in source order,
  calculate, then write the destination; source reads precede writes. Implicit
  stack accesses follow the manual's per-instruction ordering.
- Register destinations update only after required memory accesses succeed.
  A faulting instruction does not partially update GPRs/EFLAGS/data memory.
  Vector 64-byte loads/stores are non-atomic byte-component operations in
  ascending address order, with complete prechecks for alignment/page
  containment and permission/fault behavior as specified by the manual.
- Locked memory `CMPXCHG` is one bounded atomic event for this single-core
  emulator: it checks destination dword alignment before paging, requires
  write permission on both comparison outcomes, reads a memory `newSrc`
  before the locked destination event, and commits destination/expected/flags
  together. There is no concurrency or external observer, but the
  architecture-visible fault ordering must match Appendix C.
- Page-table walks are physical RAM dword accesses. A walk touching the MMIO
  page or beyond RAM raises fatal `BusError`; a bad present/reserved entry
  raises architectural `#PF` with the manual's RSVD/P bits. A/D metadata
  updates are not rolled back by a later architectural fault, but ordinary
  data writes of a faulting instruction are.

## Host-control MMIO page

Base address: `FFFFF000H`. Registers are little-endian; byte offsets are from
the base. Only listed aligned accesses are valid.

| Offset | Register | Access | Result / action |
|:---:|:---|:---|:---|
| `00H` | `HOST_ID` | read dword | Returns `3233434EH`; memory bytes are `4EH 43H 33H 32H` (`N C 3 2`) |
| `04H` | `HOST_STATUS` | read dword | Bit 0 `TX_READY` = 1; bits 31:1 = 0 |
| `08H` | `HOST_TX` | write byte at `08H` or dword at `08H` | Calls the host console with the low eight bits of the written value |
| `0CH` | `HOST_EXIT` | write dword | Latch shutdown; low eight bits are the reported guest code |
| `10H` | `HOST_BREAK` | write dword | Latch a host-break request after the writing instruction completes |

All other offsets in `000H`–`FFFH` are reserved. Reads/writes with the wrong
direction, width, alignment, or reserved offset are fatal `BusError`s; they
must not silently read zero or ignore the write. The page is a physical data
device, not RAM, not executable, and not valid as a page-table root or
page-table page. No reset register is defined; offset `14H` remains reserved,
not a hidden reset interface.

Host-exit code semantics:

- The low eight bits of the dword written to `HOST_EXIT` are the guest exit
  code; higher bits are ignored. The emulator reports `Shutdown { code }`.
- The CLI prints/reports that code, but returns process exit status 0 for any
  normal simulation stop, including a nonzero guest code.
- `HOST_BREAK` takes no operand value semantics; any dword write requests a
  stop after the current instruction completes.
- `HOST_TX` is byte-oriented for programming convenience: both an 8-bit store
  at offset `08H` and an aligned 32-bit store at `08H` emit one low byte.
  There is no input/RX port and no host syscall vector.

The host page has no architectural side effects on trap/debug registers.
`HOST_BREAK` is distinct from:

- the ISA's execute/data debug breakpoints in `DBG_ADDR0`–`DBG_ADDR14`,
  which are checked by architectural debug rules and raise `#DB`;
- CLI/library host prefetch breakpoints, which stop execution before an
  instruction at an address without invoking a guest handler.

## Architectural implementation map

### Volume 1: base integer

The executor implements all 47 base families (48 schemas including
`RET imm32`) using core-decoded operands:

- byte/dword width and destination selection, source-first operands,
  two-memory-slot limit, in-place repeated operands, and implicit `r2` stack;
- exact ALU flags for add/subtract/ADC/SBB/logical/compare/test/inc/dec/neg,
  multiply flags, shift/rotate count masking and zero-count behavior, bit
  operations, bit scans, and `CMPXCHG`;
- signed division overflow and zero-divisor `#DE` after valid source reads,
  with no destination/flag changes on a fault;
- all addressing/descriptor forms including EIP-relative with optional index,
  with EIP-relative displacement based on the final `EIP_next`;
- `MOV`/`EFLAGS` special forms, `LEA` (no data access), `PUSH/POP/CALL/RET`,
  direct/indirect `JMP/CALL`, and `PRED` false-path behavior;
- precise memory access ordering and fault rollback for architectural state.

Base integer exceptions (`#DE`, `#UD`, `#GP` on misaligned locked `CMPXCHG`,
`#PF` once paging exists) use the system gate machinery in Stages 2+;
until gates exist, a synchronous exception enters the emulator's fatal
architectural state. Invalid fetched bytes are `#UD`; fetch BusError is
emulator-fatal.

### Volume 2: privileged scalar

Stages after base integer add:

- control-register file, CPUID read-zero fields, CMS fields and reserved-bit
  behavior, trap registers, gate handler/attribute pairs, and LDCR/STCR
  access classes;
- gate checks and trap entry with no hardware stack frame; `INT`/`IRET`,
  software trap vectors, `BP`, `#GP`/fatal rules, `#UD` for unassigned indexes
  (immediate vs register difference and predicate suppression);
- two-level MMU with 4 KiB/4 MiB mappings, PDE/PTE permissions, reserved-bit
  and malformed-entry faults, leaf A/D updates, and error-code construction;
- TLB model with exact invalidation events (PT_BASE write, CMS PE change,
  TLBINV all/va); ordinary page-table memory writes do not flush cached
  translations;
- core timer state/compare modes/PENDING W1C/IRQ gating and timer vector
  delivery; host-driven ticks only;
- CPL 3 debug: `CMS.DBG_EN`, `DBG_CTRL`/address layout, `DBG_STATUS` snapshot,
  execute/data breakpoint priorities, single-step after successful
  instruction completion, false-predicate rules, and `BP`/`INT 5` behavior;
- external interrupt queue API for vectors 16–255.

### Volume 3: SIMD

SIMD is delivered after scalar/privileged behavior is stable:

- 32 × 512-bit vector registers and four 64-bit masks; full-width operations
  only; exact lane layouts for int8/uint8 through fp64 and raw blocks;
- vector load/store/broadcast/move/select/mask/compare operations; 64-byte
  alignment and single-page containment → `#GP` before paging; byte-component
  ordering and precise faults;
- `SIMD_EN` disabled check and `#VC` priority after complete decode and
  predicate; false predicates skip; vector/mask/VFP_CSR control accesses are
  blocked; vector state remains unchanged on exception;
- `VFP_CSR.RND` and sticky flags, canonical quiet NaNs, signed-zero semantics,
  subnormals, min/max non-NaN behavior, single-rounding FMA, all conversions,
  exact constant bit patterns, and all type-class restrictions;
- integer vector arithmetic/shift/rotate/multiply/divide logic, including
  lowest-failing-lane/reason cause for SIMD `#DE`.

#### Floating-point implementation policy

Host `f32`/`f64` operators are insufficient as the sole implementation:
they do not expose all dynamic rounding modes or sticky IEEE flags, and
naively composed operations can double-round. The emulator uses a dedicated
bit-exact software floating-point layer for add/subtract/multiply/divide/
sqrt/min/max/FMA/conversions. It decodes IEEE fields explicitly, keeps exact
intermediate values in an arbitrary-precision integer, rounds in all four
modes, produces flags, canonicalizes NaNs, and covers subnormals, signed
zero, infinities, overflow, underflow, and inexact results. Integer lane
arithmetic is independent of that layer.

Underflow (`UE`) uses the IEEE 754 tininess-after-rounding choice: `UE` is set
when the rounded result is subnormal (or zero) and the operation is inexact.
This implementation choice is fixed for deterministic replay. The full test
matrix includes direct edge vectors and deterministic randomized comparisons
against the host IEEE-754 engine in round-to-nearest-even mode.

## CLI behavior

Implemented command:

```text
neocisc32-emulator [options] IMAGE.bin

  --load-address ADDRESS
  --entry ADDRESS
  --memory-size BYTES
  --break ADDRESS            repeatable
  --timer-ticks-per-step N
  --trace
  --dump-state
  --version
  -h, --help
```

- Defaults: load address 0; entry = load address; memory 64 MiB; timer ticks
  per step 0; no host breakpoints. Address and size values accept decimal,
  `0x` hex, and trailing-`H` hex.
- The input is read as a flat image and loaded into RAM at `--load-address`.
  `--entry` sets initial EIP. There is no ELF/object/relocation/command-line
  loader for symbols.
- Guest TX output goes to stdout unchanged. Status, diagnostics, trace, and
  final state go to stderr. Normal stop exits 0; fatal architectural/bus/
  runtime error exits 1; CLI/IO/load error exits 2. Guest exit codes are
  reported and never override the CLI return code.
- There is no instruction-count limit or `--max-steps` option. The CLI runs
  until a guest/host stop, a host address breakpoint, a fatal condition, or
  user interruption. The retired-instruction counter is still reported.
- `--timer-ticks-per-step N` adds N host timer ticks after a `Retired`
  outcome; it does not tick after trap/interrupt/host-stop outcomes.
- `--break ADDRESS` installs a host prefetch breakpoint. It is separate from
  CPL 3 debug registers and `HOST_BREAK`.
- `--trace` and `--dump-state` text is deterministic and line-oriented;
  its labels and format are frozen by the CLI tests. Trace/state
  text must never be mixed into stdout console output.

## Implementation stages

### Stage 0 — Design baseline

**Status: complete.**

Write the workspace rules, README, and this design. No source code yet.

Exit condition: documents agree on scope, host MMIO ABI, CLI, and boundaries;
the design is committed locally and the tree is clean.

### Stage 1 — Base-integer emulator and host runner

**Status: complete.** The workspace has 52 tests: 6 library unit tests,
41 library integration tests, and 5 CLI integration tests. Formatting, strict
Clippy, and release build pass on Rust 1.100.1.

Create the Cargo workspace and crates; implement:

- sparse RAM and physical bus with host MMIO addressing, validation, and
  fatal BusError behavior;
- host-control ID/STATUS/TX/EXIT/BREAK and HostConsole output adapter;
- machine state, reset initialization, step state machine, and CLI image
  loading/run/reporting;
- all Volume 1 integer instruction behavior and flags, memory/stack/control
  flow, predicates, two-slot ordering, atomic `CMPXCHG`;
- base synchronous-exception detection and fatal fallback until Stage 2
  gates/traps exist;
- Stage 1 tests using assembler dev-dependency programs and direct unit cases.

Exit condition: flat integer programs run, produce host TX, terminate via
HOST_EXIT/HOST_BREAK/host address breakpoint, and report state/fatal correctly; every
Volume 1 family and flag path has tests; BusError/MMIO rules are tested.

### Stage 2 — Complete scalar privileged architecture

**Status: complete.** All 55 scalar schemas execute. The workspace has 94
tests: 6 library unit tests, 82 library integration tests, and 6 CLI
integration tests. The Stage 2 addition covers control-register permissions,
gate/trap entry and IRET, timer modes and interrupt delivery, two-level
MMU/TLB faults and invalidation, and CPL 3 debug priority and single-step.

Add all system instructions, CR/gate/trap behavior, timer, MMU/TLB, debug,
external interrupt queue, and CPL 3 semantics. Extend CLI timer options and
state dumps to privileged state. Exit condition: all 55 scalar schemas
execute; gate/trap/IRET, timer modes, page faults/A-D/TLB, and debug
priority tests pass; no architectural behavior relies on host timing.

### Stage 3 — Complete SIMD architecture

**Status: complete.** All 59 VOPs, vector masks, SIMD memory rules, SIMD
conversion groups, constants, and software IEEE-754 arithmetic are
implemented. The final workspace has 134 tests; the stage added tests for all
vector families, directed rounding, sticky flags, NaN canonicalization,
overflow/underflow, signed zero, conversions, SIMD_EN/#VC, and vector debug
events. The software float tests include deterministic randomized
host-reference comparisons in round-to-nearest-even mode.

Add vector state, all 59 VOPs, masks, SIMD control/VC priority, alignment/
containment faults, integer lane semantics, and bit-exact floating-point/
conversion/flag behavior. Exit condition: full 59-VOP test matrix plus
IEEE-754 rounding/NaN/flag cases pass; `SIMD_EN/#VC` and vector fault-precision
paths pass; all 114 total schemas are covered.

### Stage 4 — Hardening

**Status: complete.** Documentation, dependency checks, formatting, strict
Clippy, the complete workspace test suite, and the release build are green.

Complete conformance regression vectors, multi-instruction scenario tests,
CLI golden tests, deterministic replay checks, release builds, and user
documentation. Exit condition: full workspace tests, fmt/clippy, and release
build pass; no known architecture deviation or untested claimed feature
remains.

## Verification strategy

The default test suite will be self-contained and deterministic:

- **Core-state unit tests:** reset values, register accessors, memory sparse
  behavior, MMIO decode, BusError, breakpoint and step-boundary ordering.
- **Instruction tests:** for every Volume 1 family/flag/operand form, plus
  direct boundary cases (zero counts, signed/unsigned extremes, carries,
  overflow, alias/repeated destination, two memory slots, fault precision).
- **System tests:** programs using gates, `INT`/`IRET`, LDCR/STCR, timer
  modes, page tables/large pages, TLB invalidation, CPL 3 debug and
  single-step. Each expected result is based on the manual, not solely on a
  self-comparison.
- **Vector tests:** every VOP/type class, lane operations, masks, alignment/
  page-containment, SIMD_EN/#VC and divide-error cause, plus bit-exact FP
  cases under every rounding mode and IEEE flag.
- **Host/CLI tests:** temp image files, captured stdout/stderr, guest TX bytes,
  shutdown/break/step-limit/fatal exit codes, memory limits, load/entry
  addresses, host breakpoints, timer tick flags, and deterministic listings.
- **Assembler integration:** use `neocisc32-asm` only in dev-dependencies to
  create small programs; verify expected register/memory/flag/fault outcomes
  directly. Do not require either sibling repository at runtime.

Where useful, include known-answer programs written in assembly and expected
end-state snapshots. Property tests must be deterministic (fixed seeds) and
must not introduce concurrency or wall-clock dependence.

## Risks and control points

| Risk | Control |
|:---|:---|
| Floating-point rounding, flags, and FMA are hard to match | Dedicated bit-exact software FP module; stage split; exhaustive edge-vector matrix |
| Precise-fault ordering is lost in an ad-hoc interpreter | Central step/commit boundary, read-before-write transactions, explicit exception precedence tests |
| MMIO side effects happen on faulting instructions | Immediate TX only; latched exit/break committed on normal completion and discarded on fault; explicit tests |
| TLB hides page-table updates or invalidates too early | Full-associative cache model with exact invalidation events and stale-mapping tests |
| Guest convenience leaks into ISA | Host page is physical MMIO, not a new instruction/control register; document as platform ABI |
| Bus errors confused with architectural traps | Separate `BusError`/`Fatal` types and no fabricated vectors; tests assert both kinds |
| Hypervisor-style features creep into scope | Explicit non-goals; stages and maintainer decision list |
| Tests depend on sibling checkouts or host FPU | Dev-dependency only; self-contained fixtures; software FP path |

## Questions already resolved

1. coverage: full v1.0.0 in stages;
2. workspace: reusable library + thin CLI;
3. host control: physical MMIO page with console output, shutdown, and host
   breakpoint; no resettable machine and no input port;
4. timer: host-explicit ticks with optional per-retired-instruction CLI ticks;
5. memory: sparse pages with capacity, fatal BusError outside RAM/MMIO;
6. guest exit codes are reported data; normal simulation stops return CLI 0.

Any later question must identify a concrete ambiguity in the manual or a
change to one of these project-owned contracts; do not reopen settled choices
implicitly.
