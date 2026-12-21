mod common;

use neocisc32_emu::{AccessKind, FatalReason, StepOutcome, CF, OF, PF, SF, ZF};

use common::emulator_from_source;

fn retired(emulator: &mut neocisc32_emu::Emulator<Vec<u8>>) {
    assert_eq!(emulator.step(), StepOutcome::Retired);
}

#[test]
fn add_adc_sub_sbb_set_all_flags_for_dword_and_byte() {
    let mut emulator = emulator_from_source("ADD r1,r2,r3");
    emulator.state_mut().set_gpr(1, u32::MAX);
    emulator.state_mut().set_gpr(2, 1);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0);
    assert_eq!(emulator.state().eflags, CF | PF | ZF);

    let mut emulator = emulator_from_source("ADD r1L,r2L,r3L");
    emulator.state_mut().set_gpr(1, 0x7F);
    emulator.state_mut().set_gpr(2, 1);
    emulator.state_mut().set_gpr(3, 0x1122_3344);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0x1122_3380);
    assert_eq!(emulator.state().eflags, SF | OF);

    let mut emulator = emulator_from_source("ADC r1,r2,r3");
    emulator.state_mut().set_gpr(1, u32::MAX);
    emulator.state_mut().set_gpr(2, 0);
    emulator
        .state_mut()
        .set_oflags(true, true, true, true, true);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0);
    assert_eq!(emulator.state().eflags, CF | PF | ZF);

    let mut emulator = emulator_from_source("SUB r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0);
    emulator.state_mut().set_gpr(2, 1);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), u32::MAX);
    assert_eq!(emulator.state().eflags, CF | PF | SF);

    let mut emulator = emulator_from_source("SUB r1L,r2L,r3L");
    emulator.state_mut().set_gpr(1, 0x80);
    emulator.state_mut().set_gpr(2, 1);
    emulator.state_mut().set_gpr(3, 0xAABB_CCDD);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0xAABB_CC7F);
    assert_eq!(emulator.state().eflags, OF);

    let mut emulator = emulator_from_source("SBB r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0);
    emulator.state_mut().set_gpr(2, 0);
    emulator
        .state_mut()
        .set_oflags(true, true, false, true, true);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), u32::MAX);
    assert_eq!(emulator.state().eflags, CF | SF | PF);
}

#[test]
fn and_or_xor_clear_carry_and_overflow_and_use_result_flags() {
    let cases = [
        ("AND r1,r2,r3", 0xF0F0_F0F0, 0x0FF0_0FF0, 0x00F0_00F0, PF),
        (
            "OR r1,r2,r3",
            0x8000_0000,
            0x8000_0000,
            0x8000_0000,
            PF | SF,
        ),
        ("XOR r1,r2,r3", 0xFFFF_FFFF, 0xFFFF_FFFF, 0, PF | ZF),
    ];
    for (source, left, right, expected, flags) in cases {
        let mut emulator = emulator_from_source(source);
        emulator.state_mut().set_gpr(1, left);
        emulator.state_mut().set_gpr(2, right);
        emulator.state_mut().eflags = 0x1F;
        retired(&mut emulator);
        assert_eq!(emulator.state().gpr(3), expected, "{source}");
        assert_eq!(emulator.state().eflags, flags, "{source}");
    }

    let mut emulator = emulator_from_source("XOR r1L,r2L,r3L");
    emulator.state_mut().set_gpr(1, 0xFF);
    emulator.state_mut().set_gpr(2, 0xFF);
    emulator.state_mut().set_gpr(3, 0x1234_5678);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0x1234_5600);
    assert_eq!(emulator.state().eflags, PF | ZF);
}

#[test]
fn cmp_and_test_only_write_flags() {
    let mut emulator = emulator_from_source("CMP r1,r2");
    emulator.state_mut().set_gpr(1, 0x8000_0000);
    emulator.state_mut().set_gpr(2, 1);
    emulator.state_mut().eflags = 0;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(1), 0x8000_0000);
    assert_eq!(emulator.state().gpr(2), 1);
    assert_eq!(emulator.state().eflags, PF | OF);

    let mut emulator = emulator_from_source("TEST r1,r2");
    emulator.state_mut().set_gpr(1, 0x8000_0000);
    emulator.state_mut().set_gpr(2, 0x8000_0000);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().eflags, PF | SF);

    let mut emulator = emulator_from_source("TEST r1L,r2L");
    emulator.state_mut().set_gpr(1, 0x80);
    emulator.state_mut().set_gpr(2, 0x80);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().eflags, SF);
}

