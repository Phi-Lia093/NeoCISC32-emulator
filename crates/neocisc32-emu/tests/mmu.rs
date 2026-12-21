mod common;

use neocisc32_emu::{AccessKind, Emulator, EmulatorConfig, Gate, Memory, StepOutcome};

use common::assemble;

const MEMORY_SIZE: u32 = 0x1_0000;
const ROOT: u32 = 0x2000;
const TABLE: u32 = 0x3000;
const V: u32 = 1;
const R: u32 = 2;
const W: u32 = 4;
const X: u32 = 8;
const U: u32 = 16;
const A: u32 = 32;
const D: u32 = 64;
const PS: u32 = 0x80;
const ALL: u32 = V | R | W | X | U;
const PF_P: u32 = 1;
const PF_W: u32 = 2;
const PF_U: u32 = 4;

fn map(memory: &mut Memory, va: u32, physical: u32, flags: u32) {
    let directory = (va >> 22) & 0x3FF;
    memory
        .write_u32(ROOT + directory * 4, (TABLE & 0xFFFF_F000) | ALL)
        .unwrap();
    let table = (va >> 12) & 0x3FF;
    memory
        .write_u32(TABLE + table * 4, (physical & 0xFFFF_F000) | flags)
        .unwrap();
}

fn pte_address(va: u32) -> u32 {
    TABLE + ((va >> 12) & 0x3FF) * 4
}

fn paged(source: &str) -> Emulator<Vec<u8>> {
    let bytes = assemble(source);
    let mut emulator = Emulator::new(EmulatorConfig {
        memory_size: MEMORY_SIZE,
        entry: 0,
    })
    .unwrap();
    emulator.load_image(0, &bytes).unwrap();
    map(emulator.memory_mut(), 0, 0, ALL);
    emulator.state_mut().pt_base = ROOT;
    emulator.state_mut().pe = true;
    emulator
}

fn add_handler_page(emulator: &mut Emulator<Vec<u8>>) {
    map(emulator.memory_mut(), 0x8000, 0x8000, V | R | W | X);
    emulator.state_mut().gates[3] = Gate {
        handler: 0x8000,
        attr: 1,
    };
}

#[test]
fn identity_mapped_code_executes_and_accessed_bit_is_set() {
    let mut emulator = paged("MOV imm32 1H,r1");
    let directory_before = emulator.memory().read_u32(ROOT, AccessKind::Read).unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 1);
    let pte = emulator
        .memory()
        .read_u32(pte_address(0), AccessKind::Read)
        .unwrap();
    assert_eq!(pte & (V | R | W | X | U | A), V | R | W | X | U | A);
    assert_eq!(pte & D, 0);
    assert_eq!(
        emulator.memory().read_u32(ROOT, AccessKind::Read).unwrap(),
        directory_before
    );
    assert!(emulator.tlb_entry_count() > 0);
}

#[test]
fn data_write_sets_leaf_dirty_and_tlb_hit_still_sets_dirty() {
    let mut emulator = paged(
        "\
        MOV mem32 [4000H],r1
        MOV r2,mem32 [4000H]
        ",
    );
    map(emulator.memory_mut(), 0x4000, 0x4000, ALL);
    emulator
        .memory_mut()
        .write_u32(0x4000, 0xCAFE_BABE)
        .unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 0xCAFE_BABE);
    let pte = emulator
        .memory()
        .read_u32(pte_address(0x4000), AccessKind::Read)
        .unwrap();
    assert_eq!(pte & (A | D), A);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0);
    let pte = emulator
        .memory()
        .read_u32(pte_address(0x4000), AccessKind::Read)
        .unwrap();
    assert_eq!(pte & (A | D), A | D);
}

