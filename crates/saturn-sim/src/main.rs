//! Runs a program for the HP 48 in the simulator and prints what it outputs.

use std::process::ExitCode;

use saturn_sim::hp48::{Outcome, object, run};

/// Of an HP 48G. Cycle counts are not checked against hardware yet.
const CYCLES_PER_SECOND: f64 = 4e6;

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<(), String> {
    let path = std::env::args().nth(1).ok_or("usage: saturn-sim FILE")?;
    let file = std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let run = run(&object(&file)?, 0x81001, 4_000_000_000).map_err(|e| format!("{e:?}"))?;
    match run.outcome {
        Outcome::Output(text) => println!("{text}"),
        Outcome::NoMemory => return Err("Insufficient Memory".into()),
    }
    let seconds = run.cycles as f64 / CYCLES_PER_SECOND;
    eprintln!(
        "{} bytes, {} cycles, about {seconds:.1} s",
        file.len(),
        run.cycles
    );
    Ok(())
}
