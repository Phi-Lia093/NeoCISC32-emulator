# CLAUDE.md — Project Rules for AI Agents and Collaborators

This file is mandatory reading before changing `NeoCISC32-emulator`. It
protects the architectural boundary, the shared-codec reuse policy, the
host-control ABI, the deterministic execution model, and the staged delivery
plan.

## Mission and hard boundaries

`NeoCISC32-emulator` is a Rust architectural emulator for NeoCISC32 revision
1.0.0. It executes flat binary images and exposes reusable CPU/machine state
through a library plus a command-line frontend.

- **MUST NOT** modify the ISA manual, the separate ISA repository, or the
  assembler/disassembler repositories from this project. The ISA manual and
  `neocisc32-isa` codec are external sources of truth.
- **MUST NOT** vendor the ISA manual, PDFs, or third-party reference
  materials into this repository.
- **MUST NOT** add an assembler, disassembler, compiler, linker, operating
  system, bootloader, or device framework to this repository. The assembler
  may be used only as a dev-dependency for writing tests.
- **MUST NOT** duplicate opcode tables, operand tag constants, vector type
  tables, instruction decoding, or schema validation already provided by
  `neocisc32-isa`.
- **MUST NOT** invent or alter ISA behavior to make host integration easier.
  Host services use the explicit MMIO page defined below and never change
  instruction semantics.
- **MUST NOT** add hardware timing, pipeline, cache, or speculative-execution
  models. The emulator is instruction-level and deterministic.
- **MUST NOT** reintroduce Python or another parallel implementation. The
  project is Rust-only, licensed GPLv3.

Conversation with the maintainer may be Chinese. Repository prose, source
comments, docstrings, diagnostics, and commit messages **MUST** be standard
American English (`en_US`).

## Sources of truth and synchronization

- The normative architecture is **NeoCISC32 v1.0.0** in the separate
  `../NeoCISC32` checkout. Read the Markdown sources, including the relevant
  appendices, before implementing architectural behavior.
- The shared codec is
  `../NeoCISC32-assembler/crates/neocisc32-isa` at workspace version `0.2.0`.
  The emulator consumes its `Instruction`, `Opcode`, `Operand`, `Address`,
  `VectorType`, `encode`, and `decode_one` API. Do not fork its tables.
- The emulator's own contracts are `README.md` and `docs/DESIGN.md`. If an
  implementation change alters the library API, CLI, host MMIO ABI, stop
  behavior, or diagnostics, update both documents and tests together.
- If the manual is ambiguous or contradicts the shared codec, stop and record
  the concrete question for the maintainer. Do not guess and do not patch the
  assembler repository from here.
- Keep the sibling emulator boundary up to date in both projects: this
  repository may depend on `neocisc32-isa`; `neocisc32-isa` must never depend
  on the emulator. The assembler repository may mention the emulator only in
  documentation.

## Frozen design baseline

The maintainer answered the initial design questions on 2026-12-21. Do not
reverse these decisions without explicit approval:

1. **Coverage:** complete v1.0.0, delivered in stages: base integer execution,
   then complete scalar privileged/debug/MMU/timer behavior, then SIMD.
2. **Shape:** Cargo workspace with a reusable `neocisc32-emu` library and a
   thin `neocisc32-emulator` CLI. The library depends on `neocisc32-isa`.
3. **Host control:** a physical MMIO page at `FFFFF000H`–`FFFFFFFFH`, with
   output-only console, shutdown, and host breakpoint request. There is **no
   HOST_RESET** register or runtime reset feature.
4. **Host I/O:** console output only. There is no RX/input port and no
   built-in host syscall ABI.
5. **Guest exit code:** reported as data; the CLI returns 0 for normal
   simulation stops, including nonzero guest shutdown codes.
6. **Timer:** host-driven `tick_timer(n)` plus optional CLI ticks after each
   retired instruction. No wall-clock timer, asynchronous thread, or device
   timing source.
