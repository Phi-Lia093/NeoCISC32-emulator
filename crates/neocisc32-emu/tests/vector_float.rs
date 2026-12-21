mod common;
mod vector_common;

use neocisc32_emu::Gate;

use vector_common::{
    get_vector, raw_lanes, retired, set_vector, vector_emulator, VFP_IE, VFP_OE, VFP_PE, VFP_UE,
    VFP_ZE,
};

fn f32_lanes(bits: u32) -> [u8; 64] {
    raw_lanes(4, 16, u64::from(bits))
}

fn f64_lanes(bits: u64) -> [u8; 64] {
    raw_lanes(8, 8, bits)
}

#[test]
fn basic_float_arithmetic_matches_ieee_results_in_both_formats() {
    let formats = [
        (
            "F32",
            4usize,
            16usize,
            0x3FC0_0000u64,
            0x3F00_0000u64,
            0x4000_0000u64,
            0x3F80_0000u64,
            0x3F40_0000u64,
            0x4040_0000u64,
        ),
        (
            "F64",
            8,
            8,
            0x3FF8_0000_0000_0000,
            0x3FE0_0000_0000_0000,
            0x4000_0000_0000_0000,
            0x3FF0_0000_0000_0000,
            0x3FE8_0000_0000_0000,
            0x4008_0000_0000_0000,
        ),
    ];
    for (suffix, width, lanes, a, b, add, sub, mul, div) in formats {
        for (mnemonic, expected) in [
            ("VFADD", add),
            ("VFSUB", sub),
            ("VFMUL", mul),
            ("VFDIV", div),
        ] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1,v2,v3"));
            set_vector(&mut emulator, 1, raw_lanes(width, lanes, a));
            set_vector(&mut emulator, 2, raw_lanes(width, lanes, b));
            retired(&mut emulator);
            assert_eq!(
                get_vector(&emulator, 3),
                raw_lanes(width, lanes, expected),
                "{mnemonic}.{suffix}"
            );
            assert_eq!(emulator.state().vfp_csr, 0, "{mnemonic}.{suffix}");
        }
    }
}

#[test]
fn sqrt_minimum_maximum_and_sign_operations_follow_number_semantics() {
    for (suffix, width, lanes, four, two) in [
        ("F32", 4usize, 16usize, 0x4080_0000u64, 0x4000_0000u64),
        ("F64", 8, 8, 0x4010_0000_0000_0000, 0x4000_0000_0000_0000),
    ] {
        let mut emulator = vector_emulator(&format!("VFSQRT.{suffix} v1,v2"));
        set_vector(&mut emulator, 1, raw_lanes(width, lanes, four));
        retired(&mut emulator);
        assert_eq!(get_vector(&emulator, 2), raw_lanes(width, lanes, two));
        assert_eq!(emulator.state().vfp_csr, 0);
    }

    let qnan = 0x7FC0_0000u32;
    for (mnemonic, expected) in [("VFMIN", 2.0f32), ("VFMAX", 2.0f32)] {
        let mut emulator = vector_emulator(&format!("{mnemonic}.F32 v1,v2,v3"));
        set_vector(&mut emulator, 1, f32_lanes(qnan));
        set_vector(&mut emulator, 2, f32_lanes(expected.to_bits()));
        retired(&mut emulator);
        assert_eq!(get_vector(&emulator, 3), f32_lanes(expected.to_bits()));
        assert_eq!(emulator.state().vfp_csr, 0);
    }

    let mut emulator = vector_emulator("VFMIN.F32 v1,v2,v3");
    set_vector(&mut emulator, 1, f32_lanes(0x8000_0000));
    set_vector(&mut emulator, 2, f32_lanes(0));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 3), f32_lanes(0x8000_0000));
    let mut emulator = vector_emulator("VFMAX.F32 v1,v2,v3");
    set_vector(&mut emulator, 1, f32_lanes(0x8000_0000));
    set_vector(&mut emulator, 2, f32_lanes(0));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 3), f32_lanes(0));

    let negative_qnan = 0xFFC0_0001u32;
    let mut emulator = vector_emulator("VFABS.F32 v1,v2");
    set_vector(&mut emulator, 1, f32_lanes(negative_qnan));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 2), f32_lanes(0x7FC0_0001));
    assert_eq!(emulator.state().vfp_csr, 0);

    let mut emulator = vector_emulator("VFNEG.F32 v1,v2");
    set_vector(&mut emulator, 1, f32_lanes(0x7FC0_0001));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 2), f32_lanes(negative_qnan));
    assert_eq!(emulator.state().vfp_csr, 0);

    let mut emulator = vector_emulator("VFCOPYSIGN.F64 v1,v2,v3");
    set_vector(&mut emulator, 1, f64_lanes(0x4008_0000_0000_0000));
    set_vector(&mut emulator, 2, f64_lanes(0xBFF0_0000_0000_0000));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 3), f64_lanes(0xC008_0000_0000_0000));
    assert_eq!(emulator.state().vfp_csr, 0);
}

