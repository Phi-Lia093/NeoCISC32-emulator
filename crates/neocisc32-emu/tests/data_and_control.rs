mod common;

use neocisc32_emu::{AccessKind, FatalReason, StepOutcome, PF, ZF};

use common::{assemble, emulator_from_source, run_until_stop};

#[test]
fn mov_preserves_upper_bytes_and_copies_between_memory_widths() {
    let mut emulator = emulator_from_source("MOV r1L,r2L");
    emulator.state_mut().set_gpr(1, 0x1234_56AB);
    emulator.state_mut().set_gpr(2, 0x1122_3344);
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x1122_33AB);
    assert_eq!(emulator.state().eflags, 0x1F);

    let mut emulator = emulator_from_source("MOV mem8 [200H],mem8 [201H]");
    emulator
        .memory_mut()
        .write(0x200, &[0xAB, 0xCD], AccessKind::Write)
        .unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(
        emulator.memory().read(0x200, 2, AccessKind::Read).unwrap(),
        vec![0xAB, 0xAB]
    );

    let mut emulator = emulator_from_source("MOV mem32 [200H],mem32 [204H]");
    emulator.memory_mut().write_u32(0x200, 0xDEAD_BEEF).unwrap();
    emulator.memory_mut().write_u32(0x204, 0x1111_1111).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(
        emulator.memory().read_u32(0x204, AccessKind::Read).unwrap(),
        0xDEAD_BEEF
    );
}

#[test]
fn eflags_move_masks_reserved_bits() {
    let source = "MOV r1,EFLAGS\nMOV EFLAGS,r2";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().set_gpr(1, 0xFFFF_FFFF);
    emulator.state_mut().eflags = 0;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eflags, 0x1F);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x1F);
}

#[test]
fn flag_mask_operations_only_touch_defined_mask_bits() {
    let source = "CLF imm8 15H\nSTF imm8 5H\nRVF imm8 3H";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eflags, 0x0A);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eflags, 0x0F);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eflags, 0x0C);

    let source = "CLF imm32 0FFFFFFFFH\nSTF imm32 0FFFFFFFFH\nRVF imm32 0FFFFFFE0H";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eflags, 0);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eflags, 0x1F);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eflags, 0x1F);
}

#[test]
fn movsx_and_movzx_extend_byte_sources_and_leave_flags_alone() {
    let mut emulator = emulator_from_source("MOVSX r1L,r2");
    emulator.state_mut().set_gpr(1, 0x80);
    emulator.state_mut().eflags = 0x15;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0xFFFF_FF80);
    assert_eq!(emulator.state().eflags, 0x15);

    let mut emulator = emulator_from_source("MOVZX r1L,r2");
    emulator.state_mut().set_gpr(1, 0xFF);
    emulator.state_mut().eflags = 0x15;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x0000_00FF);
    assert_eq!(emulator.state().eflags, 0x15);

    let mut emulator = emulator_from_source("MOVSX mem8 [200H],r2");
    emulator.memory_mut().write_u8(0x200, 0xFE).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0xFFFF_FFFE);

    let mut emulator = emulator_from_source("MOVZX imm8 0FFH,r2");
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0xFF);
}

#[test]
fn lea_computes_all_address_forms_without_a_data_access() {
    let mut emulator = emulator_from_source("LEA [r3+r4*4+10H],r5");
    emulator.state_mut().set_gpr(3, 0xFFFF_FF00);
    emulator.state_mut().set_gpr(4, 4);
    emulator.state_mut().eflags = 0x1B;
    let allocated_before = emulator.memory().allocated_page_count();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(5), 0xFFFF_FF20);
    assert_eq!(emulator.state().eflags, 0x1B);
    assert_eq!(emulator.memory().allocated_page_count(), allocated_before);

    let mut emulator = emulator_from_source("LEA [r4*8+4H],r5");
    emulator.state_mut().set_gpr(4, 3);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(5), 28);

    let source = "PRED E LEA [EIP+10H],r1";
    let length = assemble(source).len() as u32;
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().set_flag(ZF, true);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), length + 0x10);
    assert_eq!(emulator.state().eip, length);
}