7. **Memory:** sparse zero-initialized 4 KiB physical pages within a
   configured capacity (default 64 MiB). Uninstalled physical access and
   unsupported MMIO access are fatal emulator `BusError`s, not ISA traps.
8. **Execution:** single-core, sequential, deterministic, instruction-level;
   no cycle timing, caches, or pipeline.
9. **Dependencies:** Rust 1.79 or newer, edition 2021, GPLv3, no third-party
   runtime crates planned. A dependency that changes the core policy requires
   maintainer approval.

## Host-control memory map

The host page is selected by **physical** address, not by a virtual
address/MMIO bypass. RAM ends at or below `FFFFF000H`; the host page is not
page-table memory and not executable memory.

| Offset | Register | Allowed access | Semantics |
|:---:|:---|:---|:---|
| `00H` | `HOST_ID` | read dword, aligned | returns `3233434EH` (memory bytes `4EH 43H 33H 32H`, `N C 3 2`) |
| `04H` | `HOST_STATUS` | read dword, aligned | bit 0 `TX_READY` is 1; bits 31:1 are 0 |
| `08H` | `HOST_TX` | write byte at `08H` or dword at `08H` | emits low 8 bits as one console byte |
| `0CH` | `HOST_EXIT` | write dword, aligned | low 8 bits are the reported guest exit code; latches shutdown |
| `10H` | `HOST_BREAK` | write dword, aligned | latches a host-break stop after the writing instruction |

Offsets `14H`–`FFFH` are reserved. Any other offset, wrong size, wrong
direction, or unaligned access is a fatal `BusError`. Reads of
`HOST_TX`/`HOST_EXIT`/`HOST_BREAK`, writes to `HOST_ID`/`HOST_STATUS`, and
byte writes to EXIT/BREAK are invalid. No reset semantics are implied by any
reserved offset.

`HOST_TX` is an immediate host side effect. Exit/break requests are latched
and serviced only after the writing instruction completes normally; if that
instruction raises an architectural exception/trap, discard its pending
exit/break request (console bytes already emitted remain). If both requests
are pending, exit wins over break. These requests are outside architectural
trap/debug state.

## Execution architecture rules

### State and boundaries

- Put CPU architectural state, physical memory/TLB, host control handling,
  timer, and execution in `neocisc32-emu`. Put arguments, file loading,
  stdout/stderr, trace/state formatting, and process exit codes in the CLI.
- Keep the library usable without filesystem or terminal I/O. Host console
  output goes through a trait/callback and tests use an in-memory collector.
- Default state is the architectural reset state: CPL 0; `GIE=0`, `PE=0`,
  `SAVED_GIE=0`, `RET_CPL=0`, `DBG_EN=0`, `SIMD_EN=0`; CPUID/trap/timer/PT_BASE/
  debug state zero; `v0`–`v31` and masks zero; `VFP_CSR=0`; all gates
  disabled. The emulator additionally initializes GPRs and EFLAGS to zero
  and EIP to its configured entry because the manual does not define those
  values for this standalone image runner.
- `step()` is the public boundary. It must not fetch/execute the next
  instruction before resolving stop and eligible-interrupt events at the
  boundary. A hardware interrupt delivery is its own step outcome and does
  not retire an instruction.
- Synchronous exceptions, software traps, instruction completion, and debug
  events must follow the manual's precise-fault, debug-priority, and
  trap-delivery rules. Do not let a simulated errno/panic stand in for an
  architectural exception.
- A synchronous exception that cannot enter its gate is a fatal machine state.
  Hardware interrupts remain pending when ineligible. A fatal or shutdown
  state is terminal until a new emulator instance is constructed.
- No host reset operation is planned. Constructing a new machine is the
  host-side reset. Do not add a reset port or `reset()` API without approval.

### ISA reuse

- Fetch bytes and call `neocisc32_isa::decode_one`. Do not parse tags,
  descriptors, vector headers, or opcode maps again.
- Match execution on the typed `Instruction`/`Opcode` from the core. If a
  required enum or helper is missing, raise it as an assembler-repository
  change rather than copying the table locally.