#[test]
fn inc_dec_preserve_carry_while_neg_updates_all_flags() {
    let mut emulator = emulator_from_source("INC r1L,r2L");
    emulator.state_mut().set_gpr(1, 0x7F);
    emulator.state_mut().set_gpr(2, 0xAA00_00AA);
    emulator
        .state_mut()
        .set_oflags(true, false, true, false, false);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0xAA00_0080);
    assert_eq!(emulator.state().eflags, CF | SF | OF);

    let mut emulator = emulator_from_source("DEC r1L,r2L");
    emulator.state_mut().set_gpr(1, 0x80);
    emulator.state_mut().set_gpr(2, 0xBB00_00BB);
    emulator
        .state_mut()
        .set_oflags(true, true, true, true, false);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0xBB00_007F);
    assert_eq!(emulator.state().eflags, CF | OF);

    let mut emulator = emulator_from_source("NEG r1,r2");
    emulator.state_mut().set_gpr(1, 0x8000_0000);
    emulator.state_mut().eflags = 0;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0x8000_0000);
    assert_eq!(emulator.state().eflags, CF | PF | SF | OF);
}

#[test]
fn not_and_bswap_leave_flags_unchanged() {
    let mut emulator = emulator_from_source("NOT r1L,r2L");
    emulator.state_mut().set_gpr(1, 0);
    emulator.state_mut().set_gpr(2, 0x1234_5600);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0x1234_56FF);
    assert_eq!(emulator.state().eflags, 0x1F);

    let mut emulator = emulator_from_source("BSWAP r1,r2");
    emulator.state_mut().set_gpr(1, 0x1122_3344);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0x4433_2211);
    assert_eq!(emulator.state().eflags, 0x1F);
}

#[test]
fn bit_scan_only_changes_zf_and_does_not_write_for_zero() {
    let mut emulator = emulator_from_source("BSF r1,r2");
    emulator.state_mut().set_gpr(1, 0x8000_0004);
    emulator.state_mut().set_gpr(2, 0xAAAA_AAAA);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 2);
    assert_eq!(emulator.state().eflags, 0x1B);

    let mut emulator = emulator_from_source("BSR r1,r2");
    emulator.state_mut().set_gpr(1, 0x8000_0004);
    emulator.state_mut().set_gpr(2, 0xAAAA_AAAA);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 31);
    assert_eq!(emulator.state().eflags, 0x1B);

    let mut emulator = emulator_from_source("BSF r1,mem32 [200H]");
    emulator.state_mut().set_gpr(1, 0);
    emulator.state_mut().eflags = 0x15;
    emulator.memory_mut().write_u32(0x200, 0xDEAD_BEEF).unwrap();
    retired(&mut emulator);
    assert_eq!(
        emulator.memory().read_u32(0x200, AccessKind::Read).unwrap(),
        0xDEAD_BEEF
    );
    assert_eq!(emulator.state().eflags, 0x15 | ZF);
}

#[test]
fn multiply_families_set_results_and_flags() {
    let mut emulator = emulator_from_source("MUL r1,r2,r3");
    emulator.state_mut().set_gpr(1, u32::MAX);
    emulator.state_mut().set_gpr(2, u32::MAX);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 1);
    assert_eq!(emulator.state().eflags, CF | OF);

    let mut emulator = emulator_from_source("MULH r1,r2,r3");
    emulator.state_mut().set_gpr(1, u32::MAX);
    emulator.state_mut().set_gpr(2, u32::MAX);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), u32::MAX - 1);
    assert_eq!(emulator.state().eflags, SF);

    let mut emulator = emulator_from_source("IMUL r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0xFFFF_FFFE);
    emulator.state_mut().set_gpr(2, 3);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0xFFFF_FFFA);
    assert_eq!(emulator.state().eflags, PF | SF);

    let mut emulator = emulator_from_source("IMUL r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0x8000_0000);
    emulator.state_mut().set_gpr(2, 2);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0);
    assert_eq!(emulator.state().eflags, CF | PF | ZF | OF);

    let mut emulator = emulator_from_source("IMULH r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0xFFFF_FFFE);
    emulator.state_mut().set_gpr(2, 3);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), u32::MAX);
    assert_eq!(emulator.state().eflags, PF | SF);

    let mut emulator = emulator_from_source("IMULH r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0x8000_0000);
    emulator.state_mut().set_gpr(2, 0x8000_0000);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0x4000_0000);
    assert_eq!(emulator.state().eflags, PF);
}

