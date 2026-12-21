#![allow(dead_code)]

use neocisc32_emu::{Emulator, EmulatorConfig, StepOutcome};

pub const TEST_MEMORY_SIZE: u32 = 0x4000;

pub fn assemble(source: &str) -> Vec<u8> {
    let result = neocisc32_asm::assemble(source, "test.s", None);
    assert!(result.ok, "assembly failed: {:#?}", result.diagnostics);
    assert_eq!(
        result.image_base, 0,
        "test programs must start at address 0"
    );
    result.binary
}

pub fn emulator_from_source(source: &str) -> Emulator<Vec<u8>> {
    let bytes = assemble(source);
    let mut emulator = Emulator::new(EmulatorConfig {
        memory_size: TEST_MEMORY_SIZE,
        entry: 0,
    })
    .unwrap();
    emulator.load_image(0, &bytes).unwrap();
    emulator
}

pub fn with_exit(source: &str) -> String {
    format!(
        "{source}\n\
         MOV imm32 0H,r31\n\
         MOV r31,mem32 [FFFFF00CH]\n"
    )
}

pub fn run_until_stop(mut emulator: Emulator<Vec<u8>>) -> (Emulator<Vec<u8>>, StepOutcome) {
    for _ in 0..100_000 {
        let outcome = emulator.step();
        if !matches!(outcome, StepOutcome::Retired) {
            return (emulator, outcome);
        }
    }
    panic!("test program did not stop within the test harness guard");
}

pub fn one_instruction(source: &str) -> (Emulator<Vec<u8>>, StepOutcome) {
    let mut emulator = emulator_from_source(source);
    let outcome = emulator.step();
    (emulator, outcome)
}
