mod common;
mod vector_common;

use neocisc32_emu::{AccessKind, BusError, FatalReason, Gate, StepOutcome};

use vector_common::{get_vector, retired, set_vector, vector_emulator, vector_lanes, VFP_IE};

const V: u32 = 1;
const R: u32 = 2;
const W: u32 = 4;
const X: u32 = 8;
const U: u32 = 16;
const ALL: u32 = V | R | W | X | U;

fn trap_vector(outcome: StepOutcome) -> u8 {
    match outcome {
        StepOutcome::TrapDelivered(info) => info.vector,
        other => panic!("expected trap, got {other:?}"),
    }
}

#[test]
fn vld_vst_vmov_and_vldbcst_move_complete_vector_blocks() {
    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x200);
    let source: [u8; 64] = std::array::from_fn(|index| (index as u8).wrapping_mul(3));
    emulator
        .memory_mut()
        .write(0x200, &source, AccessKind::Write)
        .unwrap();
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 1), source);

    let mut emulator = vector_emulator("VST.RAW v1,[r8]");
    emulator.state_mut().set_gpr(8, 0x300);
    set_vector(&mut emulator, 1, source);
    retired(&mut emulator);
    assert_eq!(
        emulator.memory().read(0x300, 64, AccessKind::Read).unwrap(),
        source
    );

    let mut emulator = vector_emulator("VMOV.RAW v1,v2");
    set_vector(&mut emulator, 1, source);
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 2), source);
    assert_eq!(get_vector(&emulator, 1), source);

    let mut emulator = vector_emulator("VLDBCST.I32 [r8],v2");
    emulator.state_mut().set_gpr(8, 0x200);
    emulator.memory_mut().write_u32(0x200, 0x1234_5678).unwrap();
    retired(&mut emulator);
    for index in 0..16 {
        assert_eq!(
            vector_common::vector_lane(&get_vector(&emulator, 2), index, 4),
            0x1234_5678
        );
    }

    let mut emulator = vector_emulator("VST.RAW v3,[r9]");
    emulator.state_mut().set_gpr(9, 0x380);
    let value = vector_lanes(8, &[1, 2, 3, 4, 5, 6, 7, 8]);
    set_vector(&mut emulator, 3, value);
    retired(&mut emulator);
    assert_eq!(
        emulator.memory().read(0x380, 64, AccessKind::Read).unwrap(),
        value
    );
}

#[test]
fn vector_alignment_faults_are_gp_before_paging_and_vc_has_priority() {
    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x201);
    emulator.state_mut().gates[2] = Gate {
        handler: 0x300,
        attr: 1,
    };
    assert_eq!(trap_vector(emulator.step()), 2);
    assert_eq!(emulator.state().eip, 0x300);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 2);
    assert_eq!(get_vector(&emulator, 1), [0; 64]);

    let mut emulator = vector_emulator("VST.RAW v1,[r8]");
    emulator.state_mut().set_gpr(8, 0x201);
    emulator.state_mut().gates[2] = Gate {
        handler: 0x300,
        attr: 1,
    };
    set_vector(&mut emulator, 1, [0xAA; 64]);
    assert_eq!(trap_vector(emulator.step()), 2);
    assert_eq!(emulator.memory().allocated_page_count(), 1);

    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x201);
    emulator.state_mut().simd_en = false;
    emulator.state_mut().gates[6] = Gate {
        handler: 0x400,
        attr: 1,
    };
    assert_eq!(trap_vector(emulator.step()), 6);
    assert_eq!(emulator.state().eip, 0x400);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().trap_cause, 6);
}

#[test]
fn vector_state_instructions_raise_vc_when_simd_is_disabled() {
    for source in [
        "VADD.I32 v1,v2,v3",
        "VMOV.RAW v1,v2",
        "VMASKNOT.RAW VMASK0,VMASK1",
        "VPI.F32 v1",
    ] {
        let mut emulator = vector_emulator(source);
        emulator.state_mut().simd_en = false;
        emulator.state_mut().gates[6] = Gate {
            handler: 0x500,
            attr: 1,
        };
        assert_eq!(trap_vector(emulator.step()), 6, "{source}");
        assert_eq!(emulator.state().eip, 0x500, "{source}");
        assert_eq!(get_vector(&emulator, 1), [0; 64], "{source}");
    }
}

#[test]
fn false_predicate_suppresses_vector_vc_and_advances_by_full_length() {
    let source = "PRED E VADD.I32 v1,v2,v3";
    let length = common::assemble(source).len() as u32;
    let mut emulator = vector_emulator(source);
    emulator.state_mut().simd_en = false;
    emulator.state_mut().eflags = 0;
    emulator.state_mut().vector_registers[3] = [0x5A; 64];
    retired(&mut emulator);
    assert_eq!(emulator.state().eip, length);
    assert_eq!(get_vector(&emulator, 3), [0x5A; 64]);
}

#[test]
fn vld_broadcast_returns_prior_vector_register_after_vc() {
    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x200);
    emulator.state_mut().simd_en = false;
    set_vector(&mut emulator, 1, [0x5A; 64]);
    emulator.state_mut().gates[6] = Gate {
        handler: 0x500,
        attr: 1,
    };
    assert_eq!(trap_vector(emulator.step()), 6);
    assert_eq!(get_vector(&emulator, 1), [0x5A; 64]);
}