#[test]
fn base_index_scale_and_eip_relative_memory_operands_work() {
    let mut emulator = emulator_from_source("MOV r5,mem32 [r3+r4*2+10H]");
    emulator.state_mut().set_gpr(3, 0x100);
    emulator.state_mut().set_gpr(4, 0x10);
    emulator.state_mut().set_gpr(5, 0xCAFE_BABE);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(
        emulator.memory().read_u32(0x130, AccessKind::Read).unwrap(),
        0xCAFE_BABE
    );

    let source = "MOV mem32 [EIP+10H],r1";
    let length = assemble(source).len() as u32;
    let mut emulator = emulator_from_source(source);
    emulator
        .memory_mut()
        .write_u32(length + 0x10, 0x1234_5678)
        .unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 0x1234_5678);

    let mut emulator = emulator_from_source("MOV mem32 [r2*4+8H],r1");
    emulator.state_mut().set_gpr(2, 3);
    emulator.memory_mut().write_u32(20, 0x0000_BEEF).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 0xBEEF);
}

#[test]
fn two_memory_sources_are_both_read_before_the_register_destination_is_written() {
    let mut emulator = emulator_from_source("ADD mem32 [200H],mem32 [204H],r1");
    emulator.memory_mut().write_u32(0x200, 10).unwrap();
    emulator.memory_mut().write_u32(0x204, 20).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 30);
    assert_eq!(emulator.state().eflags, PF);
}

#[test]
fn push_and_pop_follow_the_r2_stack_rules() {
    let mut emulator = emulator_from_source("PUSH r2");
    emulator.state_mut().set_gpr(2, 0x300);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x2FC);
    assert_eq!(
        emulator.memory().read_u32(0x2FC, AccessKind::Read).unwrap(),
        0x300
    );

    let mut emulator = emulator_from_source("PUSH imm8 0FFH");
    emulator.state_mut().set_gpr(2, 0x300);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x2FC);
    assert_eq!(
        emulator.memory().read_u32(0x2FC, AccessKind::Read).unwrap(),
        0xFFFF_FFFF
    );

    let mut emulator = emulator_from_source("PUSH mem32 [r2]");
    emulator.state_mut().set_gpr(2, 0x300);
    emulator.memory_mut().write_u32(0x300, 0xDEAD_BEEF).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x2FC);
    assert_eq!(
        emulator.memory().read_u32(0x2FC, AccessKind::Read).unwrap(),
        0xDEAD_BEEF
    );
    assert_eq!(
        emulator.memory().read_u32(0x300, AccessKind::Read).unwrap(),
        0xDEAD_BEEF
    );

    let mut emulator = emulator_from_source("POP r3");
    emulator.state_mut().set_gpr(2, 0x300);
    emulator.memory_mut().write_u32(0x300, 0x1234_5678).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(3), 0x1234_5678);
    assert_eq!(emulator.state().gpr(2), 0x304);

    let mut emulator = emulator_from_source("POP r2");
    emulator.state_mut().set_gpr(2, 0x300);
    emulator.memory_mut().write_u32(0x300, 0x100).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x100);

    let mut emulator = emulator_from_source("POP mem32 [r2]");
    emulator.state_mut().set_gpr(2, 0x300);
    emulator.memory_mut().write_u32(0x300, 0x1234_5678).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0x304);
    assert_eq!(
        emulator.memory().read_u32(0x304, AccessKind::Read).unwrap(),
        0x1234_5678
    );
    assert_eq!(
        emulator.memory().read_u32(0x300, AccessKind::Read).unwrap(),
        0x1234_5678
    );
}

