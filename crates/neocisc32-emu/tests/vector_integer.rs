mod common;
mod vector_common;

use neocisc32_emu::{Gate, StepOutcome};

use vector_common::{
    get_vector, raw_lanes, retired, set_vector, vector_emulator, vector_lane, vector_lanes,
};

const INT_TYPES: [(&str, usize, bool); 8] = [
    ("I8", 1, true),
    ("U8", 1, false),
    ("I16", 2, true),
    ("U16", 2, false),
    ("I32", 4, true),
    ("U32", 4, false),
    ("I64", 8, true),
    ("U64", 8, false),
];

fn mask(width: usize) -> u64 {
    if width == 8 {
        u64::MAX
    } else {
        (1u64 << (width * 8)) - 1
    }
}

fn signed_min(width: usize) -> u64 {
    1u64 << (width * 8 - 1)
}

fn signed_max(width: usize) -> u64 {
    signed_min(width) - 1
}

#[test]
fn integer_add_and_subtract_wrap_for_all_integer_types() {
    for (suffix, width, _) in INT_TYPES {
        let full = mask(width);
        let mut emulator = vector_emulator(&format!("VADD.{suffix} v1,v2,v3"));
        set_vector(&mut emulator, 1, vector_lanes(width, &[full, 5]));
        set_vector(&mut emulator, 2, vector_lanes(width, &[1, 2]));
        retired(&mut emulator);
        let output = get_vector(&emulator, 3);
        assert_eq!(vector_lane(&output, 0, width), 0, "{suffix}");
        assert_eq!(vector_lane(&output, 1, width), 7, "{suffix}");

        let mut emulator = vector_emulator(&format!("VSUB.{suffix} v1,v2,v3"));
        set_vector(&mut emulator, 1, vector_lanes(width, &[0, 5]));
        set_vector(&mut emulator, 2, vector_lanes(width, &[1, 2]));
        retired(&mut emulator);
        let output = get_vector(&emulator, 3);
        assert_eq!(vector_lane(&output, 0, width), full, "{suffix}");
        assert_eq!(vector_lane(&output, 1, width), 3, "{suffix}");
    }
}

#[test]
fn integer_bitwise_operations_cover_byte_and_dword_lanes() {
    for (suffix, width, _) in INT_TYPES {
        for (mnemonic, expected) in [
            ("VAND", 0x05u64),
            ("VOR", mask(width)),
            ("VXOR", mask(width) ^ 0x05),
        ] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1,v2,v3"));
            set_vector(&mut emulator, 1, raw_lanes(width, 64 / width, mask(width)));
            set_vector(&mut emulator, 2, raw_lanes(width, 64 / width, 0x05));
            retired(&mut emulator);
            let output = get_vector(&emulator, 3);
            assert_eq!(
                vector_lane(&output, 0, width),
                expected,
                "{mnemonic}.{suffix}"
            );
            assert_eq!(
                vector_lane(&output, 64 / width - 1, width),
                expected,
                "{mnemonic}.{suffix}"
            );
        }
        let mut emulator = vector_emulator(&format!("VNOT.{suffix} v1,v2"));
        set_vector(&mut emulator, 1, raw_lanes(width, 64 / width, 0x0F));
        retired(&mut emulator);
        let output = get_vector(&emulator, 2);
        assert_eq!(vector_lane(&output, 0, width), mask(width) ^ 0x0F);
        assert_eq!(
            vector_lane(&output, 64 / width - 1, width),
            mask(width) ^ 0x0F
        );
    }
}

