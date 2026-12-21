mod common;
mod vector_common;

use neocisc32_emu::{AccessKind, FatalReason, Gate, StepOutcome};

use common::{assemble, emulator_from_source};

fn user_debug(source: &str) -> neocisc32_emu::Emulator<Vec<u8>> {
    let mut emulator = emulator_from_source(source);
    emulator.state_mut().cpl = 3;
    emulator.state_mut().dbg_en = true;
    emulator.state_mut().gates[5] = Gate {
        handler: 0x600,
        attr: 1,
    };
    emulator
}

#[test]
fn execute_breakpoint_is_checked_before_predicate_and_does_not_retire() {
    let source = "PRED E NOP";
    let mut emulator = user_debug(source);
    emulator.state_mut().dbg_addr[10] = 0;
    emulator.state_mut().dbg_ctrl = 1 << 1;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.error_code, 0);
            assert_eq!(info.instruction_address, 0);
            assert_eq!(info.return_eip, 0);
        }
        other => panic!("expected #DB, got {other:?}"),
    }
    assert_eq!(emulator.state().eip, 0x600);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 5);
    assert_eq!(emulator.state().dbg_status, 1 << 1);
    assert_eq!(emulator.state().cpl, 0);
    assert_eq!(emulator.state().ret_cpl, 3);
    assert_eq!(emulator.instructions_retired(), 0);

    let mut emulator = user_debug(source);
    emulator.state_mut().dbg_addr[10] = 0;
    emulator.state_mut().dbg_ctrl = 1 << 1;
    emulator.state_mut().gates[5].attr = 0;
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Architectural {
            vector: 5,
            error_code: 0,
            instruction_address: 0,
        })
    );
    assert_eq!(emulator.state().dbg_status, 1 << 1);
}

#[test]
fn data_read_breakpoint_is_a_post_instruction_trap() {
    let mut emulator = user_debug("MOV mem32 [200H],r1");
    let length = assemble("MOV mem32 [200H],r1").len() as u32;
    emulator.state_mut().dbg_addr[0] = 0x201;
    emulator.state_mut().dbg_ctrl = 1 << 11;
    emulator.memory_mut().write_u32(0x200, 0x1234_5678).unwrap();
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.error_code, 0);
            assert_eq!(info.instruction_address, 0);
            assert_eq!(info.return_eip, length);
        }
        other => panic!("expected #DB, got {other:?}"),
    }
    assert_eq!(emulator.state().eip, 0x600);
    assert_eq!(emulator.state().trap_eip, length);
    assert_eq!(emulator.state().dbg_status, 1 << 11);
    assert_eq!(emulator.state().gpr(1), 0x1234_5678);
    assert_eq!(emulator.instructions_retired(), 1);
}

#[test]
fn write_breakpoint_matches_implicit_stack_writes() {
    let mut emulator = user_debug("PUSH r1");
    emulator.state_mut().set_gpr(2, 0x300);
    emulator.state_mut().set_gpr(1, 0x1234_5678);
    emulator.state_mut().dbg_addr[5] = 0x2FC;
    emulator.state_mut().dbg_ctrl = 1 << 6;
    assert!(matches!(emulator.step(), StepOutcome::TrapDelivered(_)));
    assert_eq!(emulator.state().dbg_status, 1 << 6);
    assert_eq!(emulator.state().gpr(2), 0x2FC);
    assert_eq!(
        emulator.memory().read_u32(0x2FC, AccessKind::Read).unwrap(),
        0x1234_5678
    );
}

#[test]
fn failed_cmpxchg_hits_read_but_not_write_breakpoints() {
    let mut emulator = user_debug("CMPXCHG r1,r2,mem32 [200H]");
    emulator.state_mut().set_gpr(1, 5);
    emulator.state_mut().set_gpr(2, 9);
    emulator.memory_mut().write_u32(0x200, 7).unwrap();
    emulator.state_mut().dbg_addr[0] = 0x200;
    emulator.state_mut().dbg_addr[5] = 0x200;
    emulator.state_mut().dbg_ctrl = (1 << 11) | (1 << 6);
    assert!(matches!(emulator.step(), StepOutcome::TrapDelivered(_)));
    assert_eq!(emulator.state().dbg_status, 1 << 11);
    assert_eq!(emulator.state().gpr(1), 7);
    assert_eq!(
        emulator.memory().read_u32(0x200, AccessKind::Read).unwrap(),
        7
    );
}

#[test]
fn single_step_is_active_only_at_cpl3_with_dbg_enabled() {
    let mut emulator = user_debug("NOP");
    emulator.state_mut().dbg_ctrl = 1;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.instruction_address, 0);
            assert_eq!(info.return_eip, 1);
        }
        other => panic!("expected single-step #DB, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1);
    assert_eq!(emulator.state().trap_eip, 1);
    assert_eq!(emulator.state().eip, 0x600);
    assert_eq!(emulator.instructions_retired(), 1);

    let mut emulator = user_debug("NOP");
    emulator.state_mut().dbg_ctrl = 1;
    emulator.state_mut().cpl = 2;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, 1);
    assert_eq!(emulator.state().dbg_status, 0);

    let mut emulator = user_debug("NOP");
    emulator.state_mut().dbg_ctrl = 1;
    emulator.state_mut().dbg_en = false;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, 1);
    assert_eq!(emulator.state().dbg_status, 0);
}

