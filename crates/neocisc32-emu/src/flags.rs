//! Explicit flag calculations for the integer execution unit.

use neocisc32_isa::Condition;

use crate::state::{MachineState, CF, OF, PF, SF, ZF};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagSet {
    pub cf: bool,
    pub pf: bool,
    pub zf: bool,
    pub sf: bool,
    pub of: bool,
}

impl FlagSet {
    pub fn all_false() -> Self {
        Self {
            cf: false,
            pf: false,
            zf: false,
            sf: false,
            of: false,
        }
    }

    pub fn write(self, state: &mut MachineState) {
        state.set_oflags(self.cf, self.pf, self.zf, self.sf, self.of);
    }

    /// Write PF/ZF/SF/OF while retaining the previous CF (INC/DEC).
    pub fn write_except_cf(self, state: &mut MachineState) {
        let old_cf = state.flag(CF);
        self.write(state);
        state.set_flag(CF, old_cf);
    }
}

pub fn width_mask(width: u8) -> u32 {
    if width == 8 {
        0xFF
    } else {
        u32::MAX
    }
}

pub fn sign_bit(width: u8) -> u32 {
    1u32 << (width - 1)
}

pub fn signed_value(value: u32, width: u8) -> i64 {
    if width == 8 {
        (value as u8 as i8) as i64
    } else {
        (value as i32) as i64
    }
}

pub fn parity_even(value: u32) -> bool {
    (value as u8).count_ones() % 2 == 0
}

fn signed_range(width: u8) -> (i64, i64) {
    let half = 1i64 << (width - 1);
    (-half, half - 1)
}

pub fn add_flags(a: u32, b: u32, carry_in: bool, width: u8) -> (u32, FlagSet) {
    let mask = width_mask(width);
    let a = a & mask;
    let b = b & mask;
    let carry = u32::from(carry_in);
    let full = a as u64 + b as u64 + carry as u64;
    let result = (full as u32) & mask;
    let signed_sum = signed_value(a, width) + signed_value(b, width) + carry as i64;
    let (minimum, maximum) = signed_range(width);
    let flags = FlagSet {
        cf: full > mask as u64,
        pf: parity_even(result),
        zf: result == 0,
        sf: result & sign_bit(width) != 0,
        of: signed_sum < minimum || signed_sum > maximum,
    };
    (result, flags)
}

pub fn sub_flags(a: u32, b: u32, borrow_in: bool, width: u8) -> (u32, FlagSet) {
    let mask = width_mask(width);
    let a = a & mask;
    let b = b & mask;
    let borrow = u32::from(borrow_in);
    let result = a.wrapping_sub(b).wrapping_sub(borrow) & mask;
    let signed_difference = signed_value(a, width) - signed_value(b, width) - borrow as i64;
    let (minimum, maximum) = signed_range(width);
    let flags = FlagSet {
        cf: (a as u64) < b as u64 + borrow as u64,
        pf: parity_even(result),
        zf: result == 0,
        sf: result & sign_bit(width) != 0,
        of: signed_difference < minimum || signed_difference > maximum,
    };
    (result, flags)
}

pub fn logical_flags(result: u32, width: u8) -> FlagSet {
    let result = result & width_mask(width);
    FlagSet {
        cf: false,
        pf: parity_even(result),
        zf: result == 0,
        sf: result & sign_bit(width) != 0,
        of: false,
    }
}

pub fn result_flags(result: u32, width: u8, cf: bool, of: bool) -> FlagSet {
    let result = result & width_mask(width);
    FlagSet {
        cf,
        pf: parity_even(result),
        zf: result == 0,
        sf: result & sign_bit(width) != 0,
        of,
    }
}

pub fn condition_holds(condition: Condition, state: &MachineState) -> bool {
    let cf = state.flag(CF);
    let pf = state.flag(PF);
    let zf = state.flag(ZF);
    let sf = state.flag(SF);
    let of = state.flag(OF);
    match condition {
        Condition::O => of,
        Condition::No => !of,
        Condition::B => cf,
        Condition::Ae => !cf,
        Condition::E => zf,
        Condition::Ne => !zf,
        Condition::Be => cf || zf,
        Condition::A => !cf && !zf,
        Condition::S => sf,
        Condition::Ns => !sf,
        Condition::P => pf,
        Condition::Np => !pf,
        Condition::L => sf != of,
        Condition::Ge => sf == of,
        Condition::Le => zf || sf != of,
        Condition::G => !zf && sf == of,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addition_flag_examples() {
        let (result, flags) = add_flags(0x7F, 1, false, 8);
        assert_eq!(result, 0x80);
        assert!(!flags.cf);
        assert!(flags.of);
        assert!(flags.sf);
        assert!(!flags.zf);

        let (result, flags) = add_flags(0xFF, 1, false, 8);
        assert_eq!(result, 0);
        assert!(flags.cf);
        assert!(flags.zf);
        assert!(flags.pf);
        assert!(!flags.of);
    }

    #[test]
    fn subtraction_and_carry_flags() {
        let (result, flags) = sub_flags(0x80, 1, false, 8);
        assert_eq!(result, 0x7F);
        assert!(flags.of);
        assert!(!flags.cf);
        let (result, flags) = sub_flags(0, 1, false, 8);
        assert_eq!(result, 0xFF);
        assert!(flags.cf);
        assert!(!flags.of);
        let (result, flags) = sub_flags(0, 0, true, 8);
        assert_eq!(result, 0xFF);
        assert!(flags.cf);
        assert!(!flags.of);
    }

    #[test]
    fn every_condition_matches_its_flag_definition() {
        let mut state = MachineState::default();
        for bits in 0u32..32 {
            state.eflags = bits;
            let cf = bits & CF != 0;
            let pf = bits & PF != 0;
            let zf = bits & ZF != 0;
            let sf = bits & SF != 0;
            let of = bits & OF != 0;
            let expected = [
                of,
                !of,
                cf,
                !cf,
                zf,
                !zf,
                cf || zf,
                !cf && !zf,
                sf,
                !sf,
                pf,
                !pf,
                sf != of,
                sf == of,
                zf || sf != of,
                !zf && sf == of,
            ];
            for (index, condition) in Condition::ALL.into_iter().enumerate() {
                assert_eq!(
                    condition_holds(condition, &state),
                    expected[index],
                    "{condition:?} with flags {bits:05b}"
                );
            }
        }
    }
}
