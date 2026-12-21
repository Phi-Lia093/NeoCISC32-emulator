mod common;

use neocisc32_emu::{
    AccessKind, BusError, ConfigError, Emulator, EmulatorConfig, FatalReason, LoadError,
    StepOutcome, StopReason, HOST_ID_VALUE,
};

use common::{assemble, emulator_from_source, one_instruction, run_until_stop, with_exit};

#[test]
fn host_tx_console_and_exit_are_observed() {
    let source = "\
        MOV 48H,r1L
        MOV r1L,mem8 [FFFFF008H]
        MOV 69H,r1L
        MOV r1L,mem8 [FFFFF008H]
        MOV imm32 1234H,r2
        MOV r2,mem32 [FFFFF00CH]
    ";
    let emulator = emulator_from_source(source);
    let (mut emulator, outcome) = run_until_stop(emulator);
    assert_eq!(
        outcome,
        StepOutcome::Stopped(StopReason::Shutdown { code: 0x34 })
    );
    assert_eq!(emulator.host().as_slice(), b"Hi");
    assert_eq!(emulator.instructions_retired(), 6);
    let stopped_eip = emulator.state().eip;
    assert_eq!(
        emulator.step(),
        StepOutcome::Stopped(StopReason::Shutdown { code: 0x34 })
    );
    assert_eq!(emulator.state().eip, stopped_eip);
    assert_eq!(emulator.instructions_retired(), 6);
}

#[test]
fn host_id_status_and_dword_tx_register_work() {
    let source = "\
        MOV mem32 [FFFFF000H],r1
        MOV r1,mem32 [0100H]
        MOV mem32 [FFFFF004H],r2
        MOV r2,mem32 [0104H]
        MOV imm32 41H,r3
        MOV r3,mem32 [FFFFF008H]
        MOV imm32 0H,r4
        MOV r4,mem32 [FFFFF00CH]
    ";
    let emulator = emulator_from_source(source);
    let (emulator, outcome) = run_until_stop(emulator);
    assert_eq!(
        outcome,
        StepOutcome::Stopped(StopReason::Shutdown { code: 0 })
    );
    assert_eq!(emulator.host().as_slice(), b"A");
    assert_eq!(
        emulator.memory().read_u32(0x100, AccessKind::Read).unwrap(),
        HOST_ID_VALUE
    );
    assert_eq!(
        emulator.memory().read_u32(0x104, AccessKind::Read).unwrap(),
        1
    );
    assert_eq!(emulator.instructions_retired(), 8);
}

#[test]
fn host_break_stops_after_instruction_and_can_resume() {
    let source = "\
        MOV imm32 0H,r1
        MOV r1,mem32 [FFFFF010H]
        MOV imm32 7H,r2
        MOV r2,mem32 [FFFFF00CH]
    ";
    let mut emulator = emulator_from_source(source);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    let expected_eip = emulator.state().eip;
    assert_eq!(expected_eip, assemble("MOV imm32 0H,r1").len() as u32);
    assert_eq!(
        emulator.step(),
        StepOutcome::Stopped(StopReason::HostBreakpoint)
    );
    assert_eq!(
        emulator.state().eip,
        expected_eip + assemble("MOV r1,mem32 [FFFFF010H]").len() as u32
    );
    assert_eq!(emulator.instructions_retired(), 2);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(
        emulator.step(),
        StepOutcome::Stopped(StopReason::Shutdown { code: 7 })
    );
    assert_eq!(emulator.instructions_retired(), 4);
}

#[test]
fn host_address_breakpoint_stops_before_fetch() {
    let mut emulator = emulator_from_source(&with_exit("MOV imm32 5H,r1"));
    emulator.add_breakpoint(0);
    assert_eq!(
        emulator.step(),
        StepOutcome::Stopped(StopReason::AddressBreakpoint { address: 0 })
    );
    assert_eq!(emulator.state().eip, 0);
    assert_eq!(emulator.instructions_retired(), 0);
    assert!(emulator.remove_breakpoint(0));
    assert_eq!(emulator.step(), StepOutcome::Retired);
    let second = emulator.state().eip;
    assert_eq!(second, assemble("MOV imm32 5H,r1").len() as u32);
    emulator.add_breakpoint(second);
    assert_eq!(
        emulator.step(),
        StepOutcome::Stopped(StopReason::AddressBreakpoint { address: second })
    );
    assert_eq!(emulator.state().eip, second);
    assert_eq!(emulator.instructions_retired(), 1);
    emulator.clear_breakpoints();
    assert_eq!(emulator.step(), StepOutcome::Retired);
}

#[test]
fn invalid_mmio_accesses_are_fatal_bus_errors_without_state_changes() {
    let cases = [
        (
            "MOV mem32 [FFFFF008H],r1",
            BusError {
                access: AccessKind::Read,
                address: 0xFFFF_F008,
                size: 4,
            },
        ),
        (
            "MOV r1L,mem8 [FFFFF00CH]",
            BusError {
                access: AccessKind::Write,
                address: 0xFFFF_F00C,
                size: 1,
            },
        ),
        (
            "MOV r1,mem32 [FFFFF011H]",
            BusError {
                access: AccessKind::Write,
                address: 0xFFFF_F011,
                size: 4,
            },
        ),
        (
            "MOV mem32 [FFFFF014H],r1",
            BusError {
                access: AccessKind::Read,
                address: 0xFFFF_F014,
                size: 4,
            },
        ),
    ];
    for (source, expected) in cases {
        let (mut emulator, outcome) = one_instruction(source);
        assert_eq!(
            outcome,
            StepOutcome::Fatal(FatalReason::Bus(expected.clone()))
        );
        assert_eq!(emulator.state().eip, 0);
        assert_eq!(emulator.instructions_retired(), 0);
        assert_eq!(emulator.host().as_slice(), b"");
        assert_eq!(
            emulator.step(),
            StepOutcome::Fatal(FatalReason::Bus(expected))
        );
    }
}

