//! Base-integer execution, bus dispatch, and the public step API.

use std::collections::BTreeSet;

use neocisc32_isa::{
    decode_one, Address, CodecError, DispSize, Instruction, Opcode, Operand, ScalarForm,
    ScalarOpcode, WidthMode, MAX_SCALAR_LEN,
};

use crate::error::{
    AccessKind, BusError, ConfigError, FatalReason, LoadError, StepOutcome, StopReason,
};
use crate::flags::{
    add_flags, condition_holds, logical_flags, result_flags, signed_value, sub_flags, width_mask,
    FlagSet,
};
use crate::host::{HostConsole, HostDevice};
use crate::memory::{Memory, HOST_PAGE_BASE, PAGE_SIZE};
use crate::state::{MachineState, CF, DEFINED_FLAGS_MASK, OF, PF, SF, ZF};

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
    Undecodable,
}

enum ExecError {
    Bus(BusError),
    Architectural { vector: u8, error_code: u32 },
    Unimplemented(Opcode),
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

    fn fetch_instruction(&self, eip: u32) -> Result<(Instruction, u8), FetchError> {
        if eip >= self.memory.size() {
            return Err(FetchError::Bus(BusError {
                access: AccessKind::Fetch,
                address: eip,
                size: 1,
            }));
        }
        let available = (self.memory.size() - eip).min(MAX_SCALAR_LEN as u32) as usize;
        let bytes = self
            .memory
            .read(eip, available, AccessKind::Fetch)
            .map_err(FetchError::Bus)?;
        match decode_one(&bytes) {
            Ok(decoded) => Ok((decoded.instruction, decoded.len)),
            Err(CodecError::Truncated | CodecError::NoInstruction) => {
                Err(FetchError::Bus(BusError {
                    access: AccessKind::Fetch,
                    address: eip,
                    size: available as u8,
                }))
            }
            Err(_) => Err(FetchError::Undecodable),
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
                Ok(self.read_bus(effective, 1, AccessKind::Read)?)
            }
            Operand::Mem32(address) => {
                let effective = self.effective_address(&address, next_eip, sp_override);
                self.read_bus(effective, 4, AccessKind::Read)
                    .map_err(Into::into)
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
                self.write_bus(effective, 1, value & mask)
                    .map_err(Into::into)
            }
            Operand::Mem32(address) => {
                let effective = self.effective_address(&address, next_eip, sp_override);
                self.write_bus(effective, 4, value).map_err(Into::into)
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
                self.read_bus(effective, 4, AccessKind::Read)
                    .map_err(Into::into)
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
        self.write_bus(new_sp, 4, value)?;
        self.state.set_gpr(2, new_sp);
        Ok(next_eip)
    }

    fn execute_pop(&mut self, operand: Operand, next_eip: u32) -> Result<u32, ExecError> {
        let old_sp = self.state.gpr(2);
        let value = self.read_bus(old_sp, 4, AccessKind::Read)?;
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
        self.write_bus(new_sp, 4, next_eip)?;
        self.state.set_gpr(2, new_sp);
        Ok(destination)
    }

    fn execute_ret(&mut self, immediate: Option<u32>, next_eip: u32) -> Result<u32, ExecError> {
        let _ = next_eip;
        let old_sp = self.state.gpr(2);
        let return_eip = self.read_bus(old_sp, 4, AccessKind::Read)?;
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
            Some(address) => self.read_bus(address, 4, AccessKind::Read)?,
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
                self.write_bus(address, 4, replacement)?;
            } else if let Operand::Reg32(code) = operands[2] {
                self.state.set_gpr(code, replacement);
            }
        } else {
            self.state.set_gpr(expected_register, old_destination);
        }
        flags.write(&mut self.state);
        Ok(next_eip)
    }

    fn execute(&mut self, instruction: &Instruction, next_eip: u32) -> Result<u32, ExecError> {
        let Opcode::Scalar(opcode) = instruction.opcode else {
            return Err(ExecError::Unimplemented(instruction.opcode));
        };
        let operands = instruction.operands.as_slice();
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
            S::Nop => Ok(next_eip),
            other => Err(ExecError::Unimplemented(Opcode::Scalar(other))),
        }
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
        let (instruction, length) = match self.fetch_instruction(address) {
            Ok(fetched) => fetched,
            Err(FetchError::Bus(error)) => {
                return self.enter_fatal(FatalReason::Bus(error));
            }
            Err(FetchError::Undecodable) => {
                return self.enter_fatal(FatalReason::Architectural {
                    vector: 1,
                    error_code: 0,
                    instruction_address: address,
                });
            }
        };
        let next_eip = address.wrapping_add(length as u32);
        self.host_device.pending_exit = None;
        self.host_device.pending_break = false;
        if let Some(predicate) = instruction.predicate {
            if !condition_holds(predicate, &self.state) {
                self.state.eip = next_eip;
                self.instructions_retired += 1;
                return StepOutcome::Retired;
            }
        }
        match self.execute(&instruction, next_eip) {
            Ok(target_eip) => {
                self.state.eip = target_eip;
                self.instructions_retired += 1;
                if let Some(code) = self.host_device.pending_exit.take() {
                    self.host_device.pending_break = false;
                    self.shutdown = Some(code);
                    return StepOutcome::Stopped(StopReason::Shutdown { code });
                }
                if self.host_device.pending_break {
                    self.host_device.pending_break = false;
                    return StepOutcome::Stopped(StopReason::HostBreakpoint);
                }
                StepOutcome::Retired
            }
            Err(error) => {
                self.host_device.pending_exit = None;
                self.host_device.pending_break = false;
                let reason = match error {
                    ExecError::Bus(error) => FatalReason::Bus(error),
                    ExecError::Architectural { vector, error_code } => FatalReason::Architectural {
                        vector,
                        error_code,
                        instruction_address: address,
                    },
                    ExecError::Unimplemented(opcode) => FatalReason::Unimplemented(opcode),
                };
                self.enter_fatal(reason)
            }
        }
    }
}
