mod common;

use neocisc32_emu::{AccessKind, FatalReason, StepOutcome, CF, PF, SF, ZF};

use common::emulator_from_source;

#[test]
fn register_cmpxchg_success_and_failure_follow_the_operation() {
    let mut emulator = emulator_from_source("CMPXCHG r1,r2,r3");
    emulator.state_mut().set_gpr(1, 5);
    emulator.state_mut().set_gpr(2, 9);
    emulator.state_mut().set_gpr(3, 5);
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 5);
    assert_eq!(emulator.state().gpr(2), 9);
    assert_eq!(emulator.state().gpr(3), 9);
    assert_eq!(emulator.state().eflags, PF | ZF);

    let mut emulator = emulator_from_source("CMPXCHG r1,r2,r3");
    emulator.state_mut().set_gpr(1, 5);
    emulator.state_mut().set_gpr(2, 9);
    emulator.state_mut().set_gpr(3, 7);
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 7);
    assert_eq!(emulator.state().gpr(2), 9);
    assert_eq!(emulator.state().gpr(3), 7);
    assert_eq!(emulator.state().eflags, CF | SF);
}

#[test]
fn memory_cmpxchg_reads_new_source_before_the_locked_destination() {
    let mut emulator = emulator_from_source("CMPXCHG r1,mem32 [204H],mem32 [200H]");
    emulator.state_mut().set_gpr(1, 5);
    emulator.memory_mut().write_u32(0x200, 5).unwrap();
    emulator.memory_mut().write_u32(0x204, 9).unwrap();
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 5);
    assert_eq!(
        emulator.memory().read_u32(0x200, AccessKind::Read).unwrap(),
        9
    );
    assert_eq!(emulator.state().eflags, PF | ZF);

    let mut emulator = emulator_from_source("CMPXCHG r1,mem32 [204H],mem32 [200H]");
    emulator.state_mut().set_gpr(1, 5);
    emulator.memory_mut().write_u32(0x200, 7).unwrap();
    emulator.memory_mut().write_u32(0x204, 9).unwrap();
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 7);
    assert_eq!(
        emulator.memory().read_u32(0x200, AccessKind::Read).unwrap(),
        7
    );
    assert_eq!(emulator.state().eflags, CF | SF);
}

#[test]
fn misaligned_memory_destination_is_gp_before_new_source_memory_read() {
    let mut emulator = emulator_from_source("CMPXCHG r1,mem32 [4000H],mem32 [201H]");
    emulator.state_mut().set_gpr(1, 5);
    emulator.state_mut().eflags = 0x1B;
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Architectural {
            vector: 2,
            error_code: 0,
            instruction_address: 0,
        })
    );
    assert_eq!(emulator.state().gpr(1), 5);
    assert_eq!(emulator.state().eflags, 0x1B);
    assert_eq!(emulator.state().eip, 0);
    assert_eq!(emulator.instructions_retired(), 0);
}

#[test]
fn aliased_register_operands_are_read_before_exchange_results_are_written() {
    let mut emulator = emulator_from_source("CMPXCHG r1,r1,r3");
    emulator.state_mut().set_gpr(1, 5);
    emulator.state_mut().set_gpr(3, 7);
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 7);
    assert_eq!(emulator.state().gpr(3), 7);
    assert_eq!(emulator.state().eflags, CF | SF);

    let mut emulator = emulator_from_source("CMPXCHG r1,r2,r1");
    emulator.state_mut().set_gpr(1, 5);
    emulator.state_mut().set_gpr(2, 9);
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 9);
    assert_eq!(emulator.state().gpr(2), 9);
    assert_eq!(emulator.state().eflags, PF | ZF);
}
