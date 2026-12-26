//! Instruction syntax.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::{Alu, Cond, Inst, Ptr, Reg, Size};

/// Everything without a numeric operand, including HP's aliases.
static BY_TEXT: LazyLock<HashMap<String, Inst>> = LazyLock::new(|| {
    let mut map = HashMap::new();
    for inst in Inst::enumerate() {
        map.insert(inst.to_string(), inst);
        let alias = match inst {
            Inst::Alu(op, f) => match op {
                Alu::Add(d, s) => Some(format!("{d:?}={s:?}+{d:?} {f:?}")),
                Alu::And(d, s) => Some(format!("{d:?}={s:?}&{d:?} {f:?}")),
                Alu::Or(d, s) => Some(format!("{d:?}={s:?}!{d:?} {f:?}")),
                Alu::Swap(a, b) => Some(format!("{b:?}{a:?}EX {f:?}")),
                _ => None,
            },
            Inst::Test(cond, f) => {
                let swapped = match cond {
                    Cond::Eq(a, b) => Some(Cond::Eq(b, a)),
                    Cond::Ne(a, b) => Some(Cond::Ne(b, a)),
                    Cond::Gt(a, b) => Some(Cond::Lt(b, a)),
                    Cond::Lt(a, b) => Some(Cond::Gt(b, a)),
                    Cond::Ge(a, b) => Some(Cond::Le(b, a)),
                    Cond::Le(a, b) => Some(Cond::Ge(b, a)),
                    Cond::IsZero(_) | Cond::NonZero(_) => None,
                };
                swapped.map(|c| format!("{c} {f:?}"))
            }
            _ => None,
        };
        map.extend(alias.map(|text| (text, inst)));
    }
    map.insert("C=C+P+1".into(), Inst::AddPPlus1);
    map.insert("RTNC".into(), Inst::Goc(0));
    map.insert("RTNNC".into(), Inst::Gonc(0));
    map
});

/// Decimal, or hexadecimal after `#`.
pub fn parse_number(text: &str) -> Option<u64> {
    match text.strip_prefix('#') {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Parses one instruction. Branches to labels are handled by the linker.
pub fn parse_inst(text: &str) -> Result<Inst, String> {
    let mut words = text.split_whitespace();
    let mnemonic = words.next().ok_or("missing instruction")?;
    let operand = words.next();
    if words.next().is_some() {
        return Err(format!("too many operands: {text}"));
    }
    let full = operand.map_or(mnemonic.to_owned(), |op| format!("{mnemonic} {op}"));
    if let Some(inst) = BY_TEXT.get(&full) {
        return Ok(*inst);
    }
    let unknown = || format!("unknown instruction: {full}");
    let operand = operand.ok_or_else(unknown)?;

    if let Some((ptr, reg, load)) = transfer(mnemonic) {
        let field = crate::Field::ALL
            .into_iter()
            .find(|f| format!("{f:?}") == operand);
        let nibs = operand.parse().ok().filter(|n| (1..=16).contains(n));
        let size = field.map(Size::Field).or(nibs.map(Size::Nibs));
        let size = size.ok_or_else(|| format!("bad size: {full}"))?;
        return Ok(if load {
            Inst::Load(reg, ptr, size)
        } else {
            Inst::Store(ptr, reg, size)
        });
    }

    let value = parse_number(operand).ok_or_else(unknown)?;
    if let Some((target, width)) = mnemonic.strip_suffix(')').and_then(|m| m.split_once('(')) {
        let width: u8 = width.parse().map_err(|_| unknown())?;
        let fits = width >= 16 || value >> (4 * width) == 0;
        if !fits {
            return Err(format!("constant too large: {full}"));
        }
        return match (target, width) {
            ("LA", 1..=16) => Ok(Inst::LoadConst(Reg::A, width, value)),
            ("LC", 1..=16) => Ok(Inst::LoadConst(Reg::C, width, value)),
            ("D0=", 2 | 4 | 5) => Ok(Inst::LoadPtr(Ptr::D0, width, value as u32)),
            ("D1=", 2 | 4 | 5) => Ok(Inst::LoadPtr(Ptr::D1, width, value as u32)),
            _ => Err(unknown()),
        };
    }

    let range = |low: u64, high: u64| match value {
        v if (low..=high).contains(&v) => Ok(v as u8),
        _ => Err(format!("operand out of range: {full}")),
    };
    let absolute = || match value {
        v @ 0..=0xF_FFFF => Ok(v as u32),
        _ => Err(format!("operand out of range: {full}")),
    };
    Ok(match mnemonic {
        "D0=D0+" => Inst::AddPtr(Ptr::D0, range(1, 16)?),
        "D1=D1+" => Inst::AddPtr(Ptr::D1, range(1, 16)?),
        "D0=D0-" => Inst::SubPtr(Ptr::D0, range(1, 16)?),
        "D1=D1-" => Inst::SubPtr(Ptr::D1, range(1, 16)?),
        "P=" => Inst::SetP(range(0, 15)?),
        "C=P" => Inst::PToC(range(0, 15)?),
        "P=C" => Inst::CToP(range(0, 15)?),
        "CPEX" => Inst::SwapCP(range(0, 15)?),
        "ST=0" => Inst::ClearSt(range(0, 15)?),
        "ST=1" => Inst::SetSt(range(0, 15)?),
        "HS=0" => Inst::ClearHst(range(0, 15)?),
        "?HS=0" => Inst::TestHstClear(range(0, 15)?),
        "?P=" => Inst::TestP(range(0, 15)?),
        "?P#" => Inst::TestNotP(range(0, 15)?),
        "?ST=0" | "?ST#1" => Inst::TestStClear(range(0, 15)?),
        "?ST=1" | "?ST#0" => Inst::TestStSet(range(0, 15)?),
        "GOVLNG" => Inst::Govlng(absolute()?),
        "GOSBVL" => Inst::Gosbvl(absolute()?),
        _ => return Err(unknown()),
    })
}

/// `A=DAT0`, `DAT1=C`, ...: pointer, register, is it a load.
fn transfer(mnemonic: &str) -> Option<(Ptr, Reg, bool)> {
    let (left, right) = mnemonic.split_once('=')?;
    let ptr = |s| match s {
        "DAT0" => Some(Ptr::D0),
        "DAT1" => Some(Ptr::D1),
        _ => None,
    };
    let reg = |s| match s {
        "A" => Some(Reg::A),
        "C" => Some(Reg::C),
        _ => None,
    };
    match (ptr(left), ptr(right)) {
        (Some(p), None) => Some((p, reg(right)?, false)),
        (None, Some(p)) => Some((p, reg(left)?, true)),
        _ => None,
    }
}
