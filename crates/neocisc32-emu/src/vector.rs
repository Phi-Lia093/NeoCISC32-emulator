//! Stage 3 SIMD execution: vector state, masks, memory, integer lanes,
//! software floating point, conversions, and constants.

use neocisc32_isa::{Address, Operand, VectorOpcode as V, VectorType as T};

use super::{Emulator, ExecError, PageAccess};
use crate::float::{self, FloatFormat, F32, F64};
use crate::host::HostConsole;

type Vector = [u8; 64];

fn vector(operand: Operand) -> Result<u8, ExecError> {
    match operand {
        Operand::VectorReg(register) => Ok(register),
        _ => Err(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        }),
    }
}

fn mask(operand: Operand) -> Result<usize, ExecError> {
    match operand {
        Operand::Mask(register) => Ok(register as usize),
        _ => Err(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        }),
    }
}

fn memory(operand: Operand) -> Result<Address, ExecError> {
    match operand {
        Operand::VectorMem(address) => Ok(address),
        _ => Err(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        }),
    }
}

fn immediate(operand: Operand) -> Result<u8, ExecError> {
    match operand {
        Operand::Imm8(value) => Ok(value),
        _ => Err(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        }),
    }
}

fn lane_bytes(kind: T) -> usize {
    (kind.lane_width_bits().unwrap_or(0) as usize) / 8
}

fn lane_count(kind: T) -> usize {
    kind.lane_count().unwrap_or(0) as usize
}

fn read_lane(data: &Vector, index: usize, width: usize) -> u64 {
    let mut bytes = [0u8; 8];
    let offset = index * width;
    bytes[..width].copy_from_slice(&data[offset..offset + width]);
    u64::from_le_bytes(bytes)
}

fn write_lane(data: &mut Vector, index: usize, width: usize, value: u64) {
    let offset = index * width;
    let bytes = value.to_le_bytes();
    data[offset..offset + width].copy_from_slice(&bytes[..width]);
}

fn lane_mask(width: usize) -> u64 {
    if width == 8 {
        u64::MAX
    } else {
        (1u64 << (width * 8)) - 1
    }
}

fn signed_lane(value: u64, width: usize) -> i64 {
    match width {
        1 => value as u8 as i8 as i64,
        2 => value as u16 as i16 as i64,
        4 => value as u32 as i32 as i64,
        _ => value as i64,
    }
}

fn signed_type(kind: T) -> bool {
    matches!(kind, T::I8 | T::I16 | T::I32 | T::I64)
}

fn float_format(kind: T) -> Option<FloatFormat> {
    match kind {
        T::F32 => Some(F32),
        T::F64 => Some(F64),
        _ => None,
    }
}

fn float_bits(value: u64, format: FloatFormat) -> u64 {
    if format.total_bits == 32 {
        value & 0xFFFF_FFFF
    } else {
        value
    }
}

impl<H: HostConsole> Emulator<H> {
    fn copy_vector(&self, register: u8) -> Vector {
        self.state.vector_registers[register as usize]
    }

    fn write_vector(&mut self, register: u8, data: Vector) {
        self.state.vector_registers[register as usize] = data;
    }

    fn check_vector_address(&self, address: u32) -> Result<(), ExecError> {
        let offset = address & 0xFFF;
        if address & 63 != 0 || offset > 0x1000 - 64 {
            return Err(ExecError::Architectural {
                vector: 2,
                error_code: 0,
            });
        }
        Ok(())
    }

    fn vector_memory_address(&self, address: &Address, next_eip: u32) -> u32 {
        self.effective_address(address, next_eip, None)
    }

    fn read_vector_block(&mut self, address: &Address, next_eip: u32) -> Result<Vector, ExecError> {
        let effective = self.vector_memory_address(address, next_eip);
        self.check_vector_address(effective)?;
        let bytes = self.read_memory_bytes(effective, 64, PageAccess::read(), true)?;
        let mut output = [0u8; 64];
        output.copy_from_slice(&bytes);
        Ok(output)
    }

