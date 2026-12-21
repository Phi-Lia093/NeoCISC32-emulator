mod common;

use neocisc32_emu::{FatalReason, Gate, StepOutcome, TrapInfo, ZF};

use common::{assemble, emulator_from_source};

fn gate(handler: u32, attr: u32) -> Gate {
    Gate { handler, attr }
}

fn expect_trap(outcome: StepOutcome, vector: u8, error_code: u32, instruction: u32) -> TrapInfo {
    match outcome {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, vector);
            assert_eq!(info.error_code, error_code);
            assert_eq!(info.instruction_address, instruction);
            info
        }
        other => panic!("expected trap {vector}, got {other:?}"),
    }
}

#[test]
fn cms_read_write_masks_reserved_bits_and_retains_cpl() {
    let source = "\
        MOV imm32 0FFFFFFDFH,r1
        STCR r1,20H
        LDCR 20H,r2
    ";
    let mut emulator = emulator_from_source(source);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().cpl, 0);
    assert_eq!(emulator.state().cms(), 0x1C1C);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x1C1C);
}

#[test]
fn cpuid_is_readable_by_users_but_kernel_registers_are_not() {
    let mut emulator = emulator_from_source("LDCR 1H,r1");
    emulator.state_mut().cpl = 3;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 0);

    let mut emulator = emulator_from_source("LDCR 20H,r1");
    emulator.state_mut().cpl = 3;
    emulator.state_mut().gates[2] = gate(0x200, 1);
    let info = expect_trap(emulator.step(), 2, 0, 0);
    assert_eq!(info.return_eip, 0);
    assert_eq!(emulator.state().eip, 0x200);
    assert_eq!(emulator.state().cpl, 0);
    assert_eq!(emulator.state().ret_cpl, 3);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 2);
    assert_eq!(emulator.state().gpr(1), 0);

    let mut emulator = emulator_from_source("LDCR 21H,r1");
    emulator.state_mut().cpl = 3;
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Architectural {
            vector: 2,
            error_code: 0,
            instruction_address: 0,
        })
    );
}

#[test]
fn debug_control_registers_are_accessible_from_user_mode() {
    let source = "\
        MOV imm32 0FFFFFFFFH,r2
        STCR r2,28H
        LDCR 28H,r1
        STCR r2,29H
        LDCR 29H,r3
    ";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().cpl = 3;
    for _ in 0..5 {
        assert_eq!(emulator.step(), StepOutcome::Retired);
    }
    assert_eq!(emulator.state().dbg_ctrl, 0xFFFF);
    assert_eq!(emulator.state().gpr(1), 0xFFFF);
    assert_eq!(emulator.state().dbg_addr[0], 0xFFFF_FFFF);
    assert_eq!(emulator.state().gpr(3), 0xFFFF_FFFF);
}

#[test]
fn register_control_indexes_are_checked_with_predicate_suppression() {
    let mut emulator = emulator_from_source("LDCR r1,r2");
    emulator.state_mut().set_gpr(1, 0x42);
    emulator.state_mut().set_gpr(2, 0xAAAA_AAAA);
    emulator.state_mut().gates[1] = gate(0x300, 1);
    let info = expect_trap(emulator.step(), 1, 0, 0);
    assert_eq!(info.return_eip, 0);
    assert_eq!(emulator.state().eip, 0x300);
    assert_eq!(emulator.state().gpr(2), 0xAAAA_AAAA);

    let source = "PRED NE LDCR r1,r2";
    let length = assemble(source).len() as u32;
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().eflags = ZF;
    emulator.state_mut().set_gpr(1, 0x42);
    emulator.state_mut().set_gpr(2, 0xAAAA_AAAA);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, length);
    assert_eq!(emulator.state().gpr(2), 0xAAAA_AAAA);
}

#[test]
fn vector_control_access_raises_vc_while_simd_is_disabled() {
    let mut emulator = emulator_from_source("LDCR 39H,r1");
    emulator.state_mut().gates[6] = gate(0x400, 1);
    let info = expect_trap(emulator.step(), 6, 0, 0);
    assert_eq!(info.return_eip, 0);
    assert_eq!(emulator.state().eip, 0x400);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 6);
    assert_eq!(emulator.state().gpr(1), 0);

    let mut emulator = emulator_from_source("STCR r1,3AH");
    emulator.state_mut().set_gpr(1, 0xFFFF_FFFF);
    emulator.state_mut().gates[6] = gate(0x400, 1);
    expect_trap(emulator.step(), 6, 0, 0);
    assert_eq!(emulator.state().vmask[0], 0);
}