#[test]
fn saturating_integer_operations_clamp_signed_and_unsigned_ranges() {
    for (suffix, width, signed) in INT_TYPES {
        let full = mask(width);
        let mut emulator = vector_emulator(&format!("VADDSAT.{suffix} v1,v2,v3"));
        let a = if signed {
            vector_lanes(width, &[signed_max(width), signed_min(width)])
        } else {
            vector_lanes(width, &[full, 0])
        };
        let b = if signed {
            vector_lanes(width, &[1, full])
        } else {
            vector_lanes(width, &[1, 1])
        };
        set_vector(&mut emulator, 1, a);
        set_vector(&mut emulator, 2, b);
        retired(&mut emulator);
        let output = get_vector(&emulator, 3);
        let expected0 = if signed { signed_max(width) } else { full };
        let expected1 = if signed { signed_min(width) } else { 1 };
        assert_eq!(vector_lane(&output, 0, width), expected0, "{suffix}");
        assert_eq!(vector_lane(&output, 1, width), expected1, "{suffix}");

        let mut emulator = vector_emulator(&format!("VSUBSAT.{suffix} v1,v2,v3"));
        let (a, b, expected0, expected1) = if signed {
            (
                vector_lanes(width, &[signed_min(width), 0]),
                vector_lanes(width, &[1, 0]),
                signed_min(width),
                0u64,
            )
        } else {
            (
                vector_lanes(width, &[0, 5]),
                vector_lanes(width, &[1, 10]),
                0u64,
                0u64,
            )
        };
        set_vector(&mut emulator, 1, a);
        set_vector(&mut emulator, 2, b);
        retired(&mut emulator);
        let output = get_vector(&emulator, 3);
        assert_eq!(vector_lane(&output, 0, width), expected0, "{suffix}");
        assert_eq!(vector_lane(&output, 1, width), expected1, "{suffix}");
    }
}

#[test]
fn integer_negate_absolute_minimum_and_maximum_respect_signedness() {
    for (suffix, width, signed) in INT_TYPES {
        let full = mask(width);
        let mut emulator = vector_emulator(&format!("VNEG.{suffix} v1,v2"));
        set_vector(
            &mut emulator,
            1,
            vector_lanes(width, &[1, signed_min(width)]),
        );
        retired(&mut emulator);
        let output = get_vector(&emulator, 2);
        assert_eq!(vector_lane(&output, 0, width), full, "{suffix}");
        assert_eq!(
            vector_lane(&output, 1, width),
            signed_min(width),
            "{suffix}"
        );

        let mut emulator = vector_emulator(&format!("VMIN.{suffix} v1,v2,v3"));
        set_vector(&mut emulator, 1, vector_lanes(width, &[full, 1]));
        set_vector(&mut emulator, 2, vector_lanes(width, &[1, full]));
        retired(&mut emulator);
        let min_output = get_vector(&emulator, 3);
        let mut emulator = vector_emulator(&format!("VMAX.{suffix} v1,v2,v3"));
        set_vector(&mut emulator, 1, vector_lanes(width, &[full, 1]));
        set_vector(&mut emulator, 2, vector_lanes(width, &[1, full]));
        retired(&mut emulator);
        let max_output = get_vector(&emulator, 3);
        let (minimum, maximum) = if signed { (full, 1) } else { (1, full) };
        assert_eq!(vector_lane(&min_output, 0, width), minimum, "{suffix}");
        assert_eq!(vector_lane(&max_output, 0, width), maximum, "{suffix}");

        if signed {
            let mut emulator = vector_emulator(&format!("VABS.{suffix} v1,v2"));
            set_vector(
                &mut emulator,
                1,
                vector_lanes(width, &[signed_min(width), full, 5]),
            );
            retired(&mut emulator);
            let output = get_vector(&emulator, 2);
            assert_eq!(vector_lane(&output, 0, width), signed_min(width));
            assert_eq!(vector_lane(&output, 1, width), 1);
            assert_eq!(vector_lane(&output, 2, width), 5);
        }
    }
}