#[test]
fn direct_constants_load_exact_literals_for_every_constant() {
    let constants: [(&str, u32, u64); 9] = [
        ("VPI", 0x4049_0FDB, 0x4009_21FB_5444_2D18),
        ("VHALFPI", 0x3FC9_0FDB, 0x3FF9_21FB_5444_2D18),
        ("VQUARTERPI", 0x3F49_0FDB, 0x3FE9_21FB_5444_2D18),
        ("V2PI", 0x40C9_0FDB, 0x4019_21FB_5444_2D18),
        ("VLN2", 0x3F31_7218, 0x3FE6_2E42_FEFA_39EF),
        ("VLOG2E", 0x3FB8_AA3B, 0x3FF7_1547_652B_82FE),
        ("VLOG10E", 0x3EDE_5BD9, 0x3FDB_CB7B_1526_E50E),
        ("VSQRT2", 0x3FB5_04F3, 0x3FF6_A09E_667F_3BCD),
        ("VE", 0x402D_F854, 0x4005_BF0A_8B14_5769),
    ];
    for (mnemonic, f32_bits, f64_bits) in constants {
        for (suffix, expected) in [
            ("F32", raw_lanes(4, 16, f64_bits & 0xFFFF_FFFF)),
            ("F64", raw_lanes(8, 8, f64_bits)),
        ] {
            let mut emulator = vector_emulator(&format!("{mnemonic}.{suffix} v1"));
            emulator.state_mut().vfp_csr = 0xFF;
            retired(&mut emulator);
            let expected = if suffix == "F32" {
                raw_lanes(4, 16, u64::from(f32_bits))
            } else {
                expected
            };
            assert_eq!(get_vector(&emulator, 1), expected, "{mnemonic}.{suffix}");
            assert_eq!(emulator.state().vfp_csr, 0xFF, "{mnemonic}.{suffix}");
        }
    }
}

#[test]
fn fma_rounds_once_and_preserves_exact_cancellation_results() {
    let cases = [
        (
            "F32",
            4usize,
            16usize,
            0x3F80_0001u64,
            0x3F7F_FFFEu64,
            0xBF80_0000u64,
            0xA880_0000u64,
        ),
        (
            "F64",
            8,
            8,
            0x3FF0_0000_0000_0001,
            0x3FEF_FFFF_FFFF_FFFE,
            0xBFF0_0000_0000_0000,
            0xB970_0000_0000_0000,
        ),
    ];
    for (suffix, width, lanes, a, b, c, expected) in cases {
        let mut emulator = vector_emulator(&format!("VFFMA.{suffix} v1,v2,v3,v4"));
        set_vector(&mut emulator, 1, raw_lanes(width, lanes, a));
        set_vector(&mut emulator, 2, raw_lanes(width, lanes, b));
        set_vector(&mut emulator, 3, raw_lanes(width, lanes, c));
        retired(&mut emulator);
        assert_eq!(get_vector(&emulator, 4), raw_lanes(width, lanes, expected));
        assert_eq!(emulator.state().vfp_csr, 0);
    }
}

#[test]
fn rounding_modes_control_inexact_additions_and_set_pe() {
    for (suffix, width, lanes, one, tiny, expected_up) in [
        (
            "F32",
            4usize,
            16usize,
            0x3F80_0000u64,
            0x3380_0000u64,
            0x3F80_0001u64,
        ),
        (
            "F64",
            8,
            8,
            0x3FF0_0000_0000_0000,
            0x3CA0_0000_0000_0000,
            0x3FF0_0000_0000_0001,
        ),
    ] {
        for rounding in 0..=3u32 {
            let mut emulator = vector_emulator(&format!("VFADD.{suffix} v1,v2,v3"));
            emulator.state_mut().vfp_csr = rounding;
            set_vector(&mut emulator, 1, raw_lanes(width, lanes, one));
            set_vector(&mut emulator, 2, raw_lanes(width, lanes, tiny));
            retired(&mut emulator);
            let expected = if rounding == 2 { expected_up } else { one };
            assert_eq!(
                get_vector(&emulator, 3),
                raw_lanes(width, lanes, expected),
                "{suffix} rounding={rounding}"
            );
            assert_eq!(
                emulator.state().vfp_csr,
                rounding | VFP_PE,
                "{suffix} rounding={rounding}"
            );
        }
    }
}

