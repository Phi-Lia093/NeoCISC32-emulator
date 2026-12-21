mod common;

use neocisc32_emu::{Gate, InterruptError, StepOutcome};

use common::{emulator_from_source, run_until_stop, with_exit};

const TIMER_ENABLE: u32 = 1;
const TIMER_PERIODIC: u32 = 2;
const TIMER_IRQ: u32 = 4;
const TIMER_PENDING: u32 = 1 << 31;

fn gate(handler: u32, attr: u32) -> Gate {
    Gate { handler, attr }
}

#[test]
fn timer_one_shot_and_periodic_modes_follow_tick_sequence() {
    let mut emulator = emulator_from_source("NOP");
    emulator.state_mut().timer_compare = 3;
    emulator.state_mut().timer_ctrl = TIMER_ENABLE | TIMER_IRQ | (32 << 8);
    emulator.tick_timer(2);
    assert_eq!(emulator.state().timer_count, 2);
    assert_eq!(emulator.state().timer_ctrl & TIMER_PENDING, 0);
    emulator.tick_timer(1);
    assert_eq!(emulator.state().timer_count, 3);
    assert_ne!(emulator.state().timer_ctrl & TIMER_PENDING, 0);
    assert_eq!(emulator.state().timer_ctrl & TIMER_ENABLE, 0);
    emulator.tick_timer(10);
    assert_eq!(emulator.state().timer_count, 3);

    let mut emulator = emulator_from_source("NOP");
    emulator.state_mut().timer_compare = 2;
    emulator.state_mut().timer_ctrl = TIMER_ENABLE | TIMER_PERIODIC | TIMER_IRQ | (32 << 8);
    emulator.tick_timer(1);
    assert_eq!(emulator.state().timer_count, 1);
    emulator.tick_timer(1);
    assert_eq!(emulator.state().timer_count, 0);
    assert_ne!(emulator.state().timer_ctrl & TIMER_PENDING, 0);
    assert_ne!(emulator.state().timer_ctrl & TIMER_ENABLE, 0);
    emulator.tick_timer(1);
    assert_eq!(emulator.state().timer_count, 1);
    emulator.tick_timer(1);
    assert_eq!(emulator.state().timer_count, 0);
    assert_ne!(emulator.state().timer_ctrl & TIMER_ENABLE, 0);
}

#[test]
fn timer_pending_is_write_one_to_clear() {
    let mut emulator = emulator_from_source("STCR r1,26H");
    emulator
        .state_mut()
        .set_gpr(1, TIMER_ENABLE | TIMER_IRQ | (32 << 8) | TIMER_PENDING);
    emulator.state_mut().timer_ctrl = TIMER_ENABLE | TIMER_IRQ | (32 << 8) | TIMER_PENDING;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(
        emulator.state().timer_ctrl,
        TIMER_ENABLE | TIMER_IRQ | (32 << 8)
    );
}

#[test]
fn pending_timer_interrupt_waits_for_gie_and_delivers_at_a_boundary() {
    let mut emulator = emulator_from_source("NOP\nNOP\nNOP\n");
    emulator.state_mut().gates[32] = gate(0x300, 1);
    emulator.state_mut().timer_compare = 1;
    emulator.state_mut().timer_ctrl = TIMER_ENABLE | TIMER_IRQ | (32 << 8);
    emulator.tick_timer(1);
    assert_ne!(emulator.state().timer_ctrl & TIMER_PENDING, 0);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().eip, 1);
    assert_ne!(emulator.state().timer_ctrl & TIMER_PENDING, 0);

    emulator.state_mut().gie = true;
    assert_eq!(
        emulator.step(),
        StepOutcome::InterruptDelivered { vector: 32 }
    );
    assert_eq!(emulator.state().eip, 0x300);
    assert_eq!(emulator.state().trap_eip, 1);
    assert_eq!(emulator.state().trap_cause, 32);
    assert!(!emulator.state().gie);
    assert!(emulator.state().saved_gie);
    assert_eq!(emulator.state().ret_cpl, 0);
    assert_eq!(emulator.state().timer_ctrl & TIMER_PENDING, 0);
    assert_eq!(emulator.instructions_retired(), 1);

    let mut disabled_gate = emulator_from_source("NOP");
    disabled_gate.state_mut().gie = true;
    disabled_gate.state_mut().timer_ctrl = TIMER_ENABLE | TIMER_IRQ | (32 << 8) | TIMER_PENDING;
    assert_eq!(disabled_gate.step(), StepOutcome::Retired);
    assert_ne!(disabled_gate.state().timer_ctrl & TIMER_PENDING, 0);
}

#[test]
fn external_interrupt_queue_skips_disabled_vectors_and_uses_lowest_eligible() {
    let mut emulator = emulator_from_source("NOP\nNOP\nNOP\n");
    emulator.state_mut().gie = true;
    emulator.state_mut().gates[0x40] = gate(0x400, 1);
    emulator.raise_interrupt(0x30).unwrap();
    emulator.raise_interrupt(0x40).unwrap();
    assert_eq!(
        emulator.step(),
        StepOutcome::InterruptDelivered { vector: 0x40 }
    );
    assert_eq!(emulator.state().eip, 0x400);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 0x40);
    assert!(!emulator.state().gie);

    assert_eq!(
        emulator.raise_interrupt(15),
        Err(InterruptError::InvalidVector(15))
    );

    emulator.state_mut().gates[0x30] = gate(0x300, 1);
    emulator.state_mut().gie = true;
    emulator.state_mut().eip = 0;
    assert_eq!(
        emulator.step(),
        StepOutcome::InterruptDelivered { vector: 0x30 }
    );
    assert_eq!(emulator.state().eip, 0x300);
    assert_eq!(emulator.state().trap_cause, 0x30);
}

#[test]
fn timer_vector_participates_in_lowest_eligible_selection() {
    let mut emulator = emulator_from_source("NOP");
    emulator.state_mut().gie = true;
    emulator.state_mut().gates[0x20] = gate(0x200, 1);
    emulator.state_mut().gates[0x30] = gate(0x300, 1);
    emulator.state_mut().timer_ctrl = TIMER_IRQ | (0x20 << 8) | TIMER_PENDING;
    emulator.raise_interrupt(0x30).unwrap();
    assert_eq!(
        emulator.step(),
        StepOutcome::InterruptDelivered { vector: 0x20 }
    );
    assert_eq!(emulator.state().trap_cause, 0x20);
    assert_eq!(emulator.state().timer_ctrl & TIMER_PENDING, 0);
    assert_eq!(emulator.tlb_entry_count(), 0);
    emulator.state_mut().gie = true;
    emulator.state_mut().eip = 0;
    assert_eq!(
        emulator.step(),
        StepOutcome::InterruptDelivered { vector: 0x30 }
    );
}

#[test]
fn timer_api_does_not_count_after_shutdown() {
    let emulator = emulator_from_source(&with_exit("NOP"));
    let (mut emulator, outcome) = run_until_stop(emulator);
    assert!(matches!(outcome, StepOutcome::Stopped(_)));
    emulator.state_mut().timer_compare = 1;
    emulator.state_mut().timer_ctrl = TIMER_ENABLE;
    emulator.tick_timer(10);
    assert_eq!(emulator.state().timer_count, 0);
}