#[test]
fn false_predicated_instruction_can_single_step_but_has_no_data_events() {
    let source = "PRED E MOV mem32 [4000H],r1";
    let length = assemble(source).len() as u32;
    let mut emulator = user_debug(source);
    emulator.state_mut().dbg_ctrl = 1;
    emulator.state_mut().dbg_addr[0] = 0x4000;
    emulator.state_mut().dbg_ctrl |= 1 << 11;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.return_eip, length);
            assert_eq!(info.instruction_address, 0);
        }
        other => panic!("expected single-step #DB, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1);
}

#[test]
fn stcr_debug_control_value_is_evaluated_at_instruction_completion() {
    let mut emulator = user_debug("STCR r1,28H");
    emulator.state_mut().set_gpr(1, 1);
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.return_eip, assemble("STCR r1,28H").len() as u32);
        }
        other => panic!("expected #DB after setting STEP, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1);
    assert_eq!(emulator.state().dbg_ctrl, 1);

    let mut emulator = user_debug("STCR r1,28H");
    emulator.state_mut().dbg_ctrl = 1;
    emulator.state_mut().set_gpr(1, 0);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().dbg_ctrl, 0);
    assert_eq!(emulator.state().dbg_status, 0);
}

#[test]
fn iret_at_cpl3_can_single_step_the_return_target() {
    let mut emulator = user_debug("IRET");
    emulator.state_mut().dbg_ctrl = 1;
    emulator.state_mut().ret_cpl = 3;
    emulator.state_mut().trap_eip = 0x100;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.return_eip, 0x100);
        }
        other => panic!("expected return-target single-step, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1);
    assert_eq!(emulator.state().trap_eip, 0x100);
    assert_eq!(emulator.state().eip, 0x600);

    let mut emulator = user_debug("IRET");
    emulator.state_mut().dbg_ctrl = 0;
    emulator.state_mut().ret_cpl = 3;
    emulator.state_mut().trap_eip = 0x100;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, 0x100);
    assert_eq!(emulator.state().cpl, 3);
    assert_eq!(emulator.state().dbg_status, 0);
}

#[test]
fn software_bp_clears_status_and_does_not_single_step() {
    let mut emulator = user_debug("BP");
    emulator.state_mut().dbg_ctrl = 1;
    emulator.state_mut().gates[5].attr = 1 | (3 << 1);
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.return_eip, 1);
        }
        other => panic!("expected software BP trap, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 0);
    assert_eq!(emulator.state().trap_eip, 1);
    assert_eq!(emulator.state().eip, 0x600);
}

#[test]
fn vector_memory_and_vector_execution_participate_in_debug_events() {
    let mut emulator = user_debug("VLD.RAW [r8],v1");
    emulator.state_mut().simd_en = true;
    emulator.state_mut().set_gpr(8, 0x200);
    emulator.state_mut().dbg_addr[0] = 0x200;
    emulator.state_mut().dbg_ctrl = 1 << 11;
    emulator
        .memory_mut()
        .write(0x200, &[0x42; 64], AccessKind::Write)
        .unwrap();
    let length = assemble("VLD.RAW [r8],v1").len() as u32;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.return_eip, length);
        }
        other => panic!("expected vector read breakpoint, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1 << 11);
    assert_eq!(emulator.state().vector_registers[1], [0x42; 64]);

    let mut emulator = user_debug("VST.RAW v1,[r8]");
    emulator.state_mut().simd_en = true;
    emulator.state_mut().set_gpr(8, 0x200);
    emulator.state_mut().vector_registers[1] = [0x33; 64];
    emulator.state_mut().dbg_addr[5] = 0x200;
    emulator.state_mut().dbg_ctrl = 1 << 6;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => assert_eq!(info.vector, 5),
        other => panic!("expected vector write breakpoint, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1 << 6);
    assert_eq!(
        emulator.memory().read(0x200, 64, AccessKind::Read).unwrap(),
        [0x33; 64]
    );

    let mut emulator = user_debug("PRED E VADD.I32 v1,v2,v3");
    emulator.state_mut().simd_en = true;
    emulator.state_mut().dbg_addr[10] = 0;
    emulator.state_mut().dbg_ctrl = 1 << 1;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.return_eip, 0);
        }
        other => panic!("expected vector execute breakpoint, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1 << 1);
    assert_eq!(emulator.instructions_retired(), 0);
    assert_eq!(emulator.state().vector_registers[3], [0; 64]);

    let mut emulator = user_debug("VADD.I32 v1,v2,v3");
    emulator.state_mut().simd_en = true;
    emulator.state_mut().dbg_ctrl = 1;
    emulator.state_mut().vector_registers[1] = vector_common::vector_lanes(4, &[1, 2, 3, 4]);
    emulator.state_mut().vector_registers[2] = vector_common::vector_lanes(4, &[10, 20, 30, 40]);
    let length = assemble("VADD.I32 v1,v2,v3").len() as u32;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 5);
            assert_eq!(info.return_eip, length);
        }
        other => panic!("expected vector single-step, got {other:?}"),
    }
    assert_eq!(emulator.state().dbg_status, 1);
    let result = emulator.state().vector_registers[3];
    assert_eq!(vector_common::vector_lane(&result, 0, 4), 11);
    assert_eq!(vector_common::vector_lane(&result, 3, 4), 44);
    assert_eq!(emulator.instructions_retired(), 1);
}