#[test]
fn overflow_and_underflow_set_ieee_flags_and_use_mode_specific_results() {
    let max = 0x7F7F_FFFFu32;
    for (rounding, expected) in [(0u32, 0x7F80_0000u32), (1, max), (2, 0x7F80_0000), (3, max)] {
        let mut emulator = vector_emulator("VFMUL.F32 v1,v2,v3");
        emulator.state_mut().vfp_csr = rounding;
        set_vector(&mut emulator, 1, f32_lanes(max));
        set_vector(&mut emulator, 2, f32_lanes(0x4000_0000));
        retired(&mut emulator);
        assert_eq!(get_vector(&emulator, 3), f32_lanes(expected), "{rounding}");
        assert_eq!(
            emulator.state().vfp_csr,
            rounding | VFP_OE | VFP_PE,
            "{rounding}"
        );
    }

    for (rounding, expected) in [(2u32, 0xFF7F_FFFFu32), (3, 0xFF80_0000)] {
        let mut emulator = vector_emulator("VFMUL.F32 v1,v2,v3");
        emulator.state_mut().vfp_csr = rounding;
        set_vector(&mut emulator, 1, f32_lanes(max | 0x8000_0000));
        set_vector(&mut emulator, 2, f32_lanes(0x4000_0000));
        retired(&mut emulator);
        assert_eq!(get_vector(&emulator, 3), f32_lanes(expected), "{rounding}");
        assert_eq!(emulator.state().vfp_csr, rounding | VFP_OE | VFP_PE);
    }

    let mut emulator = vector_emulator("VFMUL.F32 v1,v2,v3");
    set_vector(&mut emulator, 1, f32_lanes(1));
    set_vector(&mut emulator, 2, f32_lanes(0x3F00_0000));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 3), f32_lanes(0));
    assert_eq!(emulator.state().vfp_csr, VFP_UE | VFP_PE);

    let mut emulator = vector_emulator("VFMUL.F32 v1,v2,v3");
    emulator.state_mut().vfp_csr = 2;
    set_vector(&mut emulator, 1, f32_lanes(1));
    set_vector(&mut emulator, 2, f32_lanes(0x3F00_0000));
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 3), f32_lanes(1));
    assert_eq!(emulator.state().vfp_csr, 2 | VFP_UE | VFP_PE);
}

#[test]
fn special_values_nan_canonicalization_divzero_and_invalid_operations() {
    let cases = [
        (
            "VFADD.F32 v1,v2,v3",
            0x7FC0_0001u32,
            0x3F80_0000,
            0x7FC0_0000,
            0u32,
        ),
        (
            "VFADD.F32 v1,v2,v3",
            0x7F80_0001,
            0x3F80_0000,
            0x7FC0_0000,
            VFP_IE,
        ),
        (
            "VFADD.F32 v1,v2,v3",
            0x7F80_0000,
            0xFF80_0000,
            0x7FC0_0000,
            VFP_IE,
        ),
        ("VFDIV.F32 v1,v2,v3", 0x3F80_0000, 0, 0x7F80_0000, VFP_ZE),
        ("VFDIV.F32 v1,v2,v3", 0, 0, 0x7FC0_0000, VFP_IE),
    ];
    for (source, a, b, expected, flags) in cases {
        let mut emulator = vector_emulator(source);
        set_vector(&mut emulator, 1, f32_lanes(a));
        set_vector(&mut emulator, 2, f32_lanes(b));
        retired(&mut emulator);
        assert_eq!(get_vector(&emulator, 3), f32_lanes(expected), "{source}");
        assert_eq!(emulator.state().vfp_csr, flags, "{source}");
    }
}

