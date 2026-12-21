//! Execution, MMU/bus dispatch, traps, and the public step API.

use std::collections::BTreeSet;

use neocisc32_isa::{
    decode_one, Address, CodecError, DispSize, Instruction, Opcode, Operand, ScalarForm,
    ScalarOpcode, WidthMode, MAX_SCALAR_LEN,
};

use crate::error::{
    AccessKind, BusError, ConfigError, FatalReason, InterruptError, LoadError, StepOutcome,
    StopReason, TrapInfo,
};
use crate::flags::{
    add_flags, condition_holds, logical_flags, result_flags, signed_value, sub_flags, width_mask,
    FlagSet,
};
use crate::host::{HostConsole, HostDevice};
use crate::memory::{Memory, HOST_PAGE_BASE, PAGE_SIZE};
use crate::state::{
    MachineState, CF, DEFINED_FLAGS_MASK, OF, PF, SF, TIMER_ENABLE, TIMER_IRQ_ENABLE,
    TIMER_PENDING, TIMER_PERIODIC, TIMER_VECTOR_SHIFT, TIMER_WRITABLE_MASK, VFP_CSR_WRITABLE_MASK,
    ZF,
};
use crate::tlb::{Tlb, TlbEntry, LARGE_PAGE_SIZE, PAGE_SIZE as TLB_PAGE_SIZE};

#[path = "vector.rs"]
mod vector;

pub const DEFAULT_MEMORY_SIZE: u32 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmulatorConfig {
    pub memory_size: u32,
    pub entry: u32,
}

impl Default for EmulatorConfig {
    fn default() -> Self {
        Self {
            memory_size: DEFAULT_MEMORY_SIZE,
            entry: 0,
        }
    }
}

impl EmulatorConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        if self.memory_size < PAGE_SIZE as u32 {
            return Err(ConfigError::MemoryTooSmall(self.memory_size));
        }
        if self.memory_size % PAGE_SIZE as u32 != 0 {
            return Err(ConfigError::MemoryNotPageMultiple(self.memory_size));
        }
        Ok(())
    }
}

enum FetchError {
    Bus(BusError),
    PageFault { address: u32, error_code: u32 },
    Undecodable,
}

enum ExecError {
    Bus(BusError),
    Architectural { vector: u8, error_code: u32 },
    PageFault { address: u32, error_code: u32 },
    SoftwareTrap { vector: u8, return_eip: u32 },
}

#[derive(Debug, Clone, Copy)]
struct PageAccess {
    read: bool,
    write: bool,
    execute: bool,
}

impl PageAccess {
    const fn read() -> Self {
        Self {
            read: true,
            write: false,
            execute: false,
        }
    }

    const fn write() -> Self {
        Self {
            read: false,
            write: true,
            execute: false,
        }
    }

    const fn read_write() -> Self {
        Self {
            read: true,
            write: true,
            execute: false,
        }
    }

    const fn execute() -> Self {
        Self {
            read: false,
            write: false,
            execute: true,
        }
    }
}

enum TranslateError {
    PageFault { address: u32, error_code: u32 },
    Bus(BusError),
}

impl From<BusError> for TranslateError {
    fn from(error: BusError) -> Self {
        Self::Bus(error)
    }
}

impl From<BusError> for ExecError {
    fn from(error: BusError) -> Self {
        Self::Bus(error)
    }
}

/// Deterministic, single-core architectural emulator.
#[derive(Debug, Clone)]
pub struct Emulator<H: HostConsole = Vec<u8>> {
    config: EmulatorConfig,
    state: MachineState,
    memory: Memory,
    host: H,
    host_device: HostDevice,
    breakpoints: BTreeSet<u32>,
    shutdown: Option<u8>,
    fatal: Option<FatalReason>,
    instructions_retired: u64,
    started: bool,
    tlb: Tlb,
    pending_external: BTreeSet<u8>,
    data_reads: Vec<(u32, u8)>,
    data_writes: Vec<(u32, u8)>,
}

impl Emulator<Vec<u8>> {
    /// Construct a machine whose host console collects output in memory.
    pub fn new(config: EmulatorConfig) -> Result<Self, ConfigError> {
        Self::with_host(config, Vec::new())
    }
}

impl<H: HostConsole> Emulator<H> {
    pub fn with_host(config: EmulatorConfig, host: H) -> Result<Self, ConfigError> {
        config.validate()?;
        Ok(Self {
            config,
            state: MachineState::new(config.entry),
            memory: Memory::new(config.memory_size),
            host,
            host_device: HostDevice::default(),
            breakpoints: BTreeSet::new(),
            shutdown: None,
            fatal: None,
            instructions_retired: 0,
            started: false,
            tlb: Tlb::default(),
            pending_external: BTreeSet::new(),
            data_reads: Vec::new(),
            data_writes: Vec::new(),
        })
    }

    pub const fn config(&self) -> EmulatorConfig {
        self.config
    }

    pub const fn state(&self) -> &MachineState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut MachineState {
        &mut self.state
    }

    pub const fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn memory_mut(&mut self) -> &mut Memory {
        &mut self.memory
    }

    pub const fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn into_host(self) -> H {
        self.host
    }

    pub const fn instructions_retired(&self) -> u64 {
        self.instructions_retired
    }

    pub fn add_breakpoint(&mut self, address: u32) {
        self.breakpoints.insert(address);
    }

    pub fn remove_breakpoint(&mut self, address: u32) -> bool {
        self.breakpoints.remove(&address)
    }

    pub fn clear_breakpoints(&mut self) {
        self.breakpoints.clear();
    }

    /// Advance the core timer by host-selected core-timer ticks.
    pub fn tick_timer(&mut self, ticks: u64) {
        if self.fatal.is_some() || self.shutdown.is_some() {
            return;
        }
        for _ in 0..ticks {
            if self.state.timer_ctrl & TIMER_ENABLE == 0 {
                break;
            }
            let next = self.state.timer_count.wrapping_add(1);
            self.state.timer_count = next;
            if next == self.state.timer_compare {
                self.state.timer_ctrl |= TIMER_PENDING;
                if self.state.timer_ctrl & TIMER_PERIODIC != 0 {
                    self.state.timer_count = 0;
                } else {
                    self.state.timer_ctrl &= !TIMER_ENABLE;
                }
            }
        }
    }

    /// Queue one external hardware interrupt line for vectors 16..=255.
    pub fn raise_interrupt(&mut self, vector: u8) -> Result<(), InterruptError> {
        if vector < 16 {
            return Err(InterruptError::InvalidVector(vector));
        }
        self.pending_external.insert(vector);
        Ok(())
    }

    pub fn tlb_entry_count(&self) -> usize {
        self.tlb.len()
    }

    pub fn load_image(&mut self, address: u32, data: &[u8]) -> Result<(), LoadError> {
        if self.started {
            return Err(LoadError::MachineAlreadyStarted);
        }
        let end = address as u64 + data.len() as u64;
        if end > self.memory.size() as u64 {
            return Err(LoadError::OutsideRam {
                address,
                length: data.len(),
                memory_size: self.memory.size(),
            });
        }
        self.memory
            .load_image(address, data)
            .map_err(|_| LoadError::OutsideRam {
                address,
                length: data.len(),
                memory_size: self.memory.size(),
            })
    }