- Operand and address values from the core are already decoded canonical
  values. The executor must still implement architectural permission, memory,
  privilege, and flag semantics.
- The core encoder may be used to validate typed instructions in tests, but
  the emulator must not re-encode fetched bytes to execute them.
- Use the assembler only in dev-dependencies or integration tests to build
  small programs. The emulator runtime must not depend on the assembler front
  end.

### Flags and arithmetic

- Implement all five defined flags (`CF`, `PF`, `ZF`, `SF`, `OF`) with the
  manual's formulas, including zero counts, aliases, and all widths. No flag
  may be accidentally inherited from the host.
- Prefer explicit wrapping/checked integer arithmetic and `u64`/`u128`
  intermediates over host overflow behavior. Boolean flags must be computed
  from results or explicitly supplied operands, never read from host status
  registers.
- Preserve read-before-write ordering for in-place operands, two memory
  slots, implicit stack operations, and `CMPXCHG`. A faulting instruction
  must not commit partial GPR/EFLAGS/data-memory effects; page-walk A/D
  updates are the documented exception.
- The sequential memory model has no concurrency in this single-core
  emulator. Locked `CMPXCHG` still checks destination dword write permission
  on both outcomes and natural alignment before paging.
- Read-before-write and precise-fault behavior for vector 64-byte accesses
  follows Volume 3 and Appendix C.

### Privileged architecture

- Control registers use the full 32-bit index and access classes in Volumes 2
  and 3. CPUID fields read zero; gates occupy `10000H`–`101FFH` as handler/
  attribute pairs. LDCR/STCR immediate-index validation is already in the
  codec; register-index validation happens at execution time and is
  suppressed by a false predicate.
- Trap entry saves only `TRAP_EIP`, old CPL in `RET_CPL`, old GIE in
  `SAVED_GIE`, sets the new CPL from the gate, clears GIE, writes
  `TRAP_CAUSE`, writes `PF_ADDR` only for `#PF`, and sets EIP to the handler.
  It never pushes memory, changes rSP/GPRs/EFLAGS, or changes the page-table
  root.
- Gate checks, fatal-stop behavior, `INT 6` -> `#GP`, `#VC` hardware-only
  behavior, `IRET` return checks, and debug-only-at-CPL3 rules follow the
  manual. Do not add a priority schemer, ASID, or extra trap frame.
- Paging uses two-level 10/10/12 translation, 4 MiB large PDEs, combined
  PDE/PTE permissions, leaf A/D updates, and reserved-bit faults. A TLB may
  cache translations; cached entries may be stale until the exact manual
  invalidation events. TLBINV and PE-change/PT_BASE rules must be tested.
- Timer ticks come only from host `tick_timer(n)`. Model each tick in order:
  increment while enabled; on a match, set PENDING; one-shot clears ENABLE;
  periodic resets count to zero. PENDING W1C and vector validation are
  architectural.
- Timer/external hardware interrupts are eligible only at CPL-safe
  instruction boundaries, with `GIE=1`, enabled gate, and target CPL ≤ current
  CPL. Select the lowest eligible vector. Do not deliver a timer interrupt
  through vector 0–15.
- Diagnostic debug state (`DBG_CTRL`, addresses, status) is architectural;
  host prefetch breakpoints and `HOST_BREAK` must not write those registers.
- Execute breakpoints are checked after fetch/decode, before instruction
  execution, and are not suppressed by a false predicate. Data breakpoints
  and single-step are post-completion traps. Preserve the documented priority.

### SIMD and floating point

- Vector state is 32 × 512-bit registers and four 64-bit masks. All vector
  operations use full-width lanes; there are no vector-length or subregister
  modes. `VEXT` and lane type conversion rules come from the core/manual.
- `SIMD_EN=0` blocks every actual vector/mask/`VFP_CSR` state access and
  produces `#VC` after successful decode and predicate evaluation. A false
  predicate suppresses it; invalid encoding still raises `#UD` before it.
  Vector memory alignment/page containment raises `#GP` before paging.