#[test]
fn unsigned_and_signed_division_and_remainders() {
    let cases = [
        ("DIV r1,r2,r3", 100, 7, 14u32),
        ("REM r1,r2,r3", 100, 7, 2u32),
        ("IDIV r1,r2,r3", (-7i32) as u32, 2, (-3i32) as u32),
        ("IREM r1,r2,r3", (-7i32) as u32, 2, (-1i32) as u32),
    ];
    for (source, left, right, expected) in cases {
        let mut emulator = emulator_from_source(source);
        emulator.state_mut().set_gpr(1, left);
        emulator.state_mut().set_gpr(2, right);
        emulator.state_mut().set_gpr(3, 0xAAAA_AAAA);
        emulator.state_mut().eflags = 0x1F;
        retired(&mut emulator);
        assert_eq!(emulator.state().gpr(3), expected, "{source}");
        assert_eq!(emulator.state().eflags, 0, "{source}");
    }

    let mut emulator = emulator_from_source("IREM r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0x8000_0000);
    emulator.state_mut().set_gpr(2, u32::MAX);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0);
    assert_eq!(emulator.state().eflags, 0);
}

#[test]
fn division_errors_are_precise_and_leave_destination_flags_and_eip_unchanged() {
    let cases = [
        ("DIV r1,r2,r3", 100, 0),
        ("REM r1,r2,r3", 100, 0),
        ("IDIV r1,r2,r3", 7, 0),
        ("IREM r1,r2,r3", 7, 0),
        ("IDIV r1,r2,r3", 0x8000_0000, u32::MAX),
    ];
    for (source, left, right) in cases {
        let mut emulator = emulator_from_source(source);
        emulator.state_mut().set_gpr(1, left);
        emulator.state_mut().set_gpr(2, right);
        emulator.state_mut().set_gpr(3, 0xDEAD_BEEF);
        emulator.state_mut().eflags = 0x1B;
        assert_eq!(
            emulator.step(),
            StepOutcome::Fatal(FatalReason::Architectural {
                vector: 0,
                error_code: 0,
                instruction_address: 0,
            })
        );
        assert_eq!(emulator.state().gpr(3), 0xDEAD_BEEF);
        assert_eq!(emulator.state().eflags, 0x1B);
        assert_eq!(emulator.state().eip, 0);
        assert_eq!(emulator.instructions_retired(), 0);
    }
}

#[test]
fn bit_test_and_modify_flags_and_results() {
    let mut emulator = emulator_from_source("BT r1,r2");
    emulator.state_mut().set_gpr(1, 0x8000_0004);
    emulator.state_mut().set_gpr(2, 34);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().eflags, CF | ZF);

    let mut emulator = emulator_from_source("BT r1,r2");
    emulator.state_mut().set_gpr(1, 0x8000_0004);
    emulator.state_mut().set_gpr(2, 0x21);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().eflags, ZF);

    let mut emulator = emulator_from_source("BTS r1,r2,r3");
    emulator.state_mut().set_gpr(1, 0);
    emulator.state_mut().set_gpr(2, 33);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 2);
    assert_eq!(emulator.state().eflags, ZF);

    let mut emulator = emulator_from_source("BTR r1,r2,r3");
    emulator.state_mut().set_gpr(1, u32::MAX);
    emulator.state_mut().set_gpr(2, 7);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 0xFFFF_FF7F);
    assert_eq!(emulator.state().eflags, CF | ZF);

    let mut emulator = emulator_from_source("BTC r1,r2,r3");
    emulator.state_mut().set_gpr(1, 7);
    emulator.state_mut().set_gpr(2, 1);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 5);
    assert_eq!(emulator.state().eflags, CF | ZF);

    let mut emulator = emulator_from_source("BTR r1,r2,mem32 [200H]");
    emulator.state_mut().set_gpr(1, 0x8000_0000);
    emulator.state_mut().set_gpr(2, 31);
    emulator.state_mut().eflags = 0x04;
    emulator.memory_mut().write_u32(0x200, 0x8000_0000).unwrap();
    retired(&mut emulator);
    assert_eq!(
        emulator.memory().read_u32(0x200, AccessKind::Read).unwrap(),
        0
    );
    assert_eq!(emulator.state().eflags, CF | ZF);
}