    fn enter_fatal(&mut self, reason: FatalReason) -> StepOutcome {
        self.fatal = Some(reason.clone());
        StepOutcome::Fatal(reason)
    }

    fn fetch_instruction(&mut self, eip: u32) -> Result<(Instruction, u8), FetchError> {
        let mut bytes = Vec::with_capacity(MAX_SCALAR_LEN);
        for offset in 0..MAX_SCALAR_LEN {
            let address = eip.wrapping_add(offset as u32);
            let physical = match self.translate(address, PageAccess::execute()) {
                Ok(physical) => physical,
                Err(TranslateError::PageFault {
                    address,
                    error_code,
                }) => {
                    return Err(FetchError::PageFault {
                        address,
                        error_code,
                    })
                }
                Err(TranslateError::Bus(mut error)) => {
                    error.access = AccessKind::Fetch;
                    error.address = eip;
                    error.size = bytes.len().max(1) as u8;
                    return Err(FetchError::Bus(error));
                }
            };
            let byte = match self.read_physical_ram_u8(physical) {
                Ok(byte) => byte,
                Err(mut error) => {
                    error.access = AccessKind::Fetch;
                    error.address = eip;
                    error.size = bytes.len().max(1) as u8;
                    return Err(FetchError::Bus(error));
                }
            };
            bytes.push(byte);
            match decode_one(&bytes) {
                Ok(decoded) => return Ok((decoded.instruction, decoded.len)),
                Err(CodecError::Truncated | CodecError::NoInstruction) => {}
                Err(_) => return Err(FetchError::Undecodable),
            }
        }
        Err(FetchError::Undecodable)
    }

    fn read_physical_ram_u8(&self, address: u32) -> Result<u8, BusError> {
        self.memory.read_u8(address, AccessKind::Read)
    }

    fn read_physical_ram_u32(&self, address: u32) -> Result<u32, BusError> {
        self.memory.read_u32(address, AccessKind::Read)
    }

    fn write_physical_ram_u32(&mut self, address: u32, value: u32) -> Result<(), BusError> {
        self.memory.write_u32(address, value)
    }

    fn page_fault_error(&self, access: PageAccess, present: bool, reserved: bool) -> u32 {
        let mut error = 0u32;
        if present {
            error |= 1;
        }
        if access.write {
            error |= 2;
        }
        if self.state.cpl == 3 {
            error |= 4;
        }
        if access.execute {
            error |= 8;
        }
        if reserved {
            error |= 16;
        }
        error
    }

    fn permission_denied(&self, entry: &TlbEntry, access: PageAccess) -> bool {
        (access.read && !entry.readable)
            || (access.write && !entry.writable)
            || (access.execute && !entry.executable)
            || (self.state.cpl == 3 && !entry.user)
    }

    fn set_leaf_dirty(&mut self, leaf_address: u32) -> Result<(), TranslateError> {
        let current = self
            .read_physical_ram_u32(leaf_address)
            .map_err(TranslateError::Bus)?;
        if current & (1 << 6) == 0 {
            self.write_physical_ram_u32(leaf_address, current | (1 << 6))
                .map_err(TranslateError::Bus)?;
        }
        Ok(())
    }

    /// Translate one virtual address for a data or instruction access.
    fn translate(&mut self, address: u32, access: PageAccess) -> Result<u32, TranslateError> {
        if !self.state.pe {
            return Ok(address);
        }
        if let Some(entry) = self.tlb.lookup(address) {
            if self.permission_denied(&entry, access) {
                return Err(TranslateError::PageFault {
                    address,
                    error_code: self.page_fault_error(access, true, false),
                });
            }
            if access.write {
                self.set_leaf_dirty(entry.leaf_address)?;
            }
            return Ok(entry
                .physical_base
                .wrapping_add(address.wrapping_sub(entry.va_base)));
        }

        let directory_index = (address >> 22) & 0x3FF;
        let pde_address = self
            .state
            .pt_base
            .wrapping_add(directory_index.wrapping_mul(4));
        let pde = self
            .read_physical_ram_u32(pde_address)
            .map_err(TranslateError::Bus)?;
        if pde & 1 == 0 {
            return Err(TranslateError::PageFault {
                address,
                error_code: self.page_fault_error(access, false, false),
            });
        }

        if pde & 0x80 != 0 {
            if pde & 0x003F_F000 != 0 {
                return Err(TranslateError::PageFault {
                    address,
                    error_code: self.page_fault_error(access, false, true),
                });
            }
            let entry = TlbEntry {
                va_base: address & !(LARGE_PAGE_SIZE - 1),
                size: LARGE_PAGE_SIZE,
                physical_base: pde & 0xFFC0_0000,
                readable: pde & 2 != 0,
                writable: pde & 4 != 0,
                executable: pde & 8 != 0,
                user: pde & 16 != 0,
                leaf_address: pde_address,
            };
            if self.permission_denied(&entry, access) {
                return Err(TranslateError::PageFault {
                    address,
                    error_code: self.page_fault_error(access, true, false),
                });
            }
            let mut updated = pde | (1 << 5);
            if access.write {
                updated |= 1 << 6;
            }
            if updated != pde {
                self.write_physical_ram_u32(pde_address, updated)
                    .map_err(TranslateError::Bus)?;
            }
            self.tlb.insert(entry);
            return Ok(entry
                .physical_base
                .wrapping_add(address & (LARGE_PAGE_SIZE - 1)));
        }

        let table_index = (address >> 12) & 0x3FF;
        let pte_address = (pde & 0xFFFF_F000).wrapping_add(table_index.wrapping_mul(4));
        let pte = self
            .read_physical_ram_u32(pte_address)
            .map_err(TranslateError::Bus)?;
        if pte & 0x80 != 0 {
            return Err(TranslateError::PageFault {
                address,
                error_code: self.page_fault_error(access, false, true),
            });
        }
        if pte & 1 == 0 {
            return Err(TranslateError::PageFault {
                address,
                error_code: self.page_fault_error(access, false, false),
            });
        }
        let entry = TlbEntry {
            va_base: address & !(TLB_PAGE_SIZE - 1),
            size: TLB_PAGE_SIZE,
            physical_base: pte & 0xFFFF_F000,
            readable: pde & pte & 2 != 0,
            writable: pde & pte & 4 != 0,
            executable: pde & pte & 8 != 0,
            user: pde & pte & 16 != 0,
            leaf_address: pte_address,
        };
        if self.permission_denied(&entry, access) {
            return Err(TranslateError::PageFault {
                address,
                error_code: self.page_fault_error(access, true, false),
            });
        }
        let mut updated = pte | (1 << 5);
        if access.write {
            updated |= 1 << 6;
        }
        if updated != pte {
            self.write_physical_ram_u32(pte_address, updated)
                .map_err(TranslateError::Bus)?;
        }
        self.tlb.insert(entry);
        Ok(entry
            .physical_base
            .wrapping_add(address & (TLB_PAGE_SIZE - 1)))
    }

