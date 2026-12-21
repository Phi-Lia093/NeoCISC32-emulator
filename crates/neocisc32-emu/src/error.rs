//! Errors and outcomes that cross the emulator API boundary.

use core::fmt;

use neocisc32_isa::Opcode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessKind {
    Read,
    Write,
    Fetch,
}

impl fmt::Display for AccessKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Fetch => "fetch",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusError {
    pub access: AccessKind,
    pub address: u32,
    pub size: u8,
}

impl fmt::Display for BusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "bus error on {} at {:08X}H ({} byte(s))",
            self.access, self.address, self.size
        )
    }
}

impl std::error::Error for BusError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrapInfo {
    pub vector: u8,
    pub error_code: u32,
    pub instruction_address: u32,
    pub return_eip: u32,
    pub page_fault_address: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FatalReason {
    Bus(BusError),
    Architectural {
        vector: u8,
        error_code: u32,
        instruction_address: u32,
    },
    Unimplemented(Opcode),
}

impl fmt::Display for FatalReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(error) => write!(formatter, "{error}"),
            Self::Architectural {
                vector,
                error_code,
                instruction_address,
            } => write!(
                formatter,
                "undeliverable architectural exception vector={vector} error={error_code} at {:08X}H",
                instruction_address
            ),
            Self::Unimplemented(opcode) => write!(
                formatter,
                "instruction {} is not implemented in this emulator stage",
                opcode.mnemonic()
            ),
        }
    }
}

impl std::error::Error for FatalReason {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    Shutdown { code: u8 },
    HostBreakpoint,
    AddressBreakpoint { address: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepOutcome {
    Retired,
    TrapDelivered(TrapInfo),
    InterruptDelivered { vector: u8 },
    Stopped(StopReason),
    Fatal(FatalReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    MemoryTooSmall(u32),
    MemoryNotPageMultiple(u32),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MemoryTooSmall(size) => {
                write!(
                    formatter,
                    "memory size {size} is smaller than one 4 KiB page"
                )
            }
            Self::MemoryNotPageMultiple(size) => {
                write!(
                    formatter,
                    "memory size {size} is not a multiple of 4096 bytes"
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    MachineAlreadyStarted,
    OutsideRam {
        address: u32,
        length: usize,
        memory_size: u32,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MachineAlreadyStarted => {
                formatter.write_str("image cannot be loaded after execution has started")
            }
            Self::OutsideRam {
                address,
                length,
                memory_size,
            } => write!(
                formatter,
                "image range {:08X}H + {length} bytes is outside installed RAM ({memory_size} bytes)",
                address
            ),
        }
    }
}

impl std::error::Error for LoadError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptError {
    InvalidVector(u8),
}

impl fmt::Display for InterruptError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidVector(vector) => write!(
                formatter,
                "external interrupt vector {vector} is outside the hardware range 16..=255"
            ),
        }
    }
}

impl std::error::Error for InterruptError {}