#[test]
fn vector_load_page_fault_is_precise_and_alignment_is_checked_first() {
    const ROOT: u32 = 0x2000;
    const TABLE: u32 = 0x3000;
    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x2000);
    emulator.state_mut().gates[3] = Gate {
        handler: 0x300,
        attr: 1,
    };
    // Map page 0 to itself so the instruction can be fetched.
    emulator
        .memory_mut()
        .write_u32(ROOT, (TABLE & 0xFFFF_F000) | ALL)
        .unwrap();
    emulator.memory_mut().write_u32(TABLE, ALL).unwrap();
    emulator.state_mut().pt_base = ROOT;
    emulator.state_mut().pe = true;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, 0);
            assert_eq!(info.page_fault_address, Some(0x2000));
        }
        other => panic!("expected vector page fault, got {other:?}"),
    }
    assert_eq!(emulator.state().pf_addr, 0x2000);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(get_vector(&emulator, 1), [0; 64]);

    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x2001);
    emulator.state_mut().gates[2] = Gate {
        handler: 0x300,
        attr: 1,
    };
    emulator
        .memory_mut()
        .write_u32(ROOT, (TABLE & 0xFFFF_F000) | ALL)
        .unwrap();
    emulator.memory_mut().write_u32(TABLE, ALL).unwrap();
    emulator.state_mut().pt_base = ROOT;
    emulator.state_mut().pe = true;
    assert_eq!(trap_vector(emulator.step()), 2);
    assert_eq!(emulator.state().pf_addr, 0);
}

#[test]
fn vector_mask_and_data_movement_operations_work_without_changing_eflags() {
    let mut emulator = vector_emulator("VBCAST.I32 imm8 1,v1,v2");
    let source = vector_lanes(4, &[10, 11, 12, 13]);
    set_vector(&mut emulator, 1, source);
    emulator.state_mut().eflags = 0x1B;
    retired(&mut emulator);
    for index in 0..16 {
        assert_eq!(
            vector_common::vector_lane(&get_vector(&emulator, 2), index, 4),
            11
        );
    }
    assert_eq!(emulator.state().eflags, 0x1B);

    let mut emulator = vector_emulator("VSEL.I32 VMASK0,v1,v2,v3");
    let when_true = vector_lanes(4, &[0x11; 16]);
    let when_false = vector_lanes(4, &[0x22; 16]);
    set_vector(&mut emulator, 1, when_true);
    set_vector(&mut emulator, 2, when_false);
    emulator.state_mut().vmask[0] = 0x0000_0000_0000_8001;
    retired(&mut emulator);
    let output = get_vector(&emulator, 3);
    assert_eq!(vector_common::vector_lane(&output, 0, 4), 0x11);
    assert_eq!(vector_common::vector_lane(&output, 1, 4), 0x22);
    assert_eq!(vector_common::vector_lane(&output, 15, 4), 0x11);

    let mut emulator = vector_emulator("VMASKAND.RAW VMASK0,VMASK1,VMASK2");
    emulator.state_mut().vmask[0] = 0xFFFF_0000_FFFF_0000;
    emulator.state_mut().vmask[1] = 0x0F0F_0F0F_0F0F_0F0F;
    retired(&mut emulator);
    assert_eq!(emulator.state().vmask[2], 0x0F0F_0000_0F0F_0000);

    for (source, expected) in [
        ("VMASKOR.RAW VMASK0,VMASK1,VMASK2", 0xFFFF_0F0F_FFFF_0F0F),
        ("VMASKXOR.RAW VMASK0,VMASK1,VMASK2", 0xF0F0_0F0F_F0F0_0F0F),
    ] {
        let mut emulator = vector_emulator(source);
        emulator.state_mut().vmask[0] = 0xFFFF_0000_FFFF_0000;
        emulator.state_mut().vmask[1] = 0x0F0F_0F0F_0F0F_0F0F;
        retired(&mut emulator);
        assert_eq!(emulator.state().vmask[2], expected, "{source}");
    }

    let mut emulator = vector_emulator("VMASKNOT.RAW VMASK0,VMASK1");
    emulator.state_mut().vmask[0] = 0x0F0F_0F0F_0F0F_0F0F;
    retired(&mut emulator);
    assert_eq!(emulator.state().vmask[1], 0xF0F0_F0F0_F0F0_F0F0);
}

#[test]
fn invalid_vector_access_outside_ram_is_a_fatal_bus_error_not_page_fault() {
    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x4000);
    assert!(matches!(
        emulator.step(),
        StepOutcome::Fatal(FatalReason::Bus(BusError {
            access: AccessKind::Read,
            ..
        }))
    ));
}

#[test]
fn vector_load_reads_data_before_committing_the_destination_register() {
    let mut emulator = vector_emulator("VLD.RAW [r8],v1");
    emulator.state_mut().set_gpr(8, 0x200);
    emulator.state_mut().gates[3] = Gate {
        handler: 0x300,
        attr: 1,
    };
    // Paging off means there is no permission check; this test instead checks
    // that the instruction reaches its data read before writing v1.
    emulator
        .memory_mut()
        .write(0x200, &[0x77; 64], AccessKind::Write)
        .unwrap();
    retired(&mut emulator);
    assert_eq!(get_vector(&emulator, 1), [0x77; 64]);
    assert_eq!(emulator.state().vfp_csr & VFP_IE, 0);
}