    fn translate_chunks(
        &mut self,
        address: u32,
        length: u32,
        access: PageAccess,
    ) -> Result<Vec<(u32, u32)>, ExecError> {
        if length == 0 {
            return Ok(Vec::new());
        }
        if !self.state.pe {
            return Ok(vec![(address, length)]);
        }
        let mut chunks = Vec::new();
        let mut offset = 0u32;
        while offset < length {
            let current = address.wrapping_add(offset);
            let page_offset = current & (TLB_PAGE_SIZE - 1);
            let chunk = (TLB_PAGE_SIZE - page_offset).min(length - offset);
            let physical = match self.translate(current, access) {
                Ok(physical) => physical,
                Err(TranslateError::PageFault {
                    address,
                    error_code,
                }) => {
                    return Err(ExecError::PageFault {
                        address,
                        error_code,
                    });
                }
                Err(TranslateError::Bus(error)) => return Err(ExecError::Bus(error)),
            };
            chunks.push((physical, chunk));
            offset += chunk;
        }
        Ok(chunks)
    }

    fn read_memory_bytes(
        &mut self,
        address: u32,
        length: u8,
        access: PageAccess,
        record: bool,
    ) -> Result<Vec<u8>, ExecError> {
        let chunks = self.translate_chunks(address, u32::from(length), access)?;
        let mut output = Vec::with_capacity(length as usize);
        for (physical, chunk) in chunks {
            if chunk == 4 {
                let value = self.read_bus(physical, 4, AccessKind::Read)?;
                output.extend_from_slice(&value.to_le_bytes());
            } else if chunk == 1 {
                output.push(self.read_bus(physical, 1, AccessKind::Read)? as u8);
            } else {
                for index in 0..chunk {
                    output.push(
                        self.read_bus(physical.wrapping_add(index), 1, AccessKind::Read)? as u8,
                    );
                }
            }
        }
        if record {
            self.data_reads.push((address, length));
        }
        Ok(output)
    }

    fn write_memory_bytes(
        &mut self,
        address: u32,
        data: &[u8],
        access: PageAccess,
        record: bool,
    ) -> Result<(), ExecError> {
        let chunks = self.translate_chunks(address, data.len() as u32, access)?;
        let mut offset = 0usize;
        for (physical, chunk) in chunks {
            let chunk = chunk as usize;
            let bytes = &data[offset..offset + chunk];
            if chunk == 4 {
                let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                self.write_bus(physical, 4, value)?;
            } else if chunk == 1 {
                self.write_bus(physical, 1, u32::from(bytes[0]))?;
            } else {
                for (index, byte) in bytes.iter().enumerate() {
                    self.write_bus(physical.wrapping_add(index as u32), 1, u32::from(*byte))?;
                }
            }
            offset += chunk;
        }
        if record {
            self.data_writes.push((address, data.len() as u8));
        }
        Ok(())
    }

    fn read_data_memory(&mut self, address: u32, width: u8) -> Result<u32, ExecError> {
        let bytes = self.read_memory_bytes(address, width, PageAccess::read(), true)?;
        Ok(if width == 4 {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from(bytes[0])
        })
    }

    fn write_data_memory(&mut self, address: u32, width: u8, value: u32) -> Result<(), ExecError> {
        if width == 4 {
            self.write_memory_bytes(address, &value.to_le_bytes(), PageAccess::write(), true)
        } else {
            self.write_memory_bytes(address, &[value as u8], PageAccess::write(), true)
        }
    }

    fn read_bus(&mut self, address: u32, width: u8, access: AccessKind) -> Result<u32, BusError> {
        if address >= HOST_PAGE_BASE {
            let end = address as u64 + width as u64;
            if end > (u32::MAX as u64) + 1 {
                return Err(BusError {
                    access,
                    address,
                    size: width,
                });
            }
            return self
                .host_device
                .read(&mut self.host, address, width)
                .map_err(|mut error| {
                    error.access = access;
                    error
                });
        }
        let bytes = self.memory.read(address, width as usize, access)?;
        Ok(match width {
            1 => bytes[0] as u32,
            4 => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            _ => unreachable!("the base ISA only accesses bytes and dwords"),
        })
    }

    fn write_bus(&mut self, address: u32, width: u8, value: u32) -> Result<(), BusError> {
        if address >= HOST_PAGE_BASE {
            return self
                .host_device
                .write(&mut self.host, address, width, value);
        }
        match width {
            1 => self
                .memory
                .write(address, &[value as u8], AccessKind::Write),
            4 => self
                .memory
                .write(address, &value.to_le_bytes(), AccessKind::Write),
            _ => unreachable!("the base ISA only accesses bytes and dwords"),
        }
    }

    fn effective_address(&self, address: &Address, next_eip: u32, sp_override: Option<u32>) -> u32 {
        let register = |code: u8| {
            if code == 2 {
                sp_override.unwrap_or_else(|| self.state.gpr(2))
            } else {
                self.state.gpr(code)
            }
        };
        let mut value = address.displacement as u32;
        if let Some(base) = address.base {
            value = value.wrapping_add(register(base));
        }
        if let Some(index) = address.index {
            value = value.wrapping_add(register(index).wrapping_mul(address.scale as u32));
        }
        if matches!(address.disp_size, DispSize::EipDword) {
            value = value.wrapping_add(next_eip);
        }
        value
    }

    fn read_data(
        &mut self,
        operand: Operand,
        width: u8,
        next_eip: u32,
        sp_override: Option<u32>,
    ) -> Result<u32, ExecError> {
        match operand {
            Operand::Reg8(code) => Ok(self.state.gpr(code) & 0xFF),
            Operand::Reg32(code) => Ok(self.state.gpr(code)),
            Operand::Mem8(address) => {
                let effective = self.effective_address(&address, next_eip, sp_override);
                self.read_data_memory(effective, 1)
            }
            Operand::Mem32(address) => {
                let effective = self.effective_address(&address, next_eip, sp_override);
                self.read_data_memory(effective, 4)
            }
            Operand::Imm8(value) => Ok(if width == 8 {
                value as u32
            } else {
                (value as i8 as i32) as u32
            }),
            Operand::Imm32(value) => Ok(value),
            _ => Err(ExecError::Architectural {
                vector: 1,
                error_code: 0,
            }),
        }
    }

    fn write_destination(
        &mut self,
        operand: Operand,
        width: u8,
        value: u32,
        next_eip: u32,
        sp_override: Option<u32>,
    ) -> Result<(), ExecError> {
        let mask = width_mask(width);
        match operand {
            Operand::Reg8(code) => {
                let old = self.state.gpr(code);
                self.state.set_gpr(code, (old & !0xFF) | (value & 0xFF));
                Ok(())
            }
            Operand::Reg32(code) => {
                self.state.set_gpr(code, value);
                Ok(())
            }
            Operand::Mem8(address) => {
                let effective = self.effective_address(&address, next_eip, sp_override);
                self.write_data_memory(effective, 1, value & mask)
            }
            Operand::Mem32(address) => {
                let effective = self.effective_address(&address, next_eip, sp_override);
                self.write_data_memory(effective, 4, value)
            }
            _ => Err(ExecError::Architectural {
                vector: 1,
                error_code: 0,
            }),
        }
    }

