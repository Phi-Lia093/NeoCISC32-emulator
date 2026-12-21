use std::env;
use std::fs;
use std::io::{self, Write};
use std::process::ExitCode;

use neocisc32_emu::{
    Emulator, EmulatorConfig, FatalReason, HostConsole, StepOutcome, StopReason,
    DEFAULT_MEMORY_SIZE,
};

const PROGRAM: &str = "neocisc32-emulator";
const VERSION: &str = env!("CARGO_PKG_VERSION");

struct StdoutConsole;

impl HostConsole for StdoutConsole {
    fn write_byte(&mut self, byte: u8) {
        let stdout = io::stdout();
        let mut output = stdout.lock();
        let _ = output.write_all(&[byte]);
    }
}

#[derive(Debug)]
struct Options {
    image: Option<String>,
    load_address: u32,
    entry: Option<u32>,
    memory_size: u32,
    breakpoints: Vec<u32>,
    timer_ticks_per_step: u64,
    trace: bool,
    dump_state: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            image: None,
            load_address: 0,
            entry: None,
            memory_size: DEFAULT_MEMORY_SIZE,
            breakpoints: Vec::new(),
            timer_ticks_per_step: 0,
            trace: false,
            dump_state: false,
        }
    }
}

enum ParseResult {
    Run(Options),
    Help,
    Version,
}

fn usage() -> &'static str {
    "Usage: neocisc32-emulator [options] IMAGE.bin

Run a flat NeoCISC32 v1.0.0 image.

Options:
  --load-address ADDR     Physical address for the image (default 0)
  --entry ADDR            Initial EIP (default: load address)
  --memory-size BYTES     Installed RAM size (default 67108864)
  --break ADDR            Host breakpoint; stop before fetching there (repeatable)
  --timer-ticks-per-step N
                          Timer ticks after each retired instruction (default 0)
  --trace                 Trace step boundaries to standard error
  --dump-state            Print final architectural state to standard error
  --version               Print the version
  -h, --help              Print this help

Address and size values accept decimal, 0x-prefixed hexadecimal, or hexadecimal
with a trailing H. Guest console output is written to standard output. There
is no instruction-count limit; execution continues until the guest requests
shutdown or a host breakpoint stop, an address breakpoint is hit, or a fatal
condition occurs.
"
}

fn parse_unsigned(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        if hex.is_empty() {
            return None;
        }
        return u64::from_str_radix(hex, 16).ok();
    }
    if let Some(hex) = text.strip_suffix('H').or_else(|| text.strip_suffix('h')) {
        if hex.is_empty() {
            return None;
        }
        return u64::from_str_radix(hex, 16).ok();
    }
    text.parse::<u64>().ok()
}

fn parse_arguments() -> Result<ParseResult, String> {
    let mut options = Options::default();
    let mut arguments = env::args().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == "-h" || argument == "--help" {
            return Ok(ParseResult::Help);
        }
        if argument == "--version" {
            return Ok(ParseResult::Version);
        }
        if argument == "--trace" {
            options.trace = true;
            continue;
        }
        if argument == "--dump-state" {
            options.dump_state = true;
            continue;
        }
        if !argument.starts_with('-') || argument == "-" {
            if options.image.is_some() {
                return Err(format!("unexpected extra image argument {argument:?}"));
            }
            options.image = Some(argument);
            continue;
        }

        let (name, inline_value) = match argument.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (argument.as_str(), None),
        };
        let needs_value = matches!(
            name,
            "--load-address" | "--entry" | "--memory-size" | "--break" | "--timer-ticks-per-step"
        );
        if !needs_value {
            return Err(format!("unknown option {argument:?}"));
        }
        let value = match inline_value {
            Some(value) => value,
            None => arguments
                .next()
                .ok_or_else(|| format!("option {name} needs a value"))?,
        };
        let parsed = parse_unsigned(&value)
            .ok_or_else(|| format!("invalid numeric value {value:?} for {name}"))?;
        if name == "--timer-ticks-per-step" {
            options.timer_ticks_per_step = parsed;
            continue;
        }
        let parsed = u32::try_from(parsed)
            .map_err(|_| format!("numeric value {value:?} for {name} is too large"))?;
        match name {
            "--load-address" => options.load_address = parsed,
            "--entry" => options.entry = Some(parsed),
            "--memory-size" => options.memory_size = parsed,
            "--break" => options.breakpoints.push(parsed),
            _ => unreachable!(),
        }
    }
    if options.image.is_none() {
        return Err("missing IMAGE.bin".to_owned());
    }
    Ok(ParseResult::Run(options))
}

fn describe_stop(reason: &StopReason, retired: u64, eip: u32) -> String {
    match reason {
        StopReason::Shutdown { code } => {
            format!("guest shutdown with code {code} after {retired} retired instruction(s)")
        }
        StopReason::HostBreakpoint => {
            format!("host breakpoint stop at EIP {eip:08X}H after {retired} retired instruction(s)")
        }
        StopReason::AddressBreakpoint { address } => format!(
            "host breakpoint at address {address:08X}H after {retired} retired instruction(s)"
        ),
    }
}

fn describe_fatal(reason: &FatalReason, retired: u64, eip: u32) -> String {
    format!("fatal: {reason}; EIP={eip:08X}H; after {retired} retired instruction(s)")
}