#[test]
fn integer_comparisons_clear_upper_mask_bits_and_use_signedness() {
    for (suffix, width, signed) in INT_TYPES {
        let full = mask(width);
        let left = vector_lanes(width, &[full, 0, 1]);
        let right = vector_lanes(width, &[1, 0, full]);
        let expected_bits = if signed {
            (1u64, 3u64, 4u64, 6u64)
        } else {
            (4u64, 6u64, 1u64, 3u64)
        };
        for (mnemonic, expected) in [
            ("VLT", expected_bits.0),
            ("VLE", expected_bits.1),
            ("VGT", expected_bits.2),
            ("VGE", expected_bits.3),
        ] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1,v2,VMASK0"));
            set_vector(&mut emulator, 1, left);
            set_vector(&mut emulator, 2, right);
            emulator.state_mut().vmask[0] = u64::MAX;
            retired(&mut emulator);
            let mask = emulator.state().vmask[0];
            assert_eq!(mask & 0b111, expected, "{mnemonic}.{suffix}");
            let lanes = 64 / width;
            let upper = if lanes == 64 { 0 } else { mask >> lanes };
            assert_eq!(upper, 0, "{mnemonic}.{suffix}");
        }
        for (mnemonic, expected) in [("VEQ", 0b010u64), ("VNE", 0b101u64)] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1,v2,VMASK1"));
            set_vector(&mut emulator, 1, left);
            set_vector(&mut emulator, 2, right);
            emulator.state_mut().vmask[1] = u64::MAX;
            retired(&mut emulator);
            let mask = emulator.state().vmask[1];
            assert_eq!(mask & 0b111, expected, "{mnemonic}.{suffix}");
            let lanes = 64 / width;
            let upper = if lanes == 64 { 0 } else { mask >> lanes };
            assert_eq!(upper, 0, "{mnemonic}.{suffix}");
        }
    }
}

#[test]
fn shifts_rotates_and_arithmetic_shift_use_low_count_bits() {
    for (suffix, width, signed) in INT_TYPES {
        let bits = width * 8;
        let full = mask(width);
        let count = (bits + 1) as u64;

        for (mnemonic, value, expected) in [
            ("VSHL", 1u64, 2u64),
            ("VSHR", 2u64, 1u64),
            ("VROTL", 1u64, 2u64),
            ("VROTR", 2u64, 1u64),
        ] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1,imm8 {count},v2"));
            set_vector(&mut emulator, 1, raw_lanes(width, 64 / width, value));
            retired(&mut emulator);
            let output = get_vector(&emulator, 2);
            assert_eq!(
                vector_lane(&output, 0, width),
                expected,
                "{mnemonic}.{suffix}"
            );
            assert_eq!(
                vector_lane(&output, 64 / width - 1, width),
                expected,
                "{mnemonic}.{suffix}"
            );
        }

        if signed {
            let mut emulator = vector_emulator(&format!("VSAR.{suffix} v1,imm8 1,v2"));
            set_vector(&mut emulator, 1, vector_lanes(width, &[signed_min(width)]));
            retired(&mut emulator);
            let output = get_vector(&emulator, 2);
            assert_eq!(
                vector_lane(&output, 0, width),
                (3u64 << (bits - 2)) & full,
                "VSAR.{suffix}"
            );
        }
    }

    let mut emulator = vector_emulator("VSHL.I32 v1,v2,v3");
    set_vector(&mut emulator, 1, raw_lanes(4, 16, 1));
    set_vector(&mut emulator, 2, vector_lanes(4, &[0, 1, 32, 33, 31]));
    retired(&mut emulator);
    let output = get_vector(&emulator, 3);
    for (index, expected) in [1u64, 2, 1, 2, 0x8000_0000].into_iter().enumerate() {
        assert_eq!(vector_lane(&output, index, 4), expected);
    }
}

#[test]
fn multiply_low_and_high_halves_match_signed_and_unsigned_products() {
    for (suffix, width, signed) in INT_TYPES {
        let bits = width * 8;
        let full = mask(width);
        let (left, right) = if signed {
            ((full - 1), 3u64)
        } else {
            (full, 2u64)
        };
        let product = if signed {
            (-2i128 * 3i128) as u128
        } else {
            u128::from(full) * 2
        };
        for (mnemonic, expected) in [
            ("VMULLO", product as u64 & full),
            ("VMULHI", (product >> bits) as u64 & full),
        ] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1,v2,v3"));
            set_vector(&mut emulator, 1, raw_lanes(width, 64 / width, left));
            set_vector(&mut emulator, 2, raw_lanes(width, 64 / width, right));
            retired(&mut emulator);
            let output = get_vector(&emulator, 3);
            assert_eq!(
                vector_lane(&output, 0, width),
                expected,
                "{mnemonic}.{suffix}"
            );
            assert_eq!(
                vector_lane(&output, 64 / width - 1, width),
                expected,
                "{mnemonic}.{suffix}"
            );
        }
    }
}