    fn target_value(&mut self, operand: Operand, next_eip: u32) -> Result<u32, ExecError> {
        match operand {
            Operand::Rel32(relative) => Ok(next_eip.wrapping_add(relative as u32)),
            Operand::Imm32(value) => Ok(value),
            Operand::Reg32(code) => Ok(self.state.gpr(code)),
            Operand::Mem32(address) => {
                let effective = self.effective_address(&address, next_eip, None);
                self.read_data_memory(effective, 4)
            }
            _ => Err(ExecError::Architectural {
                vector: 1,
                error_code: 0,
            }),
        }
    }

    fn destination_width(operand: Operand) -> u8 {
        match operand {
            Operand::Reg8(_) | Operand::Mem8(_) => 8,
            _ => 32,
        }
    }

    fn data3_width(opcode: ScalarOpcode, operands: &[Operand]) -> u8 {
        if matches!(opcode.form(), ScalarForm::Data3(WidthMode::Dword)) {
            32
        } else {
            Self::destination_width(operands[2])
        }
    }

    fn unary_width(opcode: ScalarOpcode, operands: &[Operand]) -> u8 {
        if matches!(opcode.form(), ScalarForm::Unary2(WidthMode::Dword)) {
            32
        } else {
            Self::destination_width(operands[1])
        }
    }

    fn cmptest_width(operands: &[Operand]) -> u8 {
        for operand in operands {
            match operand {
                Operand::Reg8(_) | Operand::Mem8(_) => return 8,
                Operand::Reg32(_) | Operand::Mem32(_) => return 32,
                _ => {}
            }
        }
        if matches!(operands[0], Operand::Imm8(_)) {
            8
        } else {
            32
        }
    }

    fn execute_binary_alu(
        &mut self,
        opcode: ScalarOpcode,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        let width = Self::data3_width(opcode, operands);
        let left = self.read_data(operands[0], width, next_eip, None)?;
        let right = self.read_data(operands[1], width, next_eip, None)?;
        let old_cf = self.state.flag(CF);
        let (result, flags) = match opcode {
            ScalarOpcode::Add => add_flags(left, right, false, width),
            ScalarOpcode::Adc => add_flags(left, right, old_cf, width),
            ScalarOpcode::Sub => sub_flags(left, right, false, width),
            ScalarOpcode::Sbb => sub_flags(left, right, old_cf, width),
            ScalarOpcode::And => {
                let result = left & right;
                (result, logical_flags(result, width))
            }
            ScalarOpcode::Or => {
                let result = left | right;
                (result, logical_flags(result, width))
            }
            ScalarOpcode::Xor => {
                let result = left ^ right;
                (result, logical_flags(result, width))
            }
            _ => unreachable!("binary ALU handler called with another opcode"),
        };
        self.write_destination(operands[2], width, result, next_eip, None)?;
        flags.write(&mut self.state);
        Ok(next_eip)
    }

    fn execute_muldiv(
        &mut self,
        opcode: ScalarOpcode,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        let left = self.read_data(operands[0], 32, next_eip, None)?;
        let right = self.read_data(operands[1], 32, next_eip, None)?;
        let (result, flags) = match opcode {
            ScalarOpcode::Mul => {
                let product = left as u64 * right as u64;
                let result = product as u32;
                let overflow = product >> 32 != 0;
                (result, result_flags(result, 32, overflow, overflow))
            }
            ScalarOpcode::Imul => {
                let product = signed_value(left, 32) * signed_value(right, 32);
                let result = product as u32;
                let overflow = product != (result as i32 as i64);
                (result, result_flags(result, 32, overflow, overflow))
            }
            ScalarOpcode::Mulh => {
                let product = left as u64 * right as u64;
                let result = (product >> 32) as u32;
                (result, result_flags(result, 32, false, false))
            }
            ScalarOpcode::Imulh => {
                let product = signed_value(left, 32) * signed_value(right, 32);
                let result = (product >> 32) as u32;
                (result, result_flags(result, 32, false, false))
            }
            ScalarOpcode::Div | ScalarOpcode::Rem => {
                if right == 0 {
                    return Err(ExecError::Architectural {
                        vector: 0,
                        error_code: 0,
                    });
                }
                let result = if opcode == ScalarOpcode::Div {
                    left / right
                } else {
                    left % right
                };
                (result, FlagSet::all_false())
            }
            ScalarOpcode::Idiv | ScalarOpcode::Irem => {
                let dividend = signed_value(left, 32);
                let divisor = signed_value(right, 32);
                if divisor == 0 {
                    return Err(ExecError::Architectural {
                        vector: 0,
                        error_code: 0,
                    });
                }
                if opcode == ScalarOpcode::Idiv {
                    let quotient = dividend / divisor;
                    if quotient < i32::MIN as i64 || quotient > i32::MAX as i64 {
                        return Err(ExecError::Architectural {
                            vector: 0,
                            error_code: 0,
                        });
                    }
                    (quotient as i32 as u32, FlagSet::all_false())
                } else {
                    let remainder = dividend % divisor;
                    (remainder as i32 as u32, FlagSet::all_false())
                }
            }
            _ => unreachable!("mul/div handler called with another opcode"),
        };
        self.write_destination(operands[2], 32, result, next_eip, None)?;
        flags.write(&mut self.state);
        Ok(next_eip)
    }

    fn execute_unary(
        &mut self,
        opcode: ScalarOpcode,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        let width = Self::unary_width(opcode, operands);
        let source = self.read_data(operands[0], width, next_eip, None)?;
        match opcode {
            ScalarOpcode::Neg => {
                let (result, flags) = sub_flags(0, source, false, width);
                self.write_destination(operands[1], width, result, next_eip, None)?;
                flags.write(&mut self.state);
            }
            ScalarOpcode::Not => {
                let result = (!source) & width_mask(width);
                self.write_destination(operands[1], width, result, next_eip, None)?;
            }
            ScalarOpcode::Inc => {
                let (result, flags) = add_flags(source, 1, false, width);
                self.write_destination(operands[1], width, result, next_eip, None)?;
                flags.write_except_cf(&mut self.state);
            }
            ScalarOpcode::Dec => {
                let (result, flags) = sub_flags(source, 1, false, width);
                self.write_destination(operands[1], width, result, next_eip, None)?;
                flags.write_except_cf(&mut self.state);
            }
            ScalarOpcode::Bswap => {
                self.write_destination(operands[1], 32, source.swap_bytes(), next_eip, None)?;
            }
            ScalarOpcode::Bsf | ScalarOpcode::Bsr => {
                if source == 0 {
                    self.state.set_flag(ZF, true);
                } else {
                    let index = if opcode == ScalarOpcode::Bsf {
                        source.trailing_zeros()
                    } else {
                        31 - source.leading_zeros()
                    };
                    self.write_destination(operands[1], 32, index, next_eip, None)?;
                    self.state.set_flag(ZF, false);
                }
            }
            _ => unreachable!("unary handler called with another opcode"),
        }
        Ok(next_eip)
    }