#[test]
fn fcmp_implements_all_predicates_and_signaling_nan_flags() {
    let expected = [false, true, true, true, false, false, false, true];
    for predicate in 0..8u8 {
        let mut emulator = vector_emulator(&format!("VFCMP.F32 imm8 {predicate},v1,v2,VMASK0"));
        set_vector(&mut emulator, 1, f32_lanes(1.0f32.to_bits()));
        set_vector(&mut emulator, 2, f32_lanes(2.0f32.to_bits()));
        emulator.state_mut().vmask[0] = u64::MAX;
        retired(&mut emulator);
        let bits = if expected[predicate as usize] {
            0xFFFFu64
        } else {
            0
        };
        assert_eq!(emulator.state().vmask[0], bits, "predicate {predicate}");
        assert_eq!(emulator.state().vfp_csr, 0);
    }
    for (a, b, pred, expected_bits, flags) in [
        (0x7FC0_0000, 0x3F80_0000, 0u8, 0u64, 0u32),
        (0x7FC0_0000, 0x3F80_0000, 1, 0xFFFF, 0),
        (0x7FC0_0000, 0x3F80_0000, 6, 0xFFFF, 0),
        (0x7FC0_0000, 0x3F80_0000, 7, 0, 0),
        (0x7F80_0001, 0x3F80_0000, 6, 0xFFFF, VFP_IE),
        (0x8000_0000, 0, 0, 0xFFFF, 0),
        (0x8000_0000, 0, 2, 0, 0),
    ] {
        let mut emulator = vector_emulator(&format!("VFCMP.F32 imm8 {pred},v1,v2,VMASK0"));
        set_vector(&mut emulator, 1, f32_lanes(a));
        set_vector(&mut emulator, 2, f32_lanes(b));
        emulator.state_mut().vmask[0] = u64::MAX;
        retired(&mut emulator);
        assert_eq!(emulator.state().vmask[0], expected_bits, "predicate {pred}");
        assert_eq!(emulator.state().vfp_csr, flags, "predicate {pred}");
    }
}

#[test]
fn vcvt_integer_widening_and_narrowing_selects_the_requested_group() {
    let mut emulator = vector_emulator("VCVT.I8 imm8 05H,v1,v2");
    let mut source = [0u8; 64];
    for (index, value) in [(-1i32) as u8, 0x7F, 0x80, 2].into_iter().enumerate() {
        source[index] = value;
    }
    set_vector(&mut emulator, 1, source);
    set_vector(&mut emulator, 2, [0xAA; 64]);
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 4), 0xFFFF_FFFF);
    assert_eq!(vector_common::vector_lane(&output, 1, 4), 0x7F);
    assert_eq!(vector_common::vector_lane(&output, 2, 4), 0xFFFF_FF80);
    assert_eq!(vector_common::vector_lane(&output, 3, 4), 2);
    assert_eq!(vector_common::vector_lane(&output, 4, 4), 0);
    assert_eq!(vector_common::vector_lane(&output, 15, 4), 0);
    assert_eq!(emulator.state().vfp_csr, 0);

    let mut emulator = vector_emulator("VCVT.U8 imm8 05H,v1,v2");
    let mut source = [0u8; 64];
    source[0] = 0xFF;
    source[1] = 0x80;
    set_vector(&mut emulator, 1, source);
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 4), 0xFF);
    assert_eq!(vector_common::vector_lane(&output, 1, 4), 0x80);

    let mut emulator = vector_emulator("VCVT.I32 imm8 01H,v1,v2");
    set_vector(&mut emulator, 1, raw_lanes(4, 16, 0x1234_5678));
    set_vector(&mut emulator, 2, [0xAA; 64]);
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 1), 0x78);
    assert_eq!(vector_common::vector_lane(&output, 15, 1), 0x78);
    assert_eq!(vector_common::vector_lane(&output, 16, 1), 0);

    let mut emulator = vector_emulator("VCVT.I32 imm8 11H,v1,v2");
    set_vector(&mut emulator, 1, raw_lanes(4, 16, 0x1234_5678));
    set_vector(&mut emulator, 2, [0xAA; 64]);
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 1), 0);
    assert_eq!(vector_common::vector_lane(&output, 16, 1), 0x78);
    assert_eq!(vector_common::vector_lane(&output, 31, 1), 0x78);
    assert_eq!(vector_common::vector_lane(&output, 32, 1), 0);
    assert_eq!(emulator.state().vfp_csr, 0);
}