fn dump_state(emulator: &Emulator<StdoutConsole>) {
    let state = emulator.state();
    eprintln!(
        "state: EIP={:08X}H EFLAGS={:08X}H CF={} PF={} ZF={} SF={} OF={}",
        state.eip,
        state.eflags,
        u8::from(state.flag(neocisc32_emu::CF)),
        u8::from(state.flag(neocisc32_emu::PF)),
        u8::from(state.flag(neocisc32_emu::ZF)),
        u8::from(state.flag(neocisc32_emu::SF)),
        u8::from(state.flag(neocisc32_emu::OF)),
    );
    for row in 0..8 {
        let mut line = String::new();
        for column in 0..4 {
            let index = row * 4 + column;
            if column > 0 {
                line.push(' ');
            }
            line.push_str(&format!("r{index:02}={:08X}H", state.gpr[index]));
        }
        eprintln!("{line}");
    }
    eprintln!(
        "privileged: CPL={} GIE={} PE={} RET_CPL={} SAVED_GIE={} DBG_EN={} SIMD_EN={}",
        state.cpl,
        u8::from(state.gie),
        u8::from(state.pe),
        state.ret_cpl,
        u8::from(state.saved_gie),
        u8::from(state.dbg_en),
        u8::from(state.simd_en),
    );
    eprintln!(
        "trap: EIP={:08X}H CAUSE={:08X}H PF_ADDR={:08X}H",
        state.trap_eip, state.trap_cause, state.pf_addr
    );
    eprintln!(
        "timer: COUNT={:08X}H COMPARE={:08X}H CTRL={:08X}H PT_BASE={:08X}H",
        state.timer_count, state.timer_compare, state.timer_ctrl, state.pt_base
    );
    eprintln!(
        "debug: CTRL={:08X}H STATUS={:08X}H",
        state.dbg_ctrl, state.dbg_status
    );
    eprintln!(
        "vector: VFP_CSR={:08X}H VMASK={:016X}{:016X}{:016X}{:016X}",
        state.vfp_csr, state.vmask[0], state.vmask[1], state.vmask[2], state.vmask[3]
    );
}

fn run(options: Options) -> ExitCode {
    let memory_size = options.memory_size;
    let entry = options.entry.unwrap_or(options.load_address);
    let config = EmulatorConfig { memory_size, entry };
    let image_path = options.image.expect("argument parser requires an image");
    let image = match fs::read(&image_path) {
        Ok(image) => image,
        Err(error) => {
            eprintln!("{PROGRAM}: error: cannot read {image_path:?}: {error}");
            return ExitCode::from(2);
        }
    };
    let mut emulator = match Emulator::with_host(config, StdoutConsole) {
        Ok(emulator) => emulator,
        Err(error) => {
            eprintln!("{PROGRAM}: error: {error}");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = emulator.load_image(options.load_address, &image) {
        eprintln!("{PROGRAM}: error: {error}");
        return ExitCode::from(2);
    }
    for address in options.breakpoints {
        emulator.add_breakpoint(address);
    }

    loop {
        let before_eip = emulator.state().eip;
        let outcome = emulator.step();
        let retired = emulator.instructions_retired();
        if options.trace {
            eprintln!(
                "trace: EIP={before_eip:08X}H retired={retired} outcome={}",
                describe_outcome(&outcome, &emulator)
            );
        }
        match &outcome {
            StepOutcome::Retired => {
                if options.timer_ticks_per_step > 0 {
                    emulator.tick_timer(options.timer_ticks_per_step);
                }
            }
            StepOutcome::Stopped(reason) => {
                if options.dump_state {
                    dump_state(&emulator);
                }
                eprintln!(
                    "{PROGRAM}: {}",
                    describe_stop(reason, retired, emulator.state().eip)
                );
                return ExitCode::SUCCESS;
            }
            StepOutcome::Fatal(reason) => {
                if options.dump_state {
                    dump_state(&emulator);
                }
                eprintln!(
                    "{PROGRAM}: {}",
                    describe_fatal(reason, retired, emulator.state().eip)
                );
                return ExitCode::from(1);
            }
            StepOutcome::TrapDelivered(_) | StepOutcome::InterruptDelivered { .. } => {}
        }
    }
}

fn describe_outcome(outcome: &StepOutcome, emulator: &Emulator<StdoutConsole>) -> String {
    match outcome {
        StepOutcome::Retired => {
            format!("retired EIP={:08X}H", emulator.state().eip)
        }
        StepOutcome::Stopped(reason) => format!("{reason:?}"),
        StepOutcome::Fatal(reason) => format!("{reason}"),
        StepOutcome::TrapDelivered(info) => format!("trap {}", info.vector),
        StepOutcome::InterruptDelivered { vector } => format!("interrupt {vector}"),
    }
}

fn main() -> ExitCode {
    let arguments = match parse_arguments() {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("{PROGRAM}: error: {error}");
            eprintln!("Run '{PROGRAM} --help' for usage.");
            return ExitCode::from(2);
        }
    };
    match arguments {
        ParseResult::Help => {
            print!("{}", usage());
            ExitCode::SUCCESS
        }
        ParseResult::Version => {
            println!("{PROGRAM} {VERSION}");
            ExitCode::SUCCESS
        }
        ParseResult::Run(options) => run(options),
    }
}