#[test]
fn push_failure_leaves_the_stack_pointer_and_eip_unchanged() {
    let mut emulator = emulator_from_source("PUSH r1");
    emulator.state_mut().set_gpr(2, 2);
    emulator.state_mut().set_gpr(1, 0x1234_5678);
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Bus(neocisc32_emu::BusError {
            access: AccessKind::Write,
            address: 0xFFFF_FFFE,
            size: 4,
        }))
    );
    assert_eq!(emulator.state().gpr(2), 2);
    assert_eq!(emulator.state().eip, 0);
}

#[test]
fn call_and_ret_push_and_pop_the_next_eip() {
    let source = "\
        CALL helper
        MOV imm32 3H,r5
        MOV imm32 0H,r31
        MOV r31,mem32 [FFFFF00CH]
    helper:
        MOV imm32 9H,r4
        RET
    ";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().set_gpr(2, 0x300);
    let (emulator, outcome) = run_until_stop(emulator);
    assert_eq!(
        outcome,
        StepOutcome::Stopped(neocisc32_emu::StopReason::Shutdown { code: 0 })
    );
    assert_eq!(emulator.state().gpr(4), 9);
    assert_eq!(emulator.state().gpr(5), 3);
    assert_eq!(emulator.state().gpr(2), 0x300);
    let return_eip = assemble("CALL REL32 10H").len() as u32;
    assert_eq!(
        emulator.memory().read_u32(0x2FC, AccessKind::Read).unwrap(),
        return_eip
    );
}

#[test]
fn call_indirect_and_ret_imm32_forms_work() {
    let source = "\
        LEA [EIP+helper],r3
        MOV r3,mem32 [200H]
        CALL r3
        CALL mem32 [200H]
        MOV imm32 4H,r5
        MOV imm32 0H,r31
        MOV r31,mem32 [FFFFF00CH]
    helper:
        INC r4,r4
        RET imm32 8H
    ";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().set_gpr(2, 0x300);
    let (emulator, outcome) = run_until_stop(emulator);
    assert_eq!(
        outcome,
        StepOutcome::Stopped(neocisc32_emu::StopReason::Shutdown { code: 0 })
    );
    assert_eq!(emulator.state().gpr(4), 2);
    assert_eq!(emulator.state().gpr(5), 4);
    assert_eq!(emulator.state().gpr(2), 0x310);
}

#[test]
fn call_stack_failure_does_not_change_eip_or_rsp() {
    let mut emulator = emulator_from_source("CALL REL32 10H");
    emulator.state_mut().set_gpr(2, 2);
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Bus(neocisc32_emu::BusError {
            access: AccessKind::Write,
            address: 0xFFFF_FFFE,
            size: 4,
        }))
    );
    assert_eq!(emulator.state().gpr(2), 2);
    assert_eq!(emulator.state().eip, 0);
}

#[test]
fn conditional_jump_and_loop_use_predicate_flags_and_relative_targets() {
    let source = "\
        MOV imm32 0H,r1
    loop:
        INC r1,r1
        CMP r1,imm8 3H
        PRED NE JMP loop
        MOV imm32 7H,r2
        MOV imm32 0H,r31
        MOV r31,mem32 [FFFFF00CH]
    ";
    let emulator = emulator_from_source(source);
    let (emulator, outcome) = run_until_stop(emulator);
    assert_eq!(
        outcome,
        StepOutcome::Stopped(neocisc32_emu::StopReason::Shutdown { code: 0 })
    );
    assert_eq!(emulator.state().gpr(1), 3);
    assert_eq!(emulator.state().gpr(2), 7);
}

#[test]
fn false_predicates_skip_memory_access_division_and_keep_flags() {
    let source = "\
        CMP r1,r2
        PRED NE MOV mem32 [4000H],r3
        PRED NE DIV r1,r2,r4
    ";
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().set_gpr(1, 0);
    emulator.state_mut().set_gpr(2, 0);
    emulator.state_mut().set_gpr(3, 0x55AA_55AA);
    emulator.state_mut().set_gpr(4, 0xDEAD_BEEF);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(3), 0x55AA_55AA);
    assert_eq!(emulator.state().gpr(4), 0xDEAD_BEEF);
    assert_eq!(emulator.state().eflags, PF | ZF);
}
