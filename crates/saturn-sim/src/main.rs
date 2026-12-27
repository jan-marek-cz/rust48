//! Runs a program for the HP 48 in the simulator and prints what it outputs.
//!
//! Numbers after the file are keys to press, from 1 for A to 49 for +. That also
//! prints what is on the display at the end.

use std::process::ExitCode;

use saturn_sim::hp48::{Event, Outcome, object, run_with_keys};

/// Of an HP 48G. Cycle counts are not checked against hardware yet.
const CYCLES_PER_SECOND: u64 = 4_000_000;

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
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: saturn-sim FILE [KEY]...")?;
    let file = std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    // One key every half second, down for half of that.
    let mut events = Vec::new();
    let mut time = 0;
    for arg in args {
        let key = arg.parse().ok().filter(|key| (1..=49).contains(key));
        let key = key.ok_or_else(|| format!("`{arg}` is not a number of a key"))?;
        for event in [Event::Press(key), Event::Release(key)] {
            time += CYCLES_PER_SECOND / 4;
            events.push((time, event));
        }
    }
    let limit = if events.is_empty() {
        1000 * CYCLES_PER_SECOND
    } else {
        time + 10 * CYCLES_PER_SECOND
    };

    let mut display = None;
    let mut look = |now: &_| display = Some(*now);
    let run = run_with_keys(&object(&file)?, 0x81001, limit, &events, &mut look);
    if let Some(display) = display.filter(|_| !events.is_empty()) {
        // Two rows per line.
        for rows in display.chunks(2) {
            let pixels = rows[0].iter().zip(&rows[1]);
            let line: String = pixels
                .map(|pixels| match pixels {
                    (false, false) => ' ',
                    (true, false) => '\u{2580}',
                    (false, true) => '\u{2584}',
                    (true, true) => '\u{2588}',
                })
                .collect();
            println!("{}", line.trim_end());
        }
    }
    let run = run.map_err(|e| format!("{e:?}"))?;
    match run.outcome {
        Outcome::Output(text) => println!("{text}"),
        Outcome::NoMemory => return Err("Insufficient Memory".into()),
    }
    let seconds = run.cycles as f64 / CYCLES_PER_SECOND as f64;
    eprintln!(
        "{} bytes, {} cycles, about {seconds:.1} s",
        file.len(),
        run.cycles
    );
    Ok(())
}