#[test]
fn integer_division_and_remainder_work_for_positive_values() {
    for (suffix, width, _) in INT_TYPES {
        for (mnemonic, expected) in [("VDIVQ", 3u64), ("VDIVR", 1u64)] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1,v2,v3"));
            set_vector(&mut emulator, 1, raw_lanes(width, 64 / width, 7));
            set_vector(&mut emulator, 2, raw_lanes(width, 64 / width, 2));
            retired(&mut emulator);
            let output = get_vector(&emulator, 3);
            assert_eq!(
                vector_lane(&output, 0, width),
                expected,
                "{mnemonic}.{suffix}"
            );
            assert_eq!(
                vector_lane(&output, 64 / width - 1, width),
                expected,
                "{mnemonic}.{suffix}"
            );
        }
    }
    let mut emulator = vector_emulator("VDIVQ.I32 v1,v2,v3");
    set_vector(&mut emulator, 1, raw_lanes(4, 16, (-7i32) as u32 as u64));
    set_vector(&mut emulator, 2, raw_lanes(4, 16, 2));
    retired(&mut emulator);
    assert_eq!(
        vector_lane(&get_vector(&emulator, 3), 0, 4),
        (-3i32) as u32 as u64
    );
    let mut emulator = vector_emulator("VDIVR.I32 v1,v2,v3");
    set_vector(&mut emulator, 1, raw_lanes(4, 16, (-7i32) as u32 as u64));
    set_vector(&mut emulator, 2, raw_lanes(4, 16, 2));
    retired(&mut emulator);
    assert_eq!(
        vector_lane(&get_vector(&emulator, 3), 0, 4),
        (-1i32) as u32 as u64
    );
}

#[test]
fn vector_divide_faults_report_lowest_lane_and_preserve_destination_and_flags() {
    let mut emulator = vector_emulator("VDIVQ.I32 v1,v2,v3");
    set_vector(&mut emulator, 1, vector_lanes(4, &[7, 5, 0x8000_0000]));
    set_vector(&mut emulator, 2, vector_lanes(4, &[2, 0, 2]));
    set_vector(&mut emulator, 3, [0xAA; 64]);
    emulator.state_mut().gates[0] = Gate {
        handler: 0x300,
        attr: 1,
    };
    emulator.state_mut().eflags = 0x1B;
    emulator.state_mut().vfp_csr = 0x55;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 0);
            assert_eq!(info.error_code, 0x0080_0004);
        }
        other => panic!("expected vector #DE, got {other:?}"),
    }
    assert_eq!(emulator.state().eip, 0x300);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 0x0080_0004 << 8);
    assert_eq!(get_vector(&emulator, 3), [0xAA; 64]);
    assert_eq!(emulator.state().eflags, 0x1B);
    assert_eq!(emulator.state().vfp_csr, 0x55);

    let mut emulator = vector_emulator("VDIVQ.I32 v1,v2,v3");
    set_vector(&mut emulator, 1, vector_lanes(4, &[0x8000_0000, 7]));
    set_vector(&mut emulator, 2, vector_lanes(4, &[0xFFFF_FFFF, 2]));
    set_vector(&mut emulator, 3, [0xBB; 64]);
    emulator.state_mut().gates[0] = Gate {
        handler: 0x300,
        attr: 1,
    };
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.error_code, 0x0080_0001);
        }
        other => panic!("expected signed quotient overflow, got {other:?}"),
    }
    assert_eq!(emulator.state().trap_cause, 0x0080_0001 << 8);
    assert_eq!(get_vector(&emulator, 3), [0xBB; 64]);

    let mut emulator = vector_emulator("VDIVR.I32 v1,v2,v3");
    set_vector(&mut emulator, 1, raw_lanes(4, 16, 0x8000_0000));
    set_vector(&mut emulator, 2, raw_lanes(4, 16, 0xFFFF_FFFF));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 3), [0; 64]);
}