#[test]
fn shifts_set_carry_overflow_and_result_flags() {
    let cases = [
        ("SHL r1L,1,r2L", 0x81, 0x02, CF | OF),
        ("SHR r1,1,r2", 0x8000_0001, 0x4000_0000, CF | PF | OF),
        ("SAR r1,1,r2", 0x8000_0001, 0xC000_0000, CF | PF | SF),
        ("SAR r1L,2,r2L", 0x7F, 0x1F, CF),
    ];
    for (source, value, expected, flags) in cases {
        let mut emulator = emulator_from_source(source);
        emulator.state_mut().set_gpr(1, value);
        emulator.state_mut().eflags = 0x1F;
        retired(&mut emulator);
        assert_eq!(emulator.state().gpr(2), expected, "{source}");
        assert_eq!(emulator.state().eflags, flags, "{source}");
    }
}

#[test]
fn rotate_flags_and_count_masking() {
    let mut emulator = emulator_from_source("ROL r1L,1,r2L");
    emulator.state_mut().set_gpr(1, 0x81);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0x03);
    assert_eq!(emulator.state().eflags, 0x1F);

    let mut emulator = emulator_from_source("ROL r1L,2,r2L");
    emulator.state_mut().set_gpr(1, 0x81);
    emulator.state_mut().set_gpr(2, 0xAAAA_AAFF);
    emulator.state_mut().eflags = PF | ZF | SF;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0xAAAA_AA06);
    assert_eq!(emulator.state().eflags, PF | ZF | SF);

    let mut emulator = emulator_from_source("ROL r1L,imm8 8,r2L");
    emulator.state_mut().set_gpr(1, 0x81);
    emulator.state_mut().eflags = PF | ZF | SF;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0x81);
    assert_eq!(emulator.state().eflags, CF | PF | ZF | SF);

    let mut emulator = emulator_from_source("ROR r1L,1,r2L");
    emulator.state_mut().set_gpr(1, 0x01);
    emulator.state_mut().eflags = PF | ZF | SF;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0x80);
    assert_eq!(emulator.state().eflags, CF | PF | ZF | SF | OF);

    let mut emulator = emulator_from_source("ROR r1L,1,r2L");
    emulator.state_mut().set_gpr(1, 0x80);
    emulator.state_mut().eflags = PF | ZF | SF;
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(2), 0x40);
    assert_eq!(emulator.state().eflags, PF | ZF | SF | OF);

    let mut emulator = emulator_from_source("SHL r1,r2,r3");
    emulator.state_mut().set_gpr(1, 1);
    emulator.state_mut().set_gpr(2, 33);
    retired(&mut emulator);
    assert_eq!(emulator.state().gpr(3), 2);
    assert_eq!(emulator.state().eflags, 0);
}

#[test]
fn zero_masked_shift_count_does_not_write_destination_or_flags() {
    let mut emulator = emulator_from_source("SHL mem32 [200H],r2,mem32 [200H]");
    emulator.memory_mut().write_u32(0x200, 0x8000_0000).unwrap();
    emulator.state_mut().set_gpr(2, 32);
    emulator.state_mut().eflags = 0x1F;
    retired(&mut emulator);
    assert_eq!(
        emulator.memory().read_u32(0x200, AccessKind::Read).unwrap(),
        0x8000_0000
    );
    assert_eq!(emulator.state().eflags, 0x1F);
}
