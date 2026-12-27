//! Runs a program for the HP 48 in the simulator and prints what it outputs.
//!
//! Numbers after the file are keys to press, from 1 for A to 49 for +. That also
//! prints what is on the display at the end.
//!
//! `--push VALUE` puts something on the calculator's stack first: a number, `#1F`,
//! `(1,2)`, a list like `{ 1 2 a }`, or anything else as a string. Then this also prints what is there at the end.

use std::process::ExitCode;

use saturn_sim::hp48::{CYCLES_PER_SECOND, Event, Object, Outcome, object, run_with};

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
    let path = args
        .next()
        .ok_or("usage: saturn-sim FILE [--push VALUE]... [KEY]...")?;
    let file = std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    // One key every half second, down for half of that.
    let mut events = Vec::new();
    let mut time = 0;
    let mut stack = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--push" {
            let value = args.next().ok_or("`--push` needs a value")?;
            stack.push(parse(&value));
            continue;
        }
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
    let run = run_with(&object(&file)?, 0x81001, limit, &stack, &events, &mut look);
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
        // The usual case: only the output.
        Outcome::Output(text) if stack.is_empty() && matches!(run.stack[..], [Object::Text(_)]) => {
            println!("{text}");
        }
        Outcome::Output(_) => {
            for (level, object) in (1..=run.stack.len()).rev().zip(&run.stack) {
                println!("{level}: {}", describe(object));
            }
        }
        Outcome::NoMemory => return Err("Insufficient Memory".into()),
    }
    let seconds = run.cycles as f64 / CYCLES_PER_SECOND as f64;
    eprintln!(
        "{} bytes, {} cycles, about {seconds:.1} s",
        file.len(),
        run.cycles
    );
    if run.asleep > 0 {
        let share = 100.0 * run.asleep as f64 / run.cycles as f64;
        eprintln!("asleep for {share:.1} % of the time");
    }
    Ok(())
}

/// A number, or `#1F`, `(1,2)`, `{ 1 2 }` with spaces between the elements, or text.
fn parse(value: &str) -> Object {
    let number = |text: &str| text.trim().parse().ok().and_then(real);
    let digits = |text: &str| -> Option<Object> {
        let digits = text.trim_end_matches('h');
        let digits = u64::from_str_radix(digits, 16).ok()?;
        Some(Object::Hex(
            (0..16).map(|i| (digits >> (4 * i)) as u8 & 0xF).collect(),
        ))
    };
    let complex = |text: &str| {
        let (real, imaginary) = text.strip_suffix(')')?.split_once(',')?;
        match (number(real)?, number(imaginary)?) {
            (Object::Real(real), Object::Real(imaginary)) => Some(Object::Complex(real, imaginary)),
            _ => None,
        }
    };
    let list = |text: &str| {
        let elements = text.strip_suffix('}')?.split_whitespace();
        Some(Object::List(elements.map(parse).collect()))
    };
    number(value)
        .or_else(|| digits(value.strip_prefix('#')?))
        .or_else(|| complex(value.strip_prefix('(')?))
        .or_else(|| list(value.strip_prefix('{')?))
        .unwrap_or_else(|| Object::Text(value.as_bytes().to_vec()))
}

/// Like the calculator, but with 12 digits at most.
fn real(value: f64) -> Option<Object> {
    let text = format!("{value:.11e}");
    let (digits, exponent) = text.split_once('e')?;
    let exponent: i32 = exponent.parse().ok()?;
    if value == 0.0 || !(-499..500).contains(&exponent) {
        return (value == 0.0).then_some(Object::Real(0));
    }
    // In hexadecimal, decimal digits are what the calculator has.
    let digits: String = digits.chars().filter(char::is_ascii_digit).collect();
    let sign = if value < 0.0 { 9 } else { 0 };
    let bits = format!("{sign}{digits}{:03}", exponent.rem_euclid(1000));
    u64::from_str_radix(&bits, 16).ok().map(Object::Real)
}

fn describe(object: &Object) -> String {
    match object {
        Object::Real(bits) => {
            let text = format!("{bits:016x}");
            let exponent: i32 = text[13..].parse().unwrap_or(0);
            let exponent = exponent - if exponent >= 500 { 1000 } else { 0 };
            let sign = if text.starts_with('0') { "" } else { "-" };
            let number = format!("{sign}{}.{}e{exponent}", &text[1..2], &text[2..13]);
            number.parse::<f64>().map_or(number, |n| n.to_string())
        }
        Object::Complex(real, imaginary) => {
            let [real, imaginary] = [real, imaginary].map(|bits| describe(&Object::Real(*bits)));
            format!("({real},{imaginary})")
        }
        Object::Hex(digits) => {
            let digits = digits.iter().rev().map(|digit| format!("{digit:X}"));
            let digits: String = digits.collect();
            let short = digits.trim_start_matches('0');
            format!("#{}h", if short.is_empty() { "0" } else { short })
        }
        Object::List(elements) => {
            let elements: Vec<_> = elements.iter().map(describe).collect();
            format!("{{ {} }}", elements.join(" "))
        }
        Object::Text(text) => format!("{:?}", String::from_utf8_lossy(text)),
        Object::Other(prolog) => format!("an object of type {prolog:05X}"),
    }
}