    fn write_vector_block(
        &mut self,
        address: &Address,
        next_eip: u32,
        value: &Vector,
    ) -> Result<(), ExecError> {
        let effective = self.vector_memory_address(address, next_eip);
        self.check_vector_address(effective)?;
        self.write_memory_bytes(effective, value, PageAccess::write(), true)
    }

    fn execute_integer_binary(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let left = self.copy_vector(vector(operands[0])?);
        let right = self.copy_vector(vector(operands[1])?);
        let destination = vector(operands[2])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let mask = lane_mask(width);
        let is_signed = signed_type(kind);
        let mut output = left;
        match opcode {
            V::Vadd | V::Vsub => {
                for index in 0..lanes {
                    let a = read_lane(&left, index, width);
                    let b = read_lane(&right, index, width);
                    let result = if opcode == V::Vadd {
                        a.wrapping_add(b)
                    } else {
                        a.wrapping_sub(b)
                    };
                    write_lane(&mut output, index, width, result & mask);
                }
            }
            V::Vaddsat | V::Vsubsat => {
                let add = opcode == V::Vaddsat;
                let signed_min = -(1i128 << (width * 8 - 1));
                let signed_max = (1i128 << (width * 8 - 1)) - 1;
                let unsigned_max = if width == 8 {
                    u64::MAX as i128
                } else {
                    (1i128 << (width * 8)) - 1
                };
                for index in 0..lanes {
                    let a = read_lane(&left, index, width);
                    let b = read_lane(&right, index, width);
                    let result = if is_signed {
                        let a = signed_lane(a, width) as i128;
                        let b = signed_lane(b, width) as i128;
                        let value = if add { a + b } else { a - b };
                        value.clamp(signed_min, signed_max) as u64
                    } else {
                        let value = if add {
                            a as i128 + b as i128
                        } else if a >= b {
                            (a - b) as i128
                        } else {
                            0
                        };
                        value.clamp(0, unsigned_max) as u64
                    };
                    write_lane(&mut output, index, width, result & mask);
                }
            }
            V::Vmin | V::Vmax => {
                let maximum = opcode == V::Vmax;
                for index in 0..lanes {
                    let a = read_lane(&left, index, width);
                    let b = read_lane(&right, index, width);
                    let a_less = if is_signed {
                        signed_lane(a, width) < signed_lane(b, width)
                    } else {
                        a < b
                    };
                    let chosen = if (a_less && !maximum) || (!a_less && maximum) {
                        a
                    } else {
                        b
                    };
                    write_lane(&mut output, index, width, chosen);
                }
            }
            V::Vand | V::Vor | V::Vxor => {
                for index in 0..64 {
                    output[index] = match opcode {
                        V::Vand => left[index] & right[index],
                        V::Vor => left[index] | right[index],
                        _ => left[index] ^ right[index],
                    };
                }
            }
            _ => unreachable!("not an integer binary operation"),
        }
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_integer_unary(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let source = self.copy_vector(vector(operands[0])?);
        let destination = vector(operands[1])?;
        let mut output = source;
        match opcode {
            V::Vnot => {
                for byte in &mut output {
                    *byte = !*byte;
                }
            }
            V::Vneg | V::Vabs => {
                let width = lane_bytes(kind);
                let lanes = lane_count(kind);
                let mask = lane_mask(width);
                for index in 0..lanes {
                    let value = read_lane(&source, index, width);
                    let result = if opcode == V::Vneg || signed_lane(value, width) < 0 {
                        value.wrapping_neg()
                    } else {
                        value
                    };
                    write_lane(&mut output, index, width, result & mask);
                }
            }
            _ => unreachable!("not an integer unary operation"),
        }
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_vector_shift(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let source = self.copy_vector(vector(operands[0])?);
        let count_vector = match operands[1] {
            Operand::VectorReg(register) => Some(self.copy_vector(register)),
            Operand::Imm8(value) => Some({
                let mut broadcast = [0u8; 64];
                let width = lane_bytes(kind);
                let lanes = lane_count(kind);
                for index in 0..lanes {
                    write_lane(&mut broadcast, index, width, u64::from(value));
                }
                broadcast
            }),
            _ => None,
        };
        let destination = vector(operands[2])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let mask = lane_mask(width);
        let count_mask = (width as u64 * 8) - 1;
        let mut output = source;
        for index in 0..lanes {
            let value = read_lane(&source, index, width);
            let count = count_vector
                .map(|counts| read_lane(&counts, index, width))
                .unwrap_or(0)
                & count_mask;
            let result = match opcode {
                V::Vshl => (value << count) & mask,
                V::Vshr => value >> count,
                V::Vsar => {
                    let signed = signed_lane(value, width);
                    (signed >> count) as u64 & mask
                }
                V::Vrotl => {
                    let bits = width * 8;
                    if count == 0 {
                        value
                    } else {
                        ((value << count) | (value >> (bits - count as usize))) & mask
                    }
                }
                V::Vrotr => {
                    let bits = width * 8;
                    if count == 0 {
                        value
                    } else {
                        ((value >> count) | (value << (bits - count as usize))) & mask
                    }
                }
                _ => unreachable!(),
            };
            write_lane(&mut output, index, width, result);
        }
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_compare(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let left = self.copy_vector(vector(operands[0])?);
        let right = self.copy_vector(vector(operands[1])?);
        let destination = mask(operands[2])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let is_signed = signed_type(kind);
        let mut result = 0u64;
        for index in 0..lanes {
            let a = read_lane(&left, index, width);
            let b = read_lane(&right, index, width);
            let condition = match opcode {
                V::Veq => a == b,
                V::Vne => a != b,
                V::Vlt => {
                    if is_signed {
                        signed_lane(a, width) < signed_lane(b, width)
                    } else {
                        a < b
                    }
                }
                V::Vle => {
                    if is_signed {
                        signed_lane(a, width) <= signed_lane(b, width)
                    } else {
                        a <= b
                    }
                }
                V::Vgt => {
                    if is_signed {
                        signed_lane(a, width) > signed_lane(b, width)
                    } else {
                        a > b
                    }
                }
                V::Vge => {
                    if is_signed {
                        signed_lane(a, width) >= signed_lane(b, width)
                    } else {
                        a >= b
                    }
                }
                _ => unreachable!(),
            };
            if condition {
                result |= 1u64 << index;
            }
        }
        self.state.vmask[destination] = result;
        Ok(())
    }

    fn execute_multiply(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let left = self.copy_vector(vector(operands[0])?);
        let right = self.copy_vector(vector(operands[1])?);
        let destination = vector(operands[2])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let mask = lane_mask(width);
        let high = opcode == V::Vmulhi;
        let is_signed = signed_type(kind);
        let mut output = left;
        for index in 0..lanes {
            let a = read_lane(&left, index, width);
            let b = read_lane(&right, index, width);
            let product = if is_signed {
                (signed_lane(a, width) as i128 * signed_lane(b, width) as i128) as u128
            } else {
                u128::from(a) * u128::from(b)
            };
            let result = if high {
                (product >> (width * 8)) as u64 & mask
            } else {
                product as u64 & mask
            };
            write_lane(&mut output, index, width, result);
        }
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_divide(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let dividend = self.copy_vector(vector(operands[0])?);
        let divisor = self.copy_vector(vector(operands[1])?);
        let destination = vector(operands[2])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let mask = lane_mask(width);
        let is_signed = signed_type(kind);
        let quotient = opcode == V::Vdivq;
        let signed_min = 1u64 << (width * 8 - 1);
        let mut output = dividend;
        for index in 0..lanes {
            let a = read_lane(&dividend, index, width);
            let b = read_lane(&divisor, index, width);
            if b == 0 {
                return Err(vector_divide_error(index, 0));
            }
            let result = if is_signed {
                if quotient && a == signed_min && b == mask {
                    return Err(vector_divide_error(index, 1));
                }
                let a = signed_lane(a, width);
                let b = signed_lane(b, width);
                if quotient {
                    (a / b) as u64 & mask
                } else if a == i64::MIN >> (64 - width * 8) && b == -1 {
                    0
                } else {
                    (a % b) as u64 & mask
                }
            } else if quotient {
                a / b
            } else {
                a % b
            };
            write_lane(&mut output, index, width, result);
        }
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_float_binary(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let format = float_format(kind).ok_or(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        })?;
        let left = self.copy_vector(vector(operands[0])?);
        let right = self.copy_vector(vector(operands[1])?);
        let destination = vector(operands[2])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let rounding = self.state.vfp_csr & 3;
        let mut flags = 0u32;
        let mut output = left;
        for index in 0..lanes {
            let a = read_lane(&left, index, width);
            let b = read_lane(&right, index, width);
            let result = match opcode {
                V::Vfadd => float::add(a, b, format, rounding, &mut flags),
                V::Vfsub => float::sub(a, b, format, rounding, &mut flags),
                V::Vfmul => float::mul(a, b, format, rounding, &mut flags),
                V::Vfdiv => float::div(a, b, format, rounding, &mut flags),
                V::Vfmin => float::minimum_maximum(a, b, format, false, &mut flags),
                V::Vfmax => float::minimum_maximum(a, b, format, true, &mut flags),
                _ => unreachable!(),
            };
            write_lane(&mut output, index, width, float_bits(result, format));
        }
        self.state.vfp_csr |= flags;
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_float_sqrt(
        &mut self,
        kind: T,
        operand: Operand,
        destination: Operand,
    ) -> Result<(), ExecError> {
        let format = float_format(kind).ok_or(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        })?;
        let source = self.copy_vector(vector(operand)?);
        let destination = vector(destination)?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let rounding = self.state.vfp_csr & 3;
        let mut flags = 0u32;
        let mut output = source;
        for index in 0..lanes {
            let value = read_lane(&source, index, width);
            let result = float::sqrt(value, format, rounding, &mut flags);
            write_lane(&mut output, index, width, float_bits(result, format));
        }
        self.state.vfp_csr |= flags;
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_float_sign(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
    ) -> Result<(), ExecError> {
        let format = float_format(kind).ok_or(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        })?;
        let source = self.copy_vector(vector(operands[0])?);
        let mut output = source;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let sign_mask = match format.total_bits {
            32 => 0x8000_0000u64,
            _ => 0x8000_0000_0000_0000u64,
        };
        if opcode == V::Vfcopysign {
            let signs = self.copy_vector(vector(operands[1])?);
            let destination = vector(operands[2])?;
            for index in 0..lanes {
                let magnitude = read_lane(&source, index, width);
                let sign = read_lane(&signs, index, width);
                let result = (magnitude & !sign_mask) | (sign & sign_mask);
                write_lane(&mut output, index, width, result);
            }
            self.write_vector(destination, output);
        } else {
            let destination = vector(operands[1])?;
            for index in 0..lanes {
                let value = read_lane(&source, index, width);
                let result = match opcode {
                    V::Vfabs => value & !sign_mask,
                    V::Vfneg => value ^ sign_mask,
                    _ => unreachable!(),
                };
                write_lane(&mut output, index, width, result);
            }
            self.write_vector(destination, output);
        }
        Ok(())
    }

    fn execute_fma(&mut self, kind: T, operands: &[Operand]) -> Result<(), ExecError> {
        let format = float_format(kind).ok_or(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        })?;
        let a = self.copy_vector(vector(operands[0])?);
        let b = self.copy_vector(vector(operands[1])?);
        let c = self.copy_vector(vector(operands[2])?);
        let destination = vector(operands[3])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let rounding = self.state.vfp_csr & 3;
        let mut flags = 0u32;
        let mut output = a;
        for index in 0..lanes {
            let result = float::fma(
                read_lane(&a, index, width),
                read_lane(&b, index, width),
                read_lane(&c, index, width),
                format,
                rounding,
                &mut flags,
            );
            write_lane(&mut output, index, width, float_bits(result, format));
        }
        self.state.vfp_csr |= flags;
        self.write_vector(destination, output);
        Ok(())
    }

    fn execute_fcmp(&mut self, kind: T, operands: &[Operand]) -> Result<(), ExecError> {
        let format = float_format(kind).ok_or(ExecError::Architectural {
            vector: 1,
            error_code: 0,
        })?;
        let predicate = immediate(operands[0])?;
        let left = self.copy_vector(vector(operands[1])?);
        let right = self.copy_vector(vector(operands[2])?);
        let destination = mask(operands[3])?;
        let width = lane_bytes(kind);
        let lanes = lane_count(kind);
        let mut flags = 0u32;
        let mut result = 0u64;
        for index in 0..lanes {
            if float::compare(
                read_lane(&left, index, width),
                read_lane(&right, index, width),
                format,
                predicate,
                &mut flags,
            ) {
                result |= 1u64 << index;
            }
        }
        self.state.vfp_csr |= flags;
        self.state.vmask[destination] = result;
        Ok(())
    }

    fn convert_lane(value: u64, source: T, destination: T, rounding: u32, flags: &mut u32) -> u64 {
        let source_width = (source.lane_width_bits().unwrap() / 8) as usize;
        let destination_width = (destination.lane_width_bits().unwrap() / 8) as usize;
        let source_signed = signed_type(source);
        let destination_signed = signed_type(destination);
        let source_float = float_format(source);
        let destination_float = float_format(destination);
        match (source_float, destination_float) {
            (Some(source_format), Some(destination_format)) => {
                float::convert_float(value, source_format, destination_format, rounding, flags)
            }
            (Some(source_format), None) => float::float_to_integer(
                value,
                source_format,
                (destination_width * 8) as u32,
                destination_signed,
                rounding,
                flags,
            ),
            (None, Some(destination_format)) => float::integer_to_float(
                value,
                (source_width * 8) as u32,
                source_signed,
                destination_format,
                rounding,
                flags,
            ),
            (None, None) => {
                let mask = lane_mask(destination_width);
                if destination_width > source_width {
                    if source_signed {
                        signed_lane(value, source_width) as u64 & mask
                    } else {
                        value & lane_mask(source_width)
                    }
                } else {
                    value & mask
                }
            }
        }
    }

    fn execute_convert(&mut self, source: T, operands: &[Operand]) -> Result<(), ExecError> {
        let control = immediate(operands[0])?;
        let destination = match T::from_code(control & 0x0F) {
            Some(kind) if kind != T::Raw => kind,
            _ => {
                return Err(ExecError::Architectural {
                    vector: 1,
                    error_code: 0,
                });
            }
        };
        let group = (control >> 4) & 7;
        let input = self.copy_vector(vector(operands[1])?);
        let destination_register = vector(operands[2])?;
        let source_lanes = lane_count(source);
        let destination_lanes = lane_count(destination);
        let source_width = lane_bytes(source);
        let destination_width = lane_bytes(destination);
        let rounding = self.state.vfp_csr & 3;
        let mut flags = 0u32;
        let mut output = [0u8; 64];
        if source_lanes >= destination_lanes {
            for index in 0..destination_lanes {
                let source_index = if source_lanes == destination_lanes {
                    index
                } else {
                    group as usize * destination_lanes + index
                };
                let value = read_lane(&input, source_index, source_width);
                let converted =
                    Self::convert_lane(value, source, destination, rounding, &mut flags);
                write_lane(&mut output, index, destination_width, converted);
            }
        } else {
            for index in 0..source_lanes {
                let value = read_lane(&input, index, source_width);
                let converted =
                    Self::convert_lane(value, source, destination, rounding, &mut flags);
                let destination_index = group as usize * source_lanes + index;
                write_lane(&mut output, destination_index, destination_width, converted);
            }
        }
        self.state.vfp_csr |= flags;
        self.write_vector(destination_register, output);
        Ok(())
    }

    pub(super) fn execute_vector(
        &mut self,
        opcode: V,
        kind: T,
        operands: &[Operand],
        next_eip: u32,
    ) -> Result<u32, ExecError> {
        if !self.state.simd_en {
            return Err(ExecError::Architectural {
                vector: 6,
                error_code: 0,
            });
        }
        match opcode {
            V::Vld => {
                let address = memory(operands[0])?;
                let destination = vector(operands[1])?;
                let value = self.read_vector_block(&address, next_eip)?;
                self.write_vector(destination, value);
            }
            V::Vst => {
                let source = self.copy_vector(vector(operands[0])?);
                let address = memory(operands[1])?;
                self.write_vector_block(&address, next_eip, &source)?;
            }
            V::Vldbcst => {
                let address = memory(operands[0])?;
                let destination = vector(operands[1])?;
                let effective = self.vector_memory_address(&address, next_eip);
                self.check_vector_address(effective)?;
                let width = lane_bytes(kind);
                let element =
                    self.read_memory_bytes(effective, width as u8, PageAccess::read(), true)?;
                let mut output = [0u8; 64];
                for index in 0..lane_count(kind) {
                    output[index * width..(index + 1) * width].copy_from_slice(&element[..width]);
                }
                self.write_vector(destination, output);
            }
            V::Vmov => {
                let source = self.copy_vector(vector(operands[0])?);
                let destination = vector(operands[1])?;
                self.write_vector(destination, source);
            }
            V::Vbcast => {
                let lane = immediate(operands[0])? as usize;
                let source = self.copy_vector(vector(operands[1])?);
                let destination = vector(operands[2])?;
                let width = lane_bytes(kind);
                let lanes = lane_count(kind);
                if lane >= lanes {
                    return Err(ExecError::Architectural {
                        vector: 1,
                        error_code: 0,
                    });
                }
                let element = &source[lane * width..(lane + 1) * width];
                let mut output = [0u8; 64];
                for index in 0..lanes {
                    output[index * width..(index + 1) * width].copy_from_slice(element);
                }
                self.write_vector(destination, output);
            }
            V::Vsel => {
                let selected = self.state.vmask[mask(operands[0])?];
                let when_true = self.copy_vector(vector(operands[1])?);
                let when_false = self.copy_vector(vector(operands[2])?);
                let destination = vector(operands[3])?;
                let width = lane_bytes(kind);
                let lanes = lane_count(kind);
                let mut output = when_false;
                for index in 0..lanes {
                    if selected & (1u64 << index) != 0 {
                        let start = index * width;
                        output[start..start + width]
                            .copy_from_slice(&when_true[start..start + width]);
                    }
                }
                self.write_vector(destination, output);
            }
            V::Veq | V::Vne | V::Vlt | V::Vle | V::Vgt | V::Vge => {
                self.execute_compare(opcode, kind, operands)?;
            }
            V::Vfcmp => self.execute_fcmp(kind, operands)?,
            V::Vmaskand | V::Vmaskor | V::Vmaskxor => {
                let left = self.state.vmask[mask(operands[0])?];
                let right = self.state.vmask[mask(operands[1])?];
                let destination = mask(operands[2])?;
                self.state.vmask[destination] = match opcode {
                    V::Vmaskand => left & right,
                    V::Vmaskor => left | right,
                    _ => left ^ right,
                };
            }
            V::Vmasknot => {
                let source = self.state.vmask[mask(operands[0])?];
                let destination = mask(operands[1])?;
                self.state.vmask[destination] = !source;
            }
            V::Vadd
            | V::Vsub
            | V::Vaddsat
            | V::Vsubsat
            | V::Vmin
            | V::Vmax
            | V::Vand
            | V::Vor
            | V::Vxor => {
                self.execute_integer_binary(opcode, kind, operands)?;
            }
            V::Vneg | V::Vnot | V::Vabs => {
                self.execute_integer_unary(opcode, kind, operands)?;
            }
            V::Vshl | V::Vshr | V::Vsar | V::Vrotl | V::Vrotr => {
                self.execute_vector_shift(opcode, kind, operands)?;
            }
            V::Vmullo | V::Vmulhi => self.execute_multiply(opcode, kind, operands)?,
            V::Vdivq | V::Vdivr => self.execute_divide(opcode, kind, operands)?,
            V::Vfadd | V::Vfsub | V::Vfmul | V::Vfdiv | V::Vfmin | V::Vfmax => {
                self.execute_float_binary(opcode, kind, operands)?;
            }
            V::Vfsqrt => self.execute_float_sqrt(kind, operands[0], operands[1])?,
            V::Vfabs | V::Vfneg | V::Vfcopysign => {
                self.execute_float_sign(opcode, kind, operands)?;
            }
            V::Vffma => self.execute_fma(kind, operands)?,
            V::Vcvt => self.execute_convert(kind, operands)?,
            V::Vpi
            | V::Vhalfpi
            | V::Vquarterpi
            | V::V2pi
            | V::Vln2
            | V::Vlog2e
            | V::Vlog10e
            | V::Vsqrt2
            | V::Ve => {
                let format = float_format(kind).ok_or(ExecError::Architectural {
                    vector: 1,
                    error_code: 0,
                })?;
                let destination = vector(operands[0])?;
                let bits = match (opcode, format.total_bits) {
                    (V::Vpi, 32) => 0x4049_0FDB,
                    (V::Vhalfpi, 32) => 0x3FC9_0FDB,
                    (V::Vquarterpi, 32) => 0x3F49_0FDB,
                    (V::V2pi, 32) => 0x40C9_0FDB,
                    (V::Vln2, 32) => 0x3F31_7218,
                    (V::Vlog2e, 32) => 0x3FB8_AA3B,
                    (V::Vlog10e, 32) => 0x3EDE_5BD9,
                    (V::Vsqrt2, 32) => 0x3FB5_04F3,
                    (V::Ve, 32) => 0x402D_F854,
                    (V::Vpi, 64) => 0x4009_21FB_5444_2D18,
                    (V::Vhalfpi, 64) => 0x3FF9_21FB_5444_2D18,
                    (V::Vquarterpi, 64) => 0x3FE9_21FB_5444_2D18,
                    (V::V2pi, 64) => 0x4019_21FB_5444_2D18,
                    (V::Vln2, 64) => 0x3FE6_2E42_FEFA_39EF,
                    (V::Vlog2e, 64) => 0x3FF7_1547_652B_82FE,
                    (V::Vlog10e, 64) => 0x3FDB_CB7B_1526_E50E,
                    (V::Vsqrt2, 64) => 0x3FF6_A09E_667F_3BCD,
                    (V::Ve, 64) => 0x4005_BF0A_8B14_5769,
                    _ => unreachable!(),
                };
                let width = lane_bytes(kind);
                let mut output = [0u8; 64];
                for index in 0..lane_count(kind) {
                    write_lane(&mut output, index, width, bits);
                }
                self.write_vector(destination, output);
            }
        }
        Ok(next_eip)
    }
}

fn vector_divide_error(lane: usize, reason: u8) -> ExecError {
    ExecError::Architectural {
        vector: 0,
        error_code: 0x0080_0000 | ((lane as u32) << 2) | u32::from(reason),
    }
}