#[test]
fn vector_control_access_works_when_simd_is_enabled() {
    let source = "\
        MOV imm32 0FFFFFFFFH,r1
        STCR r1,39H
        LDCR 39H,r2
        STCR r1,3AH
        STCR r1,3BH
        LDCR 3AH,r3
        LDCR 3BH,r4
    ";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().simd_en = true;
    for _ in 0..7 {
        assert_eq!(emulator.step(), StepOutcome::Retired);
    }
    assert_eq!(emulator.state().vfp_csr, 0xFB);
    assert_eq!(emulator.state().gpr(2), 0xFB);
    assert_eq!(emulator.state().vmask[0], u64::MAX);
    assert_eq!(emulator.state().gpr(3), 0xFFFF_FFFF);
    assert_eq!(emulator.state().gpr(4), 0xFFFF_FFFF);
}

#[test]
fn read_only_control_registers_reject_writes_through_gp_delivery() {
    for (source, register) in [
        ("STCR r1,22H", "trap_cause"),
        ("STCR r1,23H", "pf_addr"),
        ("STCR r1,38H", "dbg_status"),
    ] {
        let mut emulator = emulator_from_source(source);
        emulator.state_mut().gates[2] = gate(0x200, 1);
        emulator.state_mut().set_gpr(1, 0xDEAD_BEEF);
        emulator.state_mut().trap_cause = 0x1234;
        emulator.state_mut().pf_addr = 0x5678;
        emulator.state_mut().dbg_status = 0x55;
        let info = expect_trap(emulator.step(), 2, 0, 0);
        assert_eq!(info.return_eip, 0);
        assert_eq!(emulator.state().eip, 0x200, "{register}");
        assert_eq!(emulator.state().trap_cause, 2);
        assert_eq!(emulator.state().pf_addr, 0x5678);
    }
}

#[test]
fn timer_control_write_validates_irq_vector_and_leaves_register_unchanged() {
    let mut emulator = emulator_from_source("STCR r1,26H");
    emulator.state_mut().gates[2] = gate(0x200, 1);
    emulator.state_mut().set_gpr(1, 0x0000_0F07);
    emulator.state_mut().timer_ctrl = 1;
    expect_trap(emulator.step(), 2, 0, 0);
    assert_eq!(emulator.state().timer_ctrl, 1);

    let source = "\
        MOV imm32 0FFFFFFFFH,r1
        STCR r1,26H
        LDCR 26H,r2
    ";
    let mut emulator = emulator_from_source(source);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().timer_ctrl, 0x0000_FF07);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x0000_FF07);
}

#[test]
fn int_enters_gate_without_stack_frame_and_saves_trap_context() {
    let mut emulator = emulator_from_source("INT 80H");
    emulator.state_mut().cpl = 3;
    emulator.state_mut().gie = true;
    emulator.state_mut().set_gpr(2, 0x300);
    emulator.state_mut().set_gpr(7, 0x1234_5678);
    emulator.state_mut().gates[0x80] = gate(0x300, 1 | (3 << 1));
    emulator.memory_mut().write_u32(0x2FC, 0xAAAA_5555).unwrap();
    let info = expect_trap(emulator.step(), 0x80, 0, 0);
    assert_eq!(info.return_eip, 3);
    assert_eq!(info.instruction_address, 0);
    assert_eq!(emulator.state().trap_eip, 3);
    assert_eq!(emulator.state().trap_cause, 0x80);
    assert_eq!(emulator.state().eip, 0x300);
    assert_eq!(emulator.state().cpl, 0);
    assert_eq!(emulator.state().ret_cpl, 3);
    assert!(emulator.state().saved_gie);
    assert!(!emulator.state().gie);
    assert_eq!(emulator.state().gpr(2), 0x300);
    assert_eq!(emulator.state().gpr(7), 0x1234_5678);
    assert_eq!(
        emulator
            .memory()
            .read_u32(0x2FC, neocisc32_emu::AccessKind::Read)
            .unwrap(),
        0xAAAA_5555
    );
    assert_eq!(emulator.instructions_retired(), 0);

    emulator
        .memory_mut()
        .write(0x300, &assemble("IRET"), neocisc32_emu::AccessKind::Write)
        .unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, 3);
    assert_eq!(emulator.state().cpl, 3);
    assert!(emulator.state().gie);
    assert_eq!(emulator.state().gpr(2), 0x300);
}