    fn execute_mov(&mut self, operands: &[Operand], next_eip: u32) -> Result<u32, ExecError> {
        let source = operands[0];
        let destination = operands[1];
        match (source, destination) {
            (Operand::Eflags, _) => {
                self.write_destination(
                    destination,
                    32,
                    self.state.eflags & DEFINED_FLAGS_MASK,
                    next_eip,
                    None,
                )?;
            }
            (_, Operand::Eflags) => {
                let value = self.read_data(source, 32, next_eip, None)?;
                self.state.eflags = value & DEFINED_FLAGS_MASK;
            }
            _ => {
                let width = Self::destination_width(destination);
                let value = self.read_data(source, width, next_eip, None)?;
                self.write_destination(destination, width, value, next_eip, None)?;
            }
        }
        Ok(next_eip)
    }

    fn execute_bit(
        &mut self,
        opcode: ScalarOpcode,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        let base = self.read_data(operands[0], 32, next_eip, None)?;
        let index = self.read_data(operands[1], 32, next_eip, None)? & 31;
        let old = (base >> index) & 1 != 0;
        if opcode != ScalarOpcode::Bt {
            let modified = match opcode {
                ScalarOpcode::Btc => base ^ (1u32 << index),
                ScalarOpcode::Btr => base & !(1u32 << index),
                ScalarOpcode::Bts => base | (1u32 << index),
                _ => unreachable!(),
            };
            self.write_destination(operands[2], 32, modified, next_eip, None)?;
        }
        self.state.set_flag(CF, old);
        self.state.set_flag(OF, false);
        self.state.set_flag(SF, false);
        self.state.set_flag(PF, false);
        Ok(next_eip)
    }

    fn execute_shift(
        &mut self,
        opcode: ScalarOpcode,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        let width = Self::destination_width(operands[2]);
        let mask = width_mask(width);
        let sign_bit = 1u32 << (width - 1);
        let value = self.read_data(operands[0], width, next_eip, None)? & mask;
        let count = self.read_data(operands[1], 32, next_eip, None)? & 31;
        if count == 0 {
            return Ok(next_eip);
        }
        let mut result = value;
        let mut carry = false;
        match opcode {
            ScalarOpcode::Shl => {
                for _ in 0..count {
                    carry = result & sign_bit != 0;
                    result = (result << 1) & mask;
                }
            }
            ScalarOpcode::Shr => {
                for _ in 0..count {
                    carry = result & 1 != 0;
                    result >>= 1;
                }
            }
            ScalarOpcode::Sar => {
                let sign = result & sign_bit != 0;
                for _ in 0..count {
                    carry = result & 1 != 0;
                    result >>= 1;
                    if sign {
                        result |= sign_bit;
                    }
                }
            }
            ScalarOpcode::Rol => {
                for _ in 0..count {
                    carry = result & sign_bit != 0;
                    result = ((result << 1) & mask) | u32::from(carry);
                }
            }
            ScalarOpcode::Ror => {
                for _ in 0..count {
                    carry = result & 1 != 0;
                    result = (result >> 1) | if carry { sign_bit } else { 0 };
                }
            }
            _ => unreachable!("shift handler called with another opcode"),
        }
        self.write_destination(operands[2], width, result, next_eip, None)?;
        match opcode {
            ScalarOpcode::Shl => {
                let of = count == 1 && ((result & sign_bit != 0) != carry);
                result_flags(result, width, carry, of).write(&mut self.state);
            }
            ScalarOpcode::Shr => {
                let of = count == 1 && (value & sign_bit != 0);
                result_flags(result, width, carry, of).write(&mut self.state);
            }
            ScalarOpcode::Sar => {
                result_flags(result, width, carry, false).write(&mut self.state);
            }
            ScalarOpcode::Rol => {
                let of = count == 1 && ((result & sign_bit != 0) != carry);
                self.state.set_flag(CF, carry);
                self.state.set_flag(OF, of);
            }
            ScalarOpcode::Ror => {
                let of =
                    count == 1 && ((result & sign_bit != 0) ^ ((result >> (width - 2)) & 1 != 0));
                self.state.set_flag(CF, carry);
                self.state.set_flag(OF, of);
            }
            _ => unreachable!(),
        }
        Ok(next_eip)
    }

    fn execute_cmp_test(
        &mut self,
        opcode: ScalarOpcode,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        let width = Self::cmptest_width(operands);
        let left = self.read_data(operands[0], width, next_eip, None)?;
        let right = self.read_data(operands[1], width, next_eip, None)?;
        if opcode == ScalarOpcode::Cmp {
            let (_, flags) = sub_flags(left, right, false, width);
            flags.write(&mut self.state);
        } else {
            logical_flags(left & right, width).write(&mut self.state);
        }
        Ok(next_eip)
    }

    fn execute_flag_mask(
        &mut self,
        opcode: ScalarOpcode,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        let mask = self.read_data(operands[0], 32, next_eip, None)? & DEFINED_FLAGS_MASK;
        self.state.eflags = match opcode {
            ScalarOpcode::Clf => self.state.eflags & !mask,
            ScalarOpcode::Stf => self.state.eflags | mask,
            ScalarOpcode::Rvf => self.state.eflags ^ mask,
            _ => unreachable!(),
        } & DEFINED_FLAGS_MASK;
        Ok(next_eip)
    }

    fn execute_push(&mut self, operand: Operand, next_eip: u32) -> Result<u32, ExecError> {
        let value = self.read_data(operand, 32, next_eip, None)?;
        let new_sp = self.state.gpr(2).wrapping_sub(4);
        self.write_data_memory(new_sp, 4, value)?;
        self.state.set_gpr(2, new_sp);
        Ok(next_eip)
    }

    fn execute_pop(&mut self, operand: Operand, next_eip: u32) -> Result<u32, ExecError> {
        let old_sp = self.state.gpr(2);
        let value = self.read_data_memory(old_sp, 4)?;
        let new_sp = old_sp.wrapping_add(4);
        match operand {
            Operand::Reg32(2) => {
                self.state.set_gpr(2, value);
            }
            Operand::Mem8(_) | Operand::Mem32(_) => {
                self.write_destination(operand, 32, value, next_eip, Some(new_sp))?;
                self.state.set_gpr(2, new_sp);
            }
            Operand::Reg32(code) => {
                self.state.set_gpr(2, new_sp);
                self.state.set_gpr(code, value);
            }
            _ => {
                return Err(ExecError::Architectural {
                    vector: 1,
                    error_code: 0,
                });
            }
        }
        Ok(next_eip)
    }

    fn execute_call(&mut self, target: Operand, next_eip: u32) -> Result<u32, ExecError> {
        let destination = self.target_value(target, next_eip)?;
        let new_sp = self.state.gpr(2).wrapping_sub(4);
        self.write_data_memory(new_sp, 4, next_eip)?;
        self.state.set_gpr(2, new_sp);
        Ok(destination)
    }

    fn execute_ret(&mut self, immediate: Option<u32>, next_eip: u32) -> Result<u32, ExecError> {
        let _ = next_eip;
        let old_sp = self.state.gpr(2);
        let return_eip = self.read_data_memory(old_sp, 4)?;
        let new_sp = old_sp.wrapping_add(4).wrapping_add(immediate.unwrap_or(0));
        self.state.set_gpr(2, new_sp);
        Ok(return_eip)
    }

