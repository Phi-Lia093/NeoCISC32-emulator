#![allow(dead_code)]

use crate::common::emulator_from_source;
use neocisc32_emu::{Emulator, StepOutcome};

pub const VFP_IE: u32 = 0x08;
pub const VFP_ZE: u32 = 0x10;
pub const VFP_OE: u32 = 0x20;
pub const VFP_UE: u32 = 0x40;
pub const VFP_PE: u32 = 0x80;

pub fn vector_emulator(source: &str) -> Emulator<Vec<u8>> {
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().simd_en = true;
    emulator
}

pub fn set_vector(emulator: &mut Emulator<Vec<u8>>, register: u8, data: [u8; 64]) {
    emulator.state_mut().vector_registers[register as usize] = data;
}

pub fn get_vector(emulator: &Emulator<Vec<u8>>, register: u8) -> [u8; 64] {
    emulator.state().vector_registers[register as usize]
}

pub fn vector_lanes(width: usize, values: &[u64]) -> [u8; 64] {
    let mut output = [0u8; 64];
    for (index, value) in values.iter().enumerate() {
        if index * width >= 64 {
            break;
        }
        let bytes = value.to_le_bytes();
        output[index * width..(index + 1) * width].copy_from_slice(&bytes[..width]);
    }
    output
}

pub fn vector_lane(data: &[u8; 64], index: usize, width: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes[..width].copy_from_slice(&data[index * width..(index + 1) * width]);
    u64::from_le_bytes(bytes)
}

pub fn retired(emulator: &mut Emulator<Vec<u8>>) {
    let outcome = emulator.step();
    assert!(
        matches!(outcome, StepOutcome::Retired),
        "expected retired, got {outcome:?}"
    );
}

pub fn raw_lanes(width: usize, count: usize, value: u64) -> [u8; 64] {
    let mask = if width == 8 {
        u64::MAX
    } else {
        (1u64 << (width * 8)) - 1
    };
    let mut output = [0u8; 64];
    for index in 0..count {
        let bytes = (value & mask).to_le_bytes();
        output[index * width..(index + 1) * width].copy_from_slice(&bytes[..width]);
    }
    output
}
