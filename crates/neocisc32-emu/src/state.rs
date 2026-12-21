//! Architectural state for the NeoCISC32 machine.

pub const DEFINED_FLAGS_MASK: u32 = 0x1F;
pub const CF: u32 = 1 << 0;
pub const PF: u32 = 1 << 1;
pub const ZF: u32 = 1 << 2;
pub const SF: u32 = 1 << 3;
pub const OF: u32 = 1 << 4;

pub const CMS_RET_CPL_SHIFT: u32 = 2;
pub const CMS_GIE: u32 = 1 << 4;
pub const CMS_PE: u32 = 1 << 5;
pub const CMS_SAVED_GIE: u32 = 1 << 10;
pub const CMS_DBG_EN: u32 = 1 << 11;
pub const CMS_SIMD_EN: u32 = 1 << 12;

pub const TIMER_ENABLE: u32 = 1 << 0;
pub const TIMER_PERIODIC: u32 = 1 << 1;
pub const TIMER_IRQ_ENABLE: u32 = 1 << 2;
pub const TIMER_VECTOR_SHIFT: u32 = 8;
pub const TIMER_PENDING: u32 = 1 << 31;
pub const TIMER_WRITABLE_MASK: u32 = 0x0000_FF07;

pub const VFP_CSR_WRITABLE_MASK: u32 = 0xFB;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    pub handler: u32,
    pub attr: u32,
}

impl Gate {
    pub const fn enabled(self) -> bool {
        self.attr & 1 != 0
    }

    pub const fn dpl(self) -> u8 {
        ((self.attr >> 1) & 3) as u8
    }

    pub const fn target_cpl(self) -> u8 {
        ((self.attr >> 3) & 3) as u8
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineState {
    pub gpr: [u32; 32],
    pub eip: u32,
    pub eflags: u32,

    pub cpl: u8,
    pub ret_cpl: u8,
    pub gie: bool,
    pub pe: bool,
    pub saved_gie: bool,
    pub dbg_en: bool,
    pub simd_en: bool,

    pub trap_eip: u32,
    pub trap_cause: u32,
    pub pf_addr: u32,

    pub timer_count: u32,
    pub timer_compare: u32,
    pub timer_ctrl: u32,

    pub pt_base: u32,

    pub dbg_ctrl: u32,
    pub dbg_addr: [u32; 15],
    pub dbg_status: u32,

    pub gates: [Gate; 256],

    pub vfp_csr: u32,
    pub vmask: [u64; 4],
    pub vector_registers: [[u8; 64]; 32],
}

impl MachineState {
    pub fn new(entry: u32) -> Self {
        Self {
            gpr: [0; 32],
            eip: entry,
            eflags: 0,
            cpl: 0,
            ret_cpl: 0,
            gie: false,
            pe: false,
            saved_gie: false,
            dbg_en: false,
            simd_en: false,
            trap_eip: 0,
            trap_cause: 0,
            pf_addr: 0,
            timer_count: 0,
            timer_compare: 0,
            timer_ctrl: 0,
            pt_base: 0,
            dbg_ctrl: 0,
            dbg_addr: [0; 15],
            dbg_status: 0,
            gates: [Gate::default(); 256],
            vfp_csr: 0,
            vmask: [0; 4],
            vector_registers: [[0; 64]; 32],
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

    pub fn cms(&self) -> u32 {
        u32::from(self.cpl)
            | (u32::from(self.ret_cpl) << CMS_RET_CPL_SHIFT)
            | if self.gie { CMS_GIE } else { 0 }
            | if self.pe { CMS_PE } else { 0 }
            | if self.saved_gie { CMS_SAVED_GIE } else { 0 }
            | if self.dbg_en { CMS_DBG_EN } else { 0 }
            | if self.simd_en { CMS_SIMD_EN } else { 0 }
    }

    /// Apply the writable CMS fields. CPL is read-only and is retained.
    /// Returns whether the value of PE changed.
    pub fn write_cms(&mut self, value: u32) -> bool {
        let previous_pe = self.pe;
        self.ret_cpl = ((value >> CMS_RET_CPL_SHIFT) & 3) as u8;
        self.gie = value & CMS_GIE != 0;
        self.pe = value & CMS_PE != 0;
        self.saved_gie = value & CMS_SAVED_GIE != 0;
        self.dbg_en = value & CMS_DBG_EN != 0;
        self.simd_en = value & CMS_SIMD_EN != 0;
        previous_pe != self.pe
    }
}

impl Default for MachineState {
    fn default() -> Self {
        Self::new(0)
    }
}