#[test]
fn int6_always_raises_gp_and_never_enters_gate6() {
    let mut emulator = emulator_from_source("INT 6");
    emulator.state_mut().gates[2] = gate(0x200, 1);
    emulator.state_mut().gates[6] = gate(0x400, 1);
    let info = expect_trap(emulator.step(), 2, 0, 0);
    assert_eq!(info.return_eip, 0);
    assert_eq!(emulator.state().eip, 0x200);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 2);
}

#[test]
fn software_int_uses_dpl_and_target_privilege_checks() {
    let mut emulator = emulator_from_source("INT 80H");
    emulator.state_mut().cpl = 3;
    emulator.state_mut().gates[2] = gate(0x200, 1);
    emulator.state_mut().gates[0x80] = gate(0x300, 1);
    let info = expect_trap(emulator.step(), 2, 0, 0);
    assert_eq!(info.return_eip, 0);
    assert_eq!(emulator.state().eip, 0x200);
    assert_eq!(emulator.state().trap_cause, 2);

    let mut emulator = emulator_from_source("INT 80H");
    emulator.state_mut().cpl = 1;
    emulator.state_mut().gates[2] = gate(0x200, 1);
    emulator.state_mut().gates[0x80] = gate(0x300, 1 | (1 << 1) | (2 << 3));
    expect_trap(emulator.step(), 2, 0, 0);
}

#[test]
fn bp_uses_software_gate_rules_and_clears_debug_status() {
    let mut emulator = emulator_from_source("BP");
    emulator.state_mut().cpl = 3;
    emulator.state_mut().gie = true;
    emulator.state_mut().dbg_status = 0xAAAA;
    emulator.state_mut().gates[5] = gate(0x500, 1 | (3 << 1));
    let info = expect_trap(emulator.step(), 5, 0, 0);
    assert_eq!(info.return_eip, 1);
    assert_eq!(emulator.state().trap_eip, 1);
    assert_eq!(emulator.state().trap_cause, 5);
    assert_eq!(emulator.state().eip, 0x500);
    assert_eq!(emulator.state().dbg_status, 0);
    assert_eq!(emulator.state().ret_cpl, 3);
    assert!(emulator.state().saved_gie);
    assert!(!emulator.state().gie);

    let mut emulator = emulator_from_source("BP");
    emulator.state_mut().gates[2] = gate(0x200, 1);
    emulator.state_mut().dbg_status = 0x55;
    expect_trap(emulator.step(), 2, 0, 0);
    assert_eq!(emulator.state().dbg_status, 0x55);
}

#[test]
fn iret_restores_saved_privilege_and_rejects_privilege_increase() {
    let mut emulator = emulator_from_source("IRET");
    emulator.state_mut().ret_cpl = 3;
    emulator.state_mut().trap_eip = 0x1234;
    emulator.state_mut().saved_gie = true;
    emulator.state_mut().set_gpr(2, 0x300);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, 0x1234);
    assert_eq!(emulator.state().cpl, 3);
    assert!(emulator.state().gie);
    assert_eq!(emulator.state().gpr(2), 0x300);

    let mut emulator = emulator_from_source("IRET");
    emulator.state_mut().cpl = 1;
    emulator.state_mut().ret_cpl = 0;
    emulator.state_mut().trap_eip = 0x1234;
    emulator.state_mut().gates[2] = gate(0x200, 1);
    expect_trap(emulator.step(), 2, 0, 0);
    assert_eq!(emulator.state().eip, 0x200);
    assert_eq!(emulator.state().trap_eip, 0);
}

#[test]
fn false_predicates_suppress_bp_and_int_gate_checks() {
    let source = "PRED E BP";
    let length = assemble(source).len() as u32;
    let mut emulator = emulator_from_source(source);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, length);

    let source = "PRED E INT 80H";
    let length = assemble(source).len() as u32;
    let mut emulator = emulator_from_source(source);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, length);
}

#[test]
fn last_assigned_gate_index_is_readable() {
    // 0x10200 is outside the assigned gate range. The assembler rejects it,
    // so the negative case is covered by the codec tests; this verifies that
    // an assigned boundary gate is reachable through the encoder.
    let source = "LDCR 101FFH,r1";
    let mut emulator = emulator_from_source(source);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 0);
}