- Implement floating-point operations bit-exactly, not by assuming the host
  FPU's rounding or flags. `VFP_CSR.RND` has four modes; sticky IEEE flags,
  canonical quiet NaNs, signed zero, subnormals, min/max, fused multiply-add
  with one rounding, and conversions must match Volume 3. Use a dedicated
  software floating-point module or an explicitly approved exact dependency;
  never silently restrict to round-to-nearest.
- Integer vector divide/remainder errors report the lowest failing lane and
  reason in `TRAP_CAUSE[31:8]`; destination vector remains unchanged on
  `#DE`.
- Vector constants are exact inline bit patterns, not host math-library
  calls.

### Memory and bus rules

- Sparse RAM uses 4 KiB pages, zero-initialized on demand. Reads of
  unallocated pages return zero. Writes allocate. Memory capacity is a
  multiple of 4 KiB and must not overlap the MMIO page.
- A RAM access must be fully within `[0, memory_size)`. An access crossing
  that end is a fatal `BusError`; there is no partial write. A byte/dword
  ordinary RAM access may be unaligned unless the ISA's locked `CMPXCHG`
  rule requires alignment; do not add a generic alignment fault.
- MMIO is checked at the physical address stage before RAM. It is data-only:
  instruction fetch and page-table walks on the MMIO page are `BusError`s.
  MMIO register decoding must reject unsupported size/direction/alignment
  before producing any side effect.
- `BusError` is an emulator/runtime fatal condition, not an architectural
  exception. It must report access kind, physical address, and size without
  inventing a trap vector.
- Preserve the distinction between architectural `#PF/#GP/#UD/#DE/#DB/#VC`
  and emulator `BusError/Fatal`.

## CLI and artifact rules

- The CLI loads exactly one flat binary at `--load-address` (default 0) and
  starts at `--entry` (default load address), with optional `--break`
  addresses, `--trace`, and `--dump-state`. `--timer-ticks-per-step` is
  accepted only once the Stage 2 timer exists; the Stage 1 CLI rejects it.
- There is no instruction-count limit or `--max-steps` option. Execution
  continues until a guest/host stop, an address breakpoint, a fatal
  condition, or user interruption.
- Default console output goes to stdout unchanged; reports, diagnostics,
  trace, and state dumps go to stderr. A guest `HOST_EXIT` code is reported
  there and does not become the CLI process exit code.
- Exit status: 0 for a normal simulation stop (guest shutdown, host breakpoint,
  or host address breakpoint), 1 for fatal architectural/bus/runtime errors,
  2 for CLI/file/load errors. User-facing failures must not expose Rust
  panics or backtraces.
- Image loading rejects ranges outside installed RAM, including overflow and
  MMIO. There is no ELF/object/symbol/relocation loader.
- Every CLI behavior in this document is a requirement once the
  corresponding implementation stage exists. Keep unimplemented commands
  out of tests/docs as if they worked.

## Verification requirements

Before claiming a stage is complete, run:

