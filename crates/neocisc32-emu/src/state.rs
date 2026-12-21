//! Architectural state for the Stage 1 integer machine.

pub const DEFINED_FLAGS_MASK: u32 = 0x1F;
pub const CF: u32 = 1 << 0;
pub const PF: u32 = 1 << 1;
pub const ZF: u32 = 1 << 2;
pub const SF: u32 = 1 << 3;
pub const OF: u32 = 1 << 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineState {
    pub gpr: [u32; 32],
    pub eip: u32,
    pub eflags: u32,
}

impl MachineState {
    pub fn new(entry: u32) -> Self {
        Self {
            gpr: [0; 32],
            eip: entry,
            eflags: 0,
        }
    }

    pub fn gpr(&self, code: u8) -> u32 {
        self.gpr[code as usize & 31]
    }

    pub fn set_gpr(&mut self, code: u8, value: u32) {
        self.gpr[code as usize & 31] = value;
    }

    pub fn flag(&self, bit: u32) -> bool {
        self.eflags & bit != 0
    }

    pub fn set_flag(&mut self, bit: u32, value: bool) {
        if value {
            self.eflags |= bit;
        } else {
            self.eflags &= !bit;
        }
        self.eflags &= DEFINED_FLAGS_MASK;
    }

    pub fn set_oflags(&mut self, cf: bool, pf: bool, zf: bool, sf: bool, of: bool) {
        let mut flags = 0u32;
        if cf {
            flags |= CF;
        }
        if pf {
            flags |= PF;
        }
        if zf {
            flags |= ZF;
        }
        if sf {
            flags |= SF;
        }
        if of {
            flags |= OF;
        }
        self.eflags = flags;
    }
}

impl Default for MachineState {
    fn default() -> Self {
        Self::new(0)
    }
}