#[test]
fn vcvt_integer_float_conversions_round_and_report_ieee_flags() {
    let mut emulator = vector_emulator("VCVT.I8 imm8 09H,v1,v2");
    let mut source = [0u8; 64];
    source[0] = 0xFE;
    source[1] = 0x7F;
    set_vector(&mut emulator, 1, source);
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 4), 0xC000_0000);
    assert_eq!(vector_common::vector_lane(&output, 1, 4), 0x42FE_0000);

    let mut emulator = vector_emulator("VCVT.F32 imm8 01H,v1,v2");
    let mut source = [0u8; 64];
    let values = [1.5f32, -1.5, f32::NAN, f32::INFINITY, 127.9, 128.0];
    for (index, value) in values.iter().enumerate() {
        source[index * 4..index * 4 + 4].copy_from_slice(&value.to_bits().to_le_bytes());
    }
    set_vector(&mut emulator, 1, source);
    emulator.state_mut().vfp_csr = 1;
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 1), 1);
    assert_eq!(vector_common::vector_lane(&output, 1, 1), 0xFF);
    assert_eq!(vector_common::vector_lane(&output, 2, 1), 0);
    assert_eq!(vector_common::vector_lane(&output, 3, 1), 0);
    assert_eq!(vector_common::vector_lane(&output, 4, 1), 127);
    assert_eq!(vector_common::vector_lane(&output, 5, 1), 0);
    assert_eq!(vector_common::vector_lane(&output, 16, 1), 0);
    assert_eq!(emulator.state().vfp_csr, 1 | VFP_IE | VFP_PE);
}

#[test]
fn vcvt_float_float_uses_destination_group_and_updates_flags() {
    let mut emulator = vector_emulator("VCVT.F64 imm8 09H,v1,v2");
    let mut source = [0u8; 64];
    source[0..8].copy_from_slice(&1.5f64.to_bits().to_le_bytes());
    source[8..16].copy_from_slice(&0.1f64.to_bits().to_le_bytes());
    set_vector(&mut emulator, 1, source);
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 4), 0x3FC0_0000);
    assert_eq!(
        vector_common::vector_lane(&output, 1, 4),
        (0.1f32).to_bits() as u64
    );
    assert_eq!(vector_common::vector_lane(&output, 8, 4), 0);
    assert_eq!(emulator.state().vfp_csr, VFP_PE);

    let mut emulator = vector_emulator("VCVT.F64 imm8 19H,v1,v2");
    let mut source = [0u8; 64];
    source[0..8].copy_from_slice(&1.5f64.to_bits().to_le_bytes());
    set_vector(&mut emulator, 1, source);
    retired(&mut emulator);
    let output = get_vector(&emulator, 2);
    assert_eq!(vector_common::vector_lane(&output, 0, 4), 0);
    assert_eq!(vector_common::vector_lane(&output, 8, 4), 0x3FC0_0000);
    assert_eq!(vector_common::vector_lane(&output, 15, 4), 0);
}

#[test]
fn vector_float_flags_are_sticky_across_instructions() {
    let mut emulator = vector_emulator(
        "\
        VFDIV.F32 v1,v2,v3
        VFADD.F32 v1,v2,v3
        ",
    );
    set_vector(&mut emulator, 1, f32_lanes(0));
    set_vector(&mut emulator, 2, f32_lanes(0));
    retired(&mut emulator);
    assert_eq!(emulator.state().vfp_csr, VFP_IE);
    set_vector(&mut emulator, 1, f32_lanes(0x3F80_0000));
    set_vector(&mut emulator, 2, f32_lanes(0x4000_0000));
    retired(&mut emulator);
    assert_eq!(emulator.state().vfp_csr, VFP_IE);
}

#[test]
fn vld_fault_does_not_update_flags_or_destination() {
    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x4000);
    emulator.state_mut().simd_en = true;
    emulator.state_mut().vfp_csr = 0x23;
    emulator.state_mut().gates[2] = Gate {
        handler: 0x400,
        attr: 1,
    };
    let outcome = emulator.step();
    assert!(
        matches!(outcome, neocisc32_emu::StepOutcome::Fatal(_)),
        "out-of-RAM block should be a fatal bus error, got {outcome:?}"
    );
    assert_eq!(emulator.state().vfp_csr, 0x23);
    assert_eq!(get_vector(&emulator, 1), [0; 64]);
}