    fn execute_cmpxchg(&mut self, operands: &[Operand], next_eip: u32) -> Result<u32, ExecError> {
        let expected_register = match operands[0] {
            Operand::Reg32(code) => code,
            _ => {
                return Err(ExecError::Architectural {
                    vector: 1,
                    error_code: 0,
                });
            }
        };
        let destination_address = match operands[2] {
            Operand::Mem32(address) => Some(self.effective_address(&address, next_eip, None)),
            _ => None,
        };
        if let Some(address) = destination_address {
            if address & 3 != 0 {
                return Err(ExecError::Architectural {
                    vector: 2,
                    error_code: 0,
                });
            }
        }
        let expected = self.state.gpr(expected_register);
        let replacement = self.read_data(operands[1], 32, next_eip, None)?;
        let old_destination = match destination_address {
            Some(address) => {
                let bytes = self.read_memory_bytes(address, 4, PageAccess::read_write(), true)?;
                u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
            }
            None => match operands[2] {
                Operand::Reg32(code) => self.state.gpr(code),
                _ => {
                    return Err(ExecError::Architectural {
                        vector: 1,
                        error_code: 0,
                    });
                }
            },
        };
        let (_, flags) = sub_flags(expected, old_destination, false, 32);
        if expected == old_destination {
            if let Some(address) = destination_address {
                self.write_memory_bytes(
                    address,
                    &replacement.to_le_bytes(),
                    PageAccess::read_write(),
                    true,
                )?;
            } else if let Operand::Reg32(code) = operands[2] {
                self.state.set_gpr(code, replacement);
            }
        } else {
            self.state.set_gpr(expected_register, old_destination);
        }
        flags.write(&mut self.state);
        Ok(next_eip)
    }

    fn read_control_register(&mut self, index: u32) -> Result<u32, ExecError> {
        if index <= 0x1F {
            return Ok(0);
        }
        if (0x1_0000..=0x1_01FF).contains(&index) {
            if self.state.cpl != 0 {
                return Err(ExecError::Architectural {
                    vector: 2,
                    error_code: 0,
                });
            }
            let vector = ((index - 0x1_0000) / 2) as usize;
            let gate = self.state.gates[vector];
            return Ok(if (index - 0x1_0000) & 1 == 0 {
                gate.handler
            } else {
                gate.attr
            });
        }
        if !(0x20..=0x41).contains(&index) {
            return Err(ExecError::Architectural {
                vector: 1,
                error_code: 0,
            });
        }
        let kernel_only = (0x20..=0x27).contains(&index);
        if kernel_only && self.state.cpl != 0 {
            return Err(ExecError::Architectural {
                vector: 2,
                error_code: 0,
            });
        }
        match index {
            0x20 => Ok(self.state.cms()),
            0x21 => Ok(self.state.trap_eip),
            0x22 => Ok(self.state.trap_cause),
            0x23 => Ok(self.state.pf_addr),
            0x24 => Ok(self.state.timer_count),
            0x25 => Ok(self.state.timer_compare),
            0x26 => Ok(self.state.timer_ctrl & (TIMER_WRITABLE_MASK | TIMER_PENDING)),
            0x27 => Ok(self.state.pt_base),
            0x28 => Ok(self.state.dbg_ctrl),
            0x29..=0x37 => Ok(self.state.dbg_addr[(index - 0x29) as usize]),
            0x38 => Ok(self.state.dbg_status),
            0x39 => {
                if !self.state.simd_en {
                    return Err(ExecError::Architectural {
                        vector: 6,
                        error_code: 0,
                    });
                }
                Ok(self.state.vfp_csr & VFP_CSR_WRITABLE_MASK)
            }
            0x3A..=0x41 => {
                if !self.state.simd_en {
                    return Err(ExecError::Architectural {
                        vector: 6,
                        error_code: 0,
                    });
                }
                let mask = ((index - 0x3A) / 2) as usize;
                if (index - 0x3A) & 1 != 0 {
                    Ok((self.state.vmask[mask] >> 32) as u32)
                } else {
                    Ok(self.state.vmask[mask] as u32)
                }
            }
            _ => unreachable!(),
        }
    }

