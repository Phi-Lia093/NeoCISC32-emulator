# NeoCISC32 Emulator

`NeoCISC32-emulator` is the Rust architectural emulator for the
[NeoCISC32 instruction set architecture](https://github.com/Phi-Lia093/NeoCISC32),
revision 1.0.0. It executes flat binary images produced by
[NeoCISC32-assembler](https://github.com/Phi-Lia093/NeoCISC32-assembler) and
uses the assembler repository's `neocisc32-isa` crate for instruction
decoding, operand types, opcode tables, and architectural metadata.

## Status

**All implementation stages are complete:** the emulator covers the full
v1.0.0 scalar and SIMD architecture, including all 55 scalar schemas, all 59
vector VOPs, privileged/scalar debug behavior, two-level paging, the software
IEEE-754 floating-point unit, and the flat-image CLI. The workspace has 134
tests. This README, [CLAUDE.md](CLAUDE.md), and [docs/DESIGN.md](docs/DESIGN.md)
define the implemented behavior and its maintenance contract.

## Scope

The emulator implements the complete v1.0.0 architecture:

- 32-bit single-core integer execution with all 47 base families, including
  byte/dword operations, memory and EIP-relative addressing, predicates,
  control transfer, flags, and atomic memory `CMPXCHG`;
- the complete privileged scalar architecture: control registers, gates,
  traps, two-level MMU and TLB, core timer, and CPL 3 debug support;
- all 59 vector operations, vector masks and control state, `#VC`/`SIMD_EN`
  behavior, and the full floating-point rounding and flag semantics.

The emulator is an **architectural, instruction-level, deterministic**
single-core machine. It does not model pipeline timing, caches, speculative
execution, or an external interrupt controller. The ISA manual defines
architectural results, not cycle timing.

## Workspace

```text
NeoCISC32-emulator/
  Cargo.toml                         workspace
  crates/
    neocisc32-emu/                   reusable emulator library
      src/emulator.rs                step loop, scalar execution, traps, bus
      src/memory.rs, host.rs         sparse RAM and host-control device
      src/flags.rs, state.rs, tlb.rs flag rules, machine state, translation cache
      src/vector.rs, float.rs        vector execution and software IEEE-754
      src/bigint.rs                  exact integer engine for float rounding
      tests/                         architectural integration tests
    neocisc32-emulator/              command-line frontend
      src/main.rs                    file/argument handling and reports
  docs/DESIGN.md
  CLAUDE.md
```

- `neocisc32-emu` owns CPU state, physical memory, execution, traps, timers,
  debug state, MMU/TLB, vector state, the software floating-point unit, and the
  host-control device. It depends on `neocisc32-isa` and has no CLI or
  file-loading logic.
- `neocisc32-emulator` is the `neocisc32-emulator` binary. It loads the flat
  image, configures the library, runs it, and prints console/report output.

The runtime dependency on the assembler repository is:

```toml
neocisc32-isa = { path = "../../../NeoCISC32-assembler/crates/neocisc32-isa" }
```

The tooling workspace is GPLv3, as is this repository. No third-party Rust
crates are used by the emulator; the assembler is a development-only test
dependency.

## Command line

```text
neocisc32-emulator [options] IMAGE.bin

  --load-address ADDR          Physical address for the flat image (default 0)
  --entry ADDR                 Initial EIP (default: load address)
  --memory-size BYTES          Installed RAM size (default 64MiB)
  --break ADDR                 Host breakpoint address; repeatable
  --timer-ticks-per-step N     Timer ticks after each retired instruction (default 0)
  --trace                      Trace execution to standard error
  --dump-state                 Print final architectural state to standard error
  --version
  -h, --help
```

Address and size arguments accept decimal, `0x` hexadecimal, or trailing-`H`
hexadecimal. The image is a raw flat binary; there is no ELF, object-file, or
linker loader. Guest console output goes to standard output unchanged.
Status, diagnostics, optional trace, and optional state dumps go to standard
error, keeping standard output usable as guest text output.

The CLI returns 0 for a normal simulation stop, even when a guest shutdown
request carries a nonzero code. It returns 1 for a fatal architectural or
bus error, and 2 for command-line, file, or loading errors. The guest exit
code is reported in the final status; it is not used as the process exit
code. There is no instruction-count limit: execution continues until a host
shutdown/breakpoint request, a host address breakpoint, or a fatal condition.

The `tick_timer` and `raise_interrupt` APIs are available to library hosts.

## Host-control MMIO page

The emulator reserves one physical 4 KiB page at
`FFFFF000H`–`FFFFFFFFH` as a memory-mapped host device. It is not RAM and is
not part of page-table walks or instruction fetch. When paging is enabled,
the operating system may map a virtual page to this physical page.

Registers are little-endian and must be accessed at their listed size and
alignment. Unsupported offsets, sizes, directions, or unaligned accesses
produce a fatal emulator `BusError`, not an ISA exception.

| Offset | Name | Access | Behavior |
|:---|:---|:---|:---|
| `00H` | `HOST_ID` | read dword | Reads `3233434EH`, whose bytes are `N C 3 2` |
| `04H` | `HOST_STATUS` | read dword | Bit 0 is `TX_READY` and currently always reads 1; other bits are zero |
| `08H` | `HOST_TX` | write byte or dword | Emits the low 8 bits as one console byte |
| `0CH` | `HOST_EXIT` | write dword | Requests shutdown; low 8 bits become the reported guest exit code |
| `10H` | `HOST_BREAK` | write dword | Request a host breakpoint stop after the writing instruction completes |

Offsets `14H`–`FFFH` are reserved. **There is no reset register in v1.**

Console writes take effect as the access is performed. Exit and break
requests are latched and applied only after the writing instruction
completes normally. If that instruction raises an architectural exception or
trap, its pending exit/break request is discarded; already-emitted console
bytes are not rolled back. If both stop requests are pending, exit takes
priority. Host-control requests are not architecture traps and do not change
architectural exception/debug state.

## Execution model

- The library exposes a `step()` operation that executes one instruction,
  delivers one eligible hardware interrupt, or reports a trap/host/fatal
  outcome at the architectural boundary. Synchronous exceptions and software
  traps enter their configured gates; an unusable gate or a disabled
  synchronous-exception handler becomes fatal architectural state.
- `tick_timer(n)` advances the core timer explicitly and external hardware
  interrupt lines are queued with `raise_interrupt`. The CLI's
  `--timer-ticks-per-step N` adds N ticks after each retired instruction. No
  wall-clock timing is used.
- The two-level MMU, TLB invalidation, A/D updates, CPL 3 single-step and
  execute/data debug breakpoints, gates, software `INT`/`BP`/`IRET`, and
  timer interrupt delivery follow the scalar architecture.
- All vector memory, integer, mask, comparison, conversion, and floating-point
  operations follow Volume 3. Floating-point arithmetic uses an in-house exact
  integer engine for all four rounding modes, sticky flags, canonical NaNs,
  subnormals, and single-rounding FMA. Underflow uses the IEEE tininess-after-
  rounding choice.
- Physical memory is sparse 4 KiB RAM, zero-initialized on demand, within a
  configured capacity. Access outside installed RAM and outside the host
  control page stops with `BusError`.
- Host prefetch breakpoints (`--break`) and the guest `HOST_BREAK` request are
  separate from the architecture's CPL 3 debug registers and `#DB` mechanism.
- Every valid scalar and vector instruction has an execution path; reserved
  encodings and architectural exceptions are reported as ISA `#UD`/`#GP`/
  `#PF`/`#DE`/`#VC` conditions according to the manual.

The detailed API, boundary ordering, memory rules, exception priority, stage
plan, and acceptance matrix are in [docs/DESIGN.md](docs/DESIGN.md).

## Build requirements

Rust 1.79 or newer, edition 2021. On the maintainer's Windows workstation,
Cargo and rustc are in the MSYS2 UCRT64 toolchain; put
`C:\msys64\ucrt64\bin` on `PATH` before invoking `cargo.exe`.

From the repository root:

```text
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --workspace
```

The CLI expects a flat image assembled by `neocisc32-asm`. The tests use the
assembler library as a development dependency to build small programs; no
sibling checkout is needed to run the emulator binary.

## License

The emulator is licensed under the GNU General Public License v3.0; see
[LICENSE](LICENSE). The NeoCISC32 ISA manual is a separate work under
CC BY-SA 4.0 and is not vendored here.