#[test]
fn read_only_mapping_reports_present_write_fault_without_modifying_state() {
    let mut emulator = paged(
        "\
        MOV imm32 1H,r1
        MOV imm32 0AAH,r2
        MOV r2,mem32 [4000H]
        ",
    );
    map(emulator.memory_mut(), 0x4000, 0x4000, V | R | X | U);
    add_handler_page(&mut emulator);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    let fault_address = emulator.state().eip;
    let outcome = emulator.step();
    match outcome {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, PF_P | PF_W);
            assert_eq!(info.instruction_address, fault_address);
            assert_eq!(info.return_eip, fault_address);
            assert_eq!(info.page_fault_address, Some(0x4000));
        }
        other => panic!("expected page fault, got {other:?}"),
    }
    assert_eq!(emulator.state().eip, 0x8000);
    assert_eq!(emulator.state().trap_eip, fault_address);
    assert_eq!(emulator.state().pf_addr, 0x4000);
    assert_eq!(emulator.state().trap_cause, (PF_P | PF_W) << 8 | 3);
    assert_eq!(emulator.state().gpr(2), 0xAA);
    assert_eq!(
        emulator
            .memory()
            .read_u32(0x4000, AccessKind::Read)
            .unwrap(),
        0
    );
    let pte = emulator
        .memory()
        .read_u32(pte_address(0x4000), AccessKind::Read)
        .unwrap();
    assert_eq!(pte & (A | D), 0);
}

#[test]
fn not_present_data_and_fetch_faults_report_expected_error_bits() {
    let mut emulator = paged("MOV mem32 [5000H],r1");
    add_handler_page(&mut emulator);
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, 0);
            assert_eq!(info.instruction_address, 0);
            assert_eq!(info.page_fault_address, Some(0x5000));
        }
        other => panic!("expected page fault, got {other:?}"),
    }
    assert_eq!(emulator.state().pf_addr, 0x5000);
    assert_eq!(emulator.state().trap_eip, 0);
    assert_eq!(emulator.state().eip, 0x8000);

    let mut emulator = paged("NOP");
    add_handler_page(&mut emulator);
    emulator.state_mut().eip = 0x6000;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, X);
            assert_eq!(info.instruction_address, 0x6000);
            assert_eq!(info.return_eip, 0x6000);
            assert_eq!(info.page_fault_address, Some(0x6000));
        }
        other => panic!("expected fetch page fault, got {other:?}"),
    }
    assert_eq!(emulator.state().pf_addr, 0x6000);
    assert_eq!(emulator.state().trap_eip, 0x6000);
}

#[test]
fn user_data_access_requires_u_and_sets_present_user_write_bits() {
    let mut emulator = paged("MOV mem32 [4000H],r1");
    map(emulator.memory_mut(), 0x4000, 0x4000, V | R | W | X);
    add_handler_page(&mut emulator);
    emulator.state_mut().cpl = 3;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, PF_P | PF_U);
            assert_eq!(info.page_fault_address, Some(0x4000));
        }
        other => panic!("expected user page fault, got {other:?}"),
    }
    assert_eq!(emulator.state().cpl, 0);
    assert_eq!(emulator.state().ret_cpl, 3);
    assert_eq!(emulator.state().gpr(1), 0);
}

#[test]
fn user_fetch_requires_u_and_reports_fetch_user_fault() {
    let mut emulator = paged("NOP");
    map(emulator.memory_mut(), 0x6000, 0x6000, V | R | X);
    add_handler_page(&mut emulator);
    emulator.state_mut().cpl = 3;
    emulator.state_mut().eip = 0x6000;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, PF_P | PF_U | X);
            assert_eq!(info.page_fault_address, Some(0x6000));
        }
        other => panic!("expected user fetch fault, got {other:?}"),
    }
    assert_eq!(emulator.state().pf_addr, 0x6000);
    assert_eq!(emulator.state().cpl, 0);
}

#[test]
fn pte_ps_bit_and_misaligned_large_pde_are_reserved_page_faults() {
    let mut emulator = paged("NOP");
    // Replace the page-0 mapping with one whose PTE has PS set.
    emulator
        .memory_mut()
        .write_u32(pte_address(0), 0x4000 | V | R | X | U | PS)
        .unwrap();
    add_handler_page(&mut emulator);
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, 16 | X);
            assert_eq!(info.page_fault_address, Some(0));
        }
        other => panic!("expected reserved page fault, got {other:?}"),
    }

    let mut emulator = paged("NOP");
    add_handler_page(&mut emulator);
    let large_pde_address = ROOT + 4;
    emulator
        .memory_mut()
        .write_u32(large_pde_address, 0x1000 | ALL | PS)
        .unwrap();
    emulator.state_mut().eip = 0x40_0000;
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 3);
            assert_eq!(info.error_code, 16 | X);
            assert_eq!(info.page_fault_address, Some(0x40_0000));
        }
        other => panic!("expected large alignment fault, got {other:?}"),
    }
}

