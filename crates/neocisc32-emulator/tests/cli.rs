use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const BINARY: &str = env!("CARGO_BIN_EXE_neocisc32-emulator");
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct TempDirectory {
    path: PathBuf,
}

impl TempDirectory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "neocisc32-emulator-cli-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn assemble(source: &str) -> Vec<u8> {
    let result = neocisc32_asm::assemble(source, "cli-test.s", None);
    assert!(result.ok, "assembly failed: {:#?}", result.diagnostics);
    assert_eq!(result.image_base, 0);
    result.binary
}

fn run_raw(arguments: &[&str]) -> (i32, String, String) {
    let output = Command::new(BINARY).args(arguments).output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_image(image: &[u8], arguments: &[&str]) -> (i32, String, String) {
    let directory = TempDirectory::new();
    let path = directory.path.join("program.bin");
    fs::write(&path, image).unwrap();
    let mut command = Command::new(BINARY);
    command.args(arguments);
    command.arg(&path);
    let output = command.output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn guest_output_and_exit_code_are_separate_from_process_status() {
    let image = assemble(
        "\
        MOV 48H,r1L
        MOV r1L,mem8 [FFFFF008H]
        MOV 21H,r1L
        MOV r1L,mem8 [FFFFF008H]
        MOV imm32 1234H,r2
        MOV r2,mem32 [FFFFF00CH]
        ",
    );
    let (status, stdout, stderr) = run_image(&image, &[]);
    assert_eq!(status, 0);
    assert_eq!(stdout, "H!");
    assert!(stderr.contains("guest shutdown with code 52"));
    assert!(stderr.contains("after 6 retired instruction(s)"));
}

#[test]
fn host_and_address_breakpoints_stop_with_status_zero() {
    let image = assemble(
        "\
        MOV imm32 0H,r1
        MOV r1,mem32 [FFFFF010H]
        MOV imm32 0H,r2
        MOV r2,mem32 [FFFFF00CH]
        ",
    );
    let (status, stdout, stderr) = run_image(&image, &[]);
    assert_eq!(status, 0);
    assert_eq!(stdout, "");
    assert!(stderr.contains("host breakpoint stop at EIP"));
    assert!(stderr.contains("after 2 retired instruction(s)"));

    let image = assemble("MOV imm32 0H,r1\nNOP\n");
    let (status, stdout, stderr) = run_image(&image, &["--break", "0"]);
    assert_eq!(status, 0);
    assert_eq!(stdout, "");
    assert!(stderr.contains("host breakpoint at address 00000000H after 0 retired"));
}

#[test]
fn fatal_runtime_errors_exit_one_and_keep_stdout_clean() {
    let (status, stdout, stderr) = run_image(&[0xC1], &[]);
    assert_eq!(status, 1);
    assert_eq!(stdout, "");
    assert!(stderr.contains("fatal: undeliverable architectural exception vector=1"));
    assert!(stderr.contains("EIP=00000000H"));
    assert!(stderr.contains("after 0 retired instruction(s)"));

    let image = assemble("MOV mem32 [FFFFF008H],r1");
    let (status, stdout, stderr) = run_image(&image, &[]);
    assert_eq!(status, 1);
    assert_eq!(stdout, "");
    assert!(stderr.contains("bus error on read at FFFFF008H (4 byte(s))"));
}

#[test]
fn command_line_and_loading_errors_exit_two() {
    let (status, _, stderr) = run_raw(&[]);
    assert_eq!(status, 2);
    assert!(stderr.contains("missing IMAGE.bin"));

    let image = assemble("NOP");
    let (status, _, stderr) = run_image(&image, &["--memory-size", "4097"]);
    assert_eq!(status, 2);
    assert!(stderr.contains("not a multiple of 4096 bytes"));

    let (status, _, stderr) = run_image(&image, &["--unknown"]);
    assert_eq!(status, 2);
    assert!(stderr.contains("unknown option"));

    let (status, _, stderr) = run_image(&image, &["--max-steps", "1"]);
    assert_eq!(status, 2);
    assert!(stderr.contains("unknown option \"--max-steps\""));

    let large = vec![0u8; 16];
    let (status, _, stderr) =
        run_image(&large, &["--memory-size", "4096", "--load-address", "4088"]);
    assert_eq!(status, 2);
    assert!(stderr.contains("outside installed RAM"));

    let (status, _, stderr) = run_raw(&["C:\\definitely-missing-neocisc32-image.bin"]);
    assert_eq!(status, 2);
    assert!(stderr.contains("cannot read"));
}

#[test]
fn timer_ticks_per_step_drives_a_guest_timer_interrupt_handler() {
    let image = assemble(
        "\
        LEA [EIP+handler],r1
        STCR r1,imm32 10040H
        STCR imm32 1H,imm32 10041H
        STCR imm32 0H,imm32 24H
        STCR imm32 2H,imm32 25H
        STCR imm32 00002005H,imm32 26H
        STCR imm32 10H,imm32 20H
    wait:
        JMP wait
    handler:
        MOV imm32 0H,r1
        MOV r1,mem32 [FFFFF00CH]
        ",
    );
    let (status, stdout, stderr) = run_image(&image, &["--timer-ticks-per-step=1"]);
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stdout, "");
    assert!(stderr.contains("guest shutdown with code 0"));
    assert!(stderr.contains("after "));
}

#[test]
fn trace_dump_help_and_equals_options_are_deterministic() {
    let image = assemble(
        "\
        MOV imm32 1H,r1
        MOV imm32 0H,r2
        MOV r2,mem32 [FFFFF00CH]
        ",
    );
    let (status, stdout, stderr) = run_image(
        &image,
        &[
            "--load-address=0x100",
            "--entry=0x100",
            "--memory-size=0x2000",
            "--trace",
            "--dump-state",
        ],
    );
    assert_eq!(status, 0);
    assert_eq!(stdout, "");
    assert!(stderr.contains("trace: EIP=00000100H retired=1 outcome=retired EIP=00000107H"));
    assert!(stderr.contains("state: EIP=00000117H EFLAGS=00000000H"));
    assert!(stderr.contains("r01=00000001H"));
    assert!(
        stderr.contains("privileged: CPL=0 GIE=0 PE=0 RET_CPL=0 SAVED_GIE=0 DBG_EN=0 SIMD_EN=0")
    );
    assert!(stderr.contains("guest shutdown with code 0 after 3 retired instruction(s)"));

    let (status, stdout, stderr) = run_raw(&["--help"]);
    assert_eq!(status, 0);
    assert!(stdout.contains("Usage: neocisc32-emulator"));
    assert!(stdout.contains("--memory-size"));
    assert!(!stdout.contains("--max-steps"));
    assert_eq!(stderr, "");

    let (status, stdout, stderr) = run_raw(&["--version"]);
    assert_eq!(status, 0);
    assert_eq!(
        stdout.trim(),
        format!("neocisc32-emulator {}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(stderr, "");
}
