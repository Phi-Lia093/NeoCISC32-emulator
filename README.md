# NeoCISC32 Emulator

`NeoCISC32-emulator` is the Rust architectural emulator for the
[NeoCISC32 instruction set architecture](https://github.com/Phi-Lia093/NeoCISC32),
revision 1.0.0. It will execute flat binary images produced by
[NeoCISC32-assembler](https://github.com/Phi-Lia093/NeoCISC32-assembler) and
reuse the assembler repository's `neocisc32-isa` crate for instruction
decoding, operand types, opcode tables, and architectural metadata.

## Status

The repository is at the **design-baseline stage**. There is no emulator code
yet. This README, [CLAUDE.md](CLAUDE.md), and [docs/DESIGN.md](docs/DESIGN.md)
define the agreed scope, crate boundary, host-control ABI, execution model,
and delivery order.

## Scope

The final emulator will implement the complete v1.0.0 architecture in stages:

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

## Workspace plan

```text
NeoCISC32-emulator/
  Cargo.toml                         workspace
  crates/
    neocisc32-emu/                   reusable emulator library
      src/                           machine, memory, execution units, host ABI
      tests/                         architectural tests
    neocisc32-emulator/              command-line frontend
      src/main.rs                    file/argument handling and reports
  docs/DESIGN.md
  CLAUDE.md
```

- `neocisc32-emu` owns CPU state, physical memory, execution, traps, timers,
  debug state, vector state, and the host-control device. It depends on
  `neocisc32-isa`. It has no CLI or file-loading logic.
- `neocisc32-emulator` is the `neocisc32-emulator` binary. It loads the flat
  image, configures the library, runs it, and prints console/report output.

The planned runtime dependency on the assembler repository is:

```toml
neocisc32-isa = { path = "../NeoCISC32-assembler/crates/neocisc32-isa" }
```

The tooling workspace is GPLv3, as is this repository. No third-party Rust
crates are planned for the emulator.

## Planned command line

```text
neocisc32-emulator [options] IMAGE.bin

  --load-address ADDR          Physical address for the flat image (default 0)
  --entry ADDR                 Initial EIP (default: load address)
  --memory-size BYTES          Installed RAM size (default 64MiB)
  --max-steps N                Instruction budget (default 1,000,000)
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
code.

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

- The library exposes a `step()` operation that advances by one boundary
  action: deliver a pending eligible hardware interrupt, execute/trap one
  instruction and handle its architectural consequences, or report a host
  stop/fatal condition.
- Synchronous faults and software traps enter the configured architecture
  handler in the same step. A trap does not count as a retired instruction.
  A synchronous exception with no usable gate enters fatal stop.
- Timer ticks are explicit through `tick_timer(n)`. The CLI's
  `--timer-ticks-per-step N` adds N ticks after each retired instruction.
  No wall-clock timing is used.
- Physical memory is sparse 4 KiB RAM, zero-initialized on demand, within a
  configured capacity. Access outside installed RAM and outside the host
  control page stops with `BusError`.
- Host prefetch breakpoints (`--break`) and the guest `HOST_BREAK` request are
  separate from the architecture's CPL 3 debug registers and `#DB` mechanism.

The detailed API, boundary ordering, memory rules, exception priority, stage
plan, and acceptance matrix are in [docs/DESIGN.md](docs/DESIGN.md).

## Build requirements

Rust 1.79 or newer, edition 2021. On the maintainer's Windows workstation,
Cargo and rustc are in the MSYS2 UCRT64 toolchain; put
`C:\msys64\ucrt64\bin` on `PATH` before invoking `cargo.exe`. Build and test
commands will be added to this section when the Rust workspace is created.

## License

The emulator is licensed under the GNU General Public License v3.0; see
[LICENSE](LICENSE). The NeoCISC32 ISA manual is a separate work under
CC BY-SA 4.0 and is not vendored here.