```text
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

If clippy is unavailable, report that explicitly. Also run `git diff --check`
and inspect the exact diff. The default suite must not need the ISA or
assembler checkout at runtime; assembler-based test programs are compiled as
dev-dependencies or fixture bytes.

The suite must cover, by the completion of each relevant stage:

1. state reset values, memory capacity validation, sparse zero pages, page
   boundaries, MMIO decode, and fatal `BusError` without partial effects;
2. every scalar opcode/family: width forms, flags, immediates, special
   registers, memory operands, two-slot order, in-place forms, control flow,
   and precise exception behavior;
3. every system/debug instruction: gate delivery/fatal cases, no-stack trap
   entry, `IRET`, LDCR/STCR access checks, timer compare modes, paging/MMU
   permissions, reserved-bit faults, A/D updates, and TLB invalidation/stale
   semantics;
4. CPL 3 debug priorities, execute/data breakpoints, single-step, `BP`/`INT`
   behavior, DBG_STATUS update, and no debug events from CPL 0–2;
5. every vector VOP and type class, vector memory alignment/page containment,
   masks, conversions, SIMD_EN/#VC priority, and vector divide error cause;
6. floating-point bit-exact cases for all rounding modes, signed zero,
   subnormals, infinities, NaNs, flags, min/max, FMA, and conversions;
7. host control ABI: ID/status values, TX immediate output, exit/break
   latching, precedence, fault-discard, CLI exit/report behavior, timer tick
   options, and host breakpoint behavior;
8. deterministic replay from identical initial config/image/host callbacks,
   without wall-clock, randomness, or thread scheduling.

Expected values come from the ISA manual or independently reviewed vectors,
not from reusing the execution path as its own oracle. Tests using the
assembler to form a program should still assert architectural results
explicitly.

On the maintainer's Windows workstation, Cargo/rustc are in the MSYS2 UCRT64
toolchain: add `C:\msys64\ucrt64\bin` to `PATH` or run its `cargo.exe`
directly. Git is at `C:\msys64\usr\bin\git.exe` if not on `PATH`.

## Language and style

- Prose and identifiers are standard American English. Use RFC 2119 keywords
  only for normative requirements.
- Use code formatting for mnemonics, registers, opcodes, tags, fields,
  flags, directives, types, and filenames.
- Prose hexadecimal values use a trailing `H`; byte encodings use uppercase
  hex with no `H` within byte groups. Source examples may use either
  documented literal form consistently.
- State current behavior directly. Do not compare this architecture with
  older architectures or removed formats.
- Keep manual quotations short. Explain emulator behavior in original text
  and cite the relevant manual section instead of copying prose.

## Git and repository hygiene

- Use Git for this repository; do not rewrite history, force-push, amend
  published commits, or push without an explicit maintainer request.
- Commit messages are American English. Review `git diff --check`, the exact
  staged file list, and the test results before each commit.
- Keep `/target/`, generated binaries/listings/traces, editor clutter, and
  local tooling out of version control. `Cargo.lock` will be tracked once the
  workspace exists.
- Do not commit an ISA checkout, PDF manuals, private reference material, or
  machine-specific source paths.

## Decision control

Ask the maintainer before changing:

- the crate layout, the `neocisc32-isa` reuse boundary, or the deterministic
  single-core execution model;
- the host MMIO page address/map, TX-only I/O, missing reset, guest exit-code
  reporting, or host breakpoint semantics;
- memory model/capacity defaults, timer tick model, CLI options, exit code
  policy, or output channel conventions;
- the staged coverage order or adding an external dependency;
- license, ISA interpretation when sources conflict, or any non-ISA guest
  ABI/syscall/device feature.

The maintainer's answers in the design baseline are decisions, not
suggestions. Remaining implementation choices inside those boundaries may
proceed without another question.

## Current state and next milestone

- **Current state:** Stage 1 is implemented and tested. The Cargo workspace
  contains `neocisc32-emu` (library) and `neocisc32-emulator` (CLI). All
  Volume 1 base-integer schemas, explicit flag rules, sparse RAM, host MMIO
  console/shutdown/break, host breakpoints, flat-image loading, and precise
  base-exception/fatal behavior are present. The workspace has 52 tests,
  including assembler-built program tests and CLI integration tests.
  Privileged instructions, gates/traps, timer, MMU/TLB, debug, interrupts,
  and SIMD are not implemented yet; valid instructions from those groups stop
  with the emulator's `Unimplemented` fatal reason. There is no runtime reset
  or instruction-count limit.
- **Next milestone:** Stage 2, complete scalar privileged architecture. Build
  the control-register/gate/trap state first, then timer and MMU/TLB, debug,
  and external interrupt injection. Preserve the Stage 1 base integer tests
  while changing architectural exceptions from fatal fallback to handler
  delivery. Do not add SIMD before Stage 2 is green.
- **Dependency handoff:** the assembler repository at commit `375fd45`
  exposes `neocisc32-isa` version 0.2.0 with `decode_one`, typed instructions,
  and the full 55+59 table set; use it rather than copying its tables.
