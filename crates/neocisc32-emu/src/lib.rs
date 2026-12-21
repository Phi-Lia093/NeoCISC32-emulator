//! Reusable NeoCISC32 v1.0.0 architectural emulator.
//!
//! Stage 1 implements the single-core base integer machine, sparse physical
//! RAM, the host-control MMIO page, and deterministic single-stepping. The
//! implementation reuses `neocisc32-isa` for instruction types and decoding.

#![forbid(unsafe_code)]

mod bigint;
mod emulator;
mod error;
mod flags;
mod float;
mod host;
mod memory;
mod state;
mod tlb;

pub use emulator::{Emulator, EmulatorConfig, DEFAULT_MEMORY_SIZE};
pub use error::{
    AccessKind, BusError, ConfigError, FatalReason, InterruptError, LoadError, StepOutcome,
    StopReason, TrapInfo,
};
pub use host::{HostConsole, HOST_ID_VALUE, HOST_STATUS_TX_READY};
pub use memory::{Memory, HOST_PAGE_BASE, MAX_MEMORY_SIZE, PAGE_SIZE};
pub use state::{Gate, MachineState, CF, DEFINED_FLAGS_MASK, OF, PF, SF, ZF};