#[test]
fn reserved_opcode_is_an_architectural_ud_fatal() {
    let mut emulator = Emulator::new(EmulatorConfig {
        memory_size: 0x1000,
        entry: 0,
    })
    .unwrap();
    emulator.load_image(0, &[0xC1]).unwrap();
    emulator.state_mut().eflags = 0x1F;
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Architectural {
            vector: 1,
            error_code: 0,
            instruction_address: 0,
        })
    );
    assert_eq!(emulator.state().eip, 0);
    assert_eq!(emulator.state().eflags, 0x1F);
    assert_eq!(emulator.instructions_retired(), 0);
}

#[test]
fn truncated_fetch_and_out_of_ram_fetch_are_bus_errors() {
    let mut emulator = Emulator::new(EmulatorConfig {
        memory_size: 0x1000,
        entry: 0,
    })
    .unwrap();
    emulator.load_image(0x0FFF, &[0xFF]).unwrap();
    emulator.state_mut().eip = 0x0FFF;
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Bus(BusError {
            access: AccessKind::Fetch,
            address: 0x0FFF,
            size: 1,
        }))
    );

    let mut beyond = Emulator::new(EmulatorConfig {
        memory_size: 0x1000,
        entry: 0x1000,
    })
    .unwrap();
    assert_eq!(
        beyond.step(),
        StepOutcome::Fatal(FatalReason::Bus(BusError {
            access: AccessKind::Fetch,
            address: 0x1000,
            size: 1,
        }))
    );
}

#[test]
fn data_bus_errors_do_not_commit_registers_flags_or_memory() {
    let mut reading = emulator_from_source("MOV mem32 [4000H],r1");
    reading.state_mut().set_gpr(1, 0x1122_3344);
    reading.state_mut().eflags = 0x15;
    assert_eq!(
        reading.step(),
        StepOutcome::Fatal(FatalReason::Bus(BusError {
            access: AccessKind::Read,
            address: 0x4000,
            size: 4,
        }))
    );
    assert_eq!(reading.state().gpr(1), 0x1122_3344);
    assert_eq!(reading.state().eflags, 0x15);
    assert_eq!(reading.state().eip, 0);

    let mut writing = Emulator::new(EmulatorConfig {
        memory_size: 0x1000,
        entry: 0,
    })
    .unwrap();
    let bytes = assemble("MOV r1,mem32 [0FFEH]");
    writing.load_image(0, &bytes).unwrap();
    let writing_pages = writing.memory().allocated_page_count();
    writing.state_mut().set_gpr(1, 0xCAFE_BABE);
    writing.state_mut().eflags = 0x1F;
    assert_eq!(
        writing.step(),
        StepOutcome::Fatal(FatalReason::Bus(BusError {
            access: AccessKind::Write,
            address: 0x0FFE,
            size: 4,
        }))
    );
    assert_eq!(writing.state().gpr(1), 0xCAFE_BABE);
    assert_eq!(writing.state().eflags, 0x1F);
    assert_eq!(writing.state().eip, 0);
    assert_eq!(
        writing.memory().read_u32(0x0FFC, AccessKind::Read).unwrap(),
        0
    );
    assert_eq!(writing.memory().allocated_page_count(), writing_pages);
}

#[test]
fn config_and_image_loading_validate_capacity() {
    let too_small = Emulator::new(EmulatorConfig {
        memory_size: 0,
        entry: 0,
    })
    .err()
    .unwrap();
    assert_eq!(too_small, ConfigError::MemoryTooSmall(0));
    let not_pages = Emulator::new(EmulatorConfig {
        memory_size: 4097,
        entry: 0,
    })
    .err()
    .unwrap();
    assert_eq!(not_pages, ConfigError::MemoryNotPageMultiple(4097));
    assert!(Emulator::new(EmulatorConfig {
        memory_size: 0xFFFF_F000,
        entry: 0,
    })
    .is_ok());

    let mut emulator = Emulator::new(EmulatorConfig {
        memory_size: 0x1000,
        entry: 0,
    })
    .unwrap();
    emulator.load_image(0, &vec![0u8; 0x1000]).unwrap();
    assert_eq!(
        emulator.load_image(0x1000, &[0]).unwrap_err(),
        LoadError::OutsideRam {
            address: 0x1000,
            length: 1,
            memory_size: 0x1000,
        }
    );
    assert!(emulator.load_image(0xFFFF_FFFF, &[0, 0]).is_err());
    assert!(emulator.load_image(0, &assemble("NOP")).is_ok());
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(
        emulator.load_image(0, &[0]).unwrap_err(),
        LoadError::MachineAlreadyStarted
    );
}

#[test]
fn unassigned_physical_gap_between_ram_and_mmio_is_a_bus_error() {
    let mut emulator = Emulator::new(EmulatorConfig {
        memory_size: 0x1000,
        entry: 0,
    })
    .unwrap();
    let bytes = assemble("MOV r1,mem32 [2000H]");
    emulator.load_image(0, &bytes).unwrap();
    let allocated_pages = emulator.memory().allocated_page_count();
    assert_eq!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Bus(BusError {
            access: AccessKind::Write,
            address: 0x2000,
            size: 4,
        }))
    );
    assert_eq!(emulator.memory().allocated_page_count(), allocated_pages);
}