#[test]
fn large_page_translation_sets_pde_accessed_and_dirty() {
    let bytes = assemble(
        "\
        MOV imm32 0CAFEBABEH,r1
        MOV r1,mem32 [403000H]
        ",
    );
    let mut emulator = Emulator::new(EmulatorConfig {
        memory_size: MEMORY_SIZE,
        entry: 0x40_1000,
    })
    .unwrap();
    emulator.load_image(0x1000, &bytes).unwrap();
    let pde_index = 1u32;
    emulator
        .memory_mut()
        .write_u32(ROOT + pde_index * 4, ALL | PS)
        .unwrap();
    emulator.state_mut().pt_base = ROOT;
    emulator.state_mut().pe = true;
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 0xCAFE_BABE);
    let first_length = assemble("MOV imm32 0CAFEBABEH,r1").len() as u32;
    assert_eq!(emulator.state().eip, 0x40_1000 + first_length);
    let pde_access = emulator
        .memory()
        .read_u32(ROOT + pde_index * 4, AccessKind::Read)
        .unwrap();
    assert_eq!(pde_access & (A | D), A);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    let pde = emulator
        .memory()
        .read_u32(ROOT + pde_index * 4, AccessKind::Read)
        .unwrap();
    assert_eq!(pde & (A | D), A | D);
    assert_eq!(
        emulator
            .memory()
            .read_u32(0x3000, AccessKind::Read)
            .unwrap(),
        0xCAFE_BABE
    );
}

#[test]
fn tlb_keeps_stale_mapping_until_address_invalidation() {
    let source = "\
        MOV mem32 [1000H],r1
        MOV mem32 [1000H],r2
        TLBINV 1000H
        MOV mem32 [1000H],r3
    ";
    let mut emulator = paged(source);
    map(emulator.memory_mut(), 0x1000, 0x4000, ALL);
    emulator
        .memory_mut()
        .write_u32(0x4000, 0xAAAA_0001)
        .unwrap();
    emulator
        .memory_mut()
        .write_u32(0x5000, 0xBBBB_0002)
        .unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(1), 0xAAAA_0001);
    emulator
        .memory_mut()
        .write_u32(pte_address(0x1000), 0x5000 | ALL)
        .unwrap();
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(2), 0xAAAA_0001);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.state().gpr(3), 0xBBBB_0002);
}

#[test]
fn pt_base_and_pe_change_invalidate_the_tlb_but_other_cms_writes_do_not() {
    let source = "\
        MOV mem32 [1000H],r1
        STCR r2,20H
        STCR r3,20H
    ";
    let mut emulator = paged(source);
    map(emulator.memory_mut(), 0x1000, 0x4000, ALL);
    emulator.state_mut().set_gpr(2, 0x30);
    emulator.state_mut().set_gpr(3, 0x10);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    let after_first = emulator.tlb_entry_count();
    assert!(after_first >= 2);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.tlb_entry_count(), after_first);
    assert!(emulator.state().gie);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert!(!emulator.state().pe);
    assert_eq!(emulator.tlb_entry_count(), 0);

    let source = "\
        MOV mem32 [1000H],r1
        STCR r2,27H
    ";
    let mut emulator = paged(source);
    map(emulator.memory_mut(), 0x1000, 0x4000, ALL);
    emulator.state_mut().set_gpr(2, ROOT);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert!(emulator.tlb_entry_count() >= 2);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.tlb_entry_count(), 0);
}

#[test]
fn tlb_invalidate_all_and_virtual_address_privilege_checks() {
    let mut emulator = paged("TLBINV\nNOP");
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert_eq!(emulator.tlb_entry_count(), 0);
    assert_eq!(emulator.step(), StepOutcome::Retired);
    assert!(emulator.tlb_entry_count() > 0);

    let mut emulator = paged("TLBINV 1000H");
    emulator.state_mut().cpl = 3;
    emulator.state_mut().gates[2] = Gate {
        handler: 0x6000,
        attr: 1,
    };
    match emulator.step() {
        StepOutcome::TrapDelivered(info) => {
            assert_eq!(info.vector, 2);
        }
        other => panic!("expected #GP, got {other:?}"),
    }
    assert_eq!(emulator.state().cpl, 0);
}