    fn write_control_register(&mut self, index: u32, value: u32) -> Result<(), ExecError> {
        if index <= 0x1F {
            return Err(ExecError::Architectural {
                vector: 2,
                error_code: 0,
            });
        }
        if (0x1_0000..=0x1_01FF).contains(&index) {
            if self.state.cpl != 0 {
                return Err(ExecError::Architectural {
                    vector: 2,
                    error_code: 0,
                });
            }
            let vector = ((index - 0x1_0000) / 2) as usize;
            if (index - 0x1_0000) & 1 == 0 {
                self.state.gates[vector].handler = value;
            } else {
                self.state.gates[vector].attr = value & 0x1F;
            }
            return Ok(());
        }
        if !(0x20..=0x41).contains(&index) {
            return Err(ExecError::Architectural {
                vector: 1,
                error_code: 0,
            });
        }
        if (0x20..=0x27).contains(&index) && self.state.cpl != 0 {
            return Err(ExecError::Architectural {
                vector: 2,
                error_code: 0,
            });
        }
        match index {
            0x20 => {
                if self.state.write_cms(value) {
                    self.tlb.clear();
                }
            }
            0x21 => self.state.trap_eip = value,
            0x22 | 0x23 | 0x38 => {
                return Err(ExecError::Architectural {
                    vector: 2,
                    error_code: 0,
                });
            }
            0x24 => self.state.timer_count = value,
            0x25 => self.state.timer_compare = value,
            0x26 => {
                let vector = (value >> TIMER_VECTOR_SHIFT) & 0xFF;
                if value & TIMER_IRQ_ENABLE != 0 && vector < 16 {
                    return Err(ExecError::Architectural {
                        vector: 2,
                        error_code: 0,
                    });
                }
                let old_pending = self.state.timer_ctrl & TIMER_PENDING;
                let pending = if value & TIMER_PENDING != 0 {
                    0
                } else {
                    old_pending
                };
                self.state.timer_ctrl = (value & TIMER_WRITABLE_MASK) | pending;
            }
            0x27 => {
                self.state.pt_base = value & 0xFFFF_F000;
                self.tlb.clear();
            }
            0x28 => self.state.dbg_ctrl = value & 0xFFFF,
            0x29..=0x37 => self.state.dbg_addr[(index - 0x29) as usize] = value,
            0x39 => {
                if !self.state.simd_en {
                    return Err(ExecError::Architectural {
                        vector: 6,
                        error_code: 0,
                    });
                }
                self.state.vfp_csr = value & VFP_CSR_WRITABLE_MASK;
            }
            0x3A..=0x41 => {
                if !self.state.simd_en {
                    return Err(ExecError::Architectural {
                        vector: 6,
                        error_code: 0,
                    });
                }
                let mask = ((index - 0x3A) / 2) as usize;
                let half = (index - 0x3A) & 1 != 0;
                if half {
                    self.state.vmask[mask] =
                        (self.state.vmask[mask] & 0x0000_0000_FFFF_FFFF) | (u64::from(value) << 32);
                } else {
                    self.state.vmask[mask] =
                        (self.state.vmask[mask] & 0xFFFF_FFFF_0000_0000) | u64::from(value);
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn software_gate_allowed(&self, vector: u8) -> bool {
        let gate = self.state.gates[vector as usize];
        gate.enabled() && self.state.cpl <= gate.dpl() && gate.target_cpl() <= self.state.cpl
    }

    fn execute_ldcr(&mut self, operands: &[Operand], next_eip: u32) -> Result<u32, ExecError> {
        let index = self.read_data(operands[0], 32, next_eip, None)?;
        let value = self.read_control_register(index)?;
        self.write_destination(operands[1], 32, value, next_eip, None)?;
        Ok(next_eip)
    }

    fn execute_stcr(&mut self, operands: &[Operand], next_eip: u32) -> Result<u32, ExecError> {
        let value = self.read_data(operands[0], 32, next_eip, None)?;
        let index = self.read_data(operands[1], 32, next_eip, None)?;
        self.write_control_register(index, value)?;
        Ok(next_eip)
    }

    fn execute_int(&mut self, operand: Operand, next_eip: u32) -> Result<u32, ExecError> {
        let vector = (self.read_data(operand, 8, next_eip, None)? & 0xFF) as u8;
        if vector == 6 || !self.software_gate_allowed(vector) {
            return Err(ExecError::Architectural {
                vector: 2,
                error_code: 0,
            });
        }
        if vector == 5 {
            self.state.dbg_status = 0;
        }
        Err(ExecError::SoftwareTrap {
            vector,
            return_eip: next_eip,
        })
    }

    fn execute_bp(&mut self, next_eip: u32) -> Result<u32, ExecError> {
        if !self.software_gate_allowed(5) {
            return Err(ExecError::Architectural {
                vector: 2,
                error_code: 0,
            });
        }
        self.state.dbg_status = 0;
        Err(ExecError::SoftwareTrap {
            vector: 5,
            return_eip: next_eip,
        })
    }

    fn execute_iret(&mut self) -> Result<u32, ExecError> {
        if self.state.ret_cpl < self.state.cpl {
            return Err(ExecError::Architectural {
                vector: 2,
                error_code: 0,
            });
        }
        self.state.cpl = self.state.ret_cpl;
        self.state.gie = self.state.saved_gie;
        Ok(self.state.trap_eip)
    }

    fn execute(&mut self, instruction: &Instruction, next_eip: u32) -> Result<u32, ExecError> {
        let operands = instruction.operands.as_slice();
        if let Opcode::Vector(opcode) = instruction.opcode {
            let kind = instruction.vector_type.ok_or(ExecError::Architectural {
                vector: 1,
                error_code: 0,
            })?;
            return self.execute_vector(opcode, kind, operands, next_eip);
        }
        let Opcode::Scalar(opcode) = instruction.opcode else {
            unreachable!("the vector case was handled above");
        };
        use ScalarOpcode as S;
        match opcode {
            S::Adc | S::Add | S::Sub | S::Sbb | S::And | S::Or | S::Xor => {
                self.execute_binary_alu(opcode, operands, next_eip)
            }
            S::Mul | S::Imul | S::Mulh | S::Imulh | S::Div | S::Rem | S::Idiv | S::Irem => {
                self.execute_muldiv(opcode, operands, next_eip)
            }
            S::Neg | S::Not | S::Inc | S::Dec | S::Bswap | S::Bsf | S::Bsr => {
                self.execute_unary(opcode, operands, next_eip)
            }
            S::Mov => self.execute_mov(operands, next_eip),
            S::Movsx | S::Movzx => {
                let source = self.read_data(operands[0], 8, next_eip, None)? & 0xFF;
                let value = if opcode == S::Movsx {
                    (source as u8 as i8 as i32) as u32
                } else {
                    source
                };
                self.write_destination(operands[1], 32, value, next_eip, None)?;
                Ok(next_eip)
            }
            S::Lea => {
                let Operand::Ea(address) = operands[0] else {
                    return Err(ExecError::Architectural {
                        vector: 1,
                        error_code: 0,
                    });
                };
                let value = self.effective_address(&address, next_eip, None);
                self.write_destination(operands[1], 32, value, next_eip, None)?;
                Ok(next_eip)
            }
            S::Bt | S::Btc | S::Btr | S::Bts => self.execute_bit(opcode, operands, next_eip),
            S::Rol | S::Ror | S::Sar | S::Shl | S::Shr => {
                self.execute_shift(opcode, operands, next_eip)
            }
            S::Cmp | S::Test => self.execute_cmp_test(opcode, operands, next_eip),
            S::Clf | S::Stf | S::Rvf => self.execute_flag_mask(opcode, operands, next_eip),
            S::Push => self.execute_push(operands[0], next_eip),
            S::Pop => self.execute_pop(operands[0], next_eip),
            S::Call => self.execute_call(operands[0], next_eip),
            S::Jmp => self.target_value(operands[0], next_eip),
            S::Ret => self.execute_ret(None, next_eip),
            S::RetImm32 => {
                let Operand::Imm32(immediate) = operands[0] else {
                    return Err(ExecError::Architectural {
                        vector: 1,
                        error_code: 0,
                    });
                };
                self.execute_ret(Some(immediate), next_eip)
            }
            S::Cmpxchg => self.execute_cmpxchg(operands, next_eip),
            S::Ldcr => self.execute_ldcr(operands, next_eip),
            S::Stcr => self.execute_stcr(operands, next_eip),
            S::Int => self.execute_int(operands[0], next_eip),
            S::Iret => self.execute_iret(),
            S::TlbInv => {
                if self.state.cpl != 0 {
                    return Err(ExecError::Architectural {
                        vector: 2,
                        error_code: 0,
                    });
                }
                self.tlb.clear();
                Ok(next_eip)
            }
            S::TlbInvVa => {
                if self.state.cpl != 0 {
                    return Err(ExecError::Architectural {
                        vector: 2,
                        error_code: 0,
                    });
                }
                let address = self.read_data(operands[0], 32, next_eip, None)?;
                self.tlb.invalidate_va(address);
                Ok(next_eip)
            }
            S::Bp => self.execute_bp(next_eip),
            S::Nop => Ok(next_eip),
        }
    }

    fn pending_hardware_interrupt(&self) -> Option<(u8, bool)> {
        let timer_enabled = self.state.timer_ctrl & TIMER_PENDING != 0
            && self.state.timer_ctrl & TIMER_IRQ_ENABLE != 0;
        let timer_vector = ((self.state.timer_ctrl >> TIMER_VECTOR_SHIFT) & 0xFF) as u8;
        for vector in 16u16..=255 {
            let vector = vector as u8;
            let timer_here = timer_enabled && timer_vector == vector;
            let external_here = self.pending_external.contains(&vector);
            if !(timer_here || external_here) {
                continue;
            }
            let gate = self.state.gates[vector as usize];
            if self.state.gie && gate.enabled() && gate.target_cpl() <= self.state.cpl {
                return Some((vector, timer_here));
            }
        }
        None
    }

    fn enter_trap(
        &mut self,
        vector: u8,
        error_code: u32,
        return_eip: u32,
        page_fault_address: Option<u32>,
    ) {
        let gate = self.state.gates[vector as usize];
        let old_cpl = self.state.cpl;
        let old_gie = self.state.gie;
        self.state.trap_eip = return_eip;
        self.state.ret_cpl = old_cpl;
        self.state.saved_gie = old_gie;
        self.state.cpl = gate.target_cpl();
        self.state.gie = false;
        self.state.trap_cause = (error_code << 8) | u32::from(vector);
        if vector == 3 {
            if let Some(address) = page_fault_address {
                self.state.pf_addr = address;
            }
        }
        self.state.eip = gate.handler;
    }

    fn raise_exception(
        &mut self,
        vector: u8,
        error_code: u32,
        instruction_address: u32,
        return_eip: u32,
        page_fault_address: Option<u32>,
    ) -> StepOutcome {
        let gate = self.state.gates[vector as usize];
        if !gate.enabled() || gate.target_cpl() > self.state.cpl {
            return self.enter_fatal(FatalReason::Architectural {
                vector,
                error_code,
                instruction_address,
            });
        }
        self.enter_trap(vector, error_code, return_eip, page_fault_address);
        StepOutcome::TrapDelivered(TrapInfo {
            vector,
            error_code,
            instruction_address,
            return_eip,
            page_fault_address,
        })
    }

    fn execute_debug_status(&self, address: u32) -> Option<u32> {
        if self.state.cpl != 3 || !self.state.dbg_en {
            return None;
        }
        let mut status = 0u32;
        for offset in 0..5 {
            let bit = 1u32 << (1 + offset);
            if self.state.dbg_ctrl & bit != 0
                && self.state.dbg_addr[10 + offset as usize] == address
            {
                status |= bit;
            }
        }
        (status != 0).then_some(status)
    }

    fn range_contains(range: (u32, u8), address: u32) -> bool {
        (0..u32::from(range.1)).any(|offset| range.0.wrapping_add(offset) == address)
    }

    fn post_debug_status(&self) -> Option<u32> {
        if self.state.cpl != 3 || !self.state.dbg_en {
            return None;
        }
        let mut status = 0u32;
        for offset in 0..5usize {
            let read_bit = 1u32 << (11 + offset);
            let read_address = self.state.dbg_addr[offset];
            if self.state.dbg_ctrl & read_bit != 0
                && self
                    .data_reads
                    .iter()
                    .any(|range| Self::range_contains(*range, read_address))
            {
                status |= read_bit;
            }
            let write_bit = 1u32 << (6 + offset);
            let write_address = self.state.dbg_addr[5 + offset];
            if self.state.dbg_ctrl & write_bit != 0
                && self
                    .data_writes
                    .iter()
                    .any(|range| Self::range_contains(*range, write_address))
            {
                status |= write_bit;
            }
        }
        if self.state.dbg_ctrl & 1 != 0 {
            status |= 1;
        }
        (status != 0).then_some(status)
    }

    fn after_instruction(&mut self, address: u32, start_cpl: u8) -> StepOutcome {
        if let Some(code) = self.host_device.pending_exit.take() {
            self.host_device.pending_break = false;
            self.shutdown = Some(code);
            return StepOutcome::Stopped(StopReason::Shutdown { code });
        }
        if self.host_device.pending_break {
            self.host_device.pending_break = false;
            return StepOutcome::Stopped(StopReason::HostBreakpoint);
        }
        if start_cpl == 3 && self.state.cpl == 3 {
            if let Some(status) = self.post_debug_status() {
                self.state.dbg_status = status;
                let return_eip = self.state.eip;
                return self.raise_exception(5, 0, address, return_eip, None);
            }
        }
        StepOutcome::Retired
    }

    /// Advance by one boundary action or one instruction.
    pub fn step(&mut self) -> StepOutcome {
        if let Some(reason) = &self.fatal {
            return StepOutcome::Fatal(reason.clone());
        }
        if let Some(code) = self.shutdown {
            return StepOutcome::Stopped(StopReason::Shutdown { code });
        }
        self.started = true;
        let address = self.state.eip;
        if self.breakpoints.contains(&address) {
            return StepOutcome::Stopped(StopReason::AddressBreakpoint { address });
        }

        if let Some((vector, from_timer)) = self.pending_hardware_interrupt() {
            if from_timer {
                self.state.timer_ctrl &= !TIMER_PENDING;
            } else {
                self.pending_external.remove(&vector);
            }
            self.enter_trap(vector, 0, address, None);
            return StepOutcome::InterruptDelivered { vector };
        }

        let start_cpl = self.state.cpl;
        self.data_reads.clear();
        self.data_writes.clear();
        self.host_device.pending_exit = None;
        self.host_device.pending_break = false;

        let (instruction, length) = match self.fetch_instruction(address) {
            Ok(fetched) => fetched,
            Err(FetchError::Bus(error)) => {
                return self.enter_fatal(FatalReason::Bus(error));
            }
            Err(FetchError::PageFault {
                address: pf_address,
                error_code,
            }) => {
                return self.raise_exception(3, error_code, address, address, Some(pf_address));
            }
            Err(FetchError::Undecodable) => {
                return self.raise_exception(1, 0, address, address, None);
            }
        };

        if let Some(status) = self.execute_debug_status(address) {
            self.state.dbg_status = status;
            return self.raise_exception(5, 0, address, address, None);
        }

        let next_eip = address.wrapping_add(length as u32);
        if let Some(predicate) = instruction.predicate {
            if !condition_holds(predicate, &self.state) {
                self.state.eip = next_eip;
                self.instructions_retired += 1;
                return self.after_instruction(address, start_cpl);
            }
        }

        match self.execute(&instruction, next_eip) {
            Ok(target_eip) => {
                self.state.eip = target_eip;
                self.instructions_retired += 1;
                self.after_instruction(address, start_cpl)
            }
            Err(ExecError::SoftwareTrap { vector, return_eip }) => {
                self.host_device.pending_exit = None;
                self.host_device.pending_break = false;
                self.enter_trap(vector, 0, return_eip, None);
                StepOutcome::TrapDelivered(TrapInfo {
                    vector,
                    error_code: 0,
                    instruction_address: address,
                    return_eip,
                    page_fault_address: None,
                })
            }
            Err(ExecError::Architectural { vector, error_code }) => {
                self.host_device.pending_exit = None;
                self.host_device.pending_break = false;
                self.raise_exception(vector, error_code, address, address, None)
            }
            Err(ExecError::PageFault {
                address: pf_address,
                error_code,
            }) => {
                self.host_device.pending_exit = None;
                self.host_device.pending_break = false;
                self.raise_exception(3, error_code, address, address, Some(pf_address))
            }
            Err(ExecError::Bus(error)) => {
                self.host_device.pending_exit = None;
                self.host_device.pending_break = false;
                self.enter_fatal(FatalReason::Bus(error))
            }
        }
    }
}
