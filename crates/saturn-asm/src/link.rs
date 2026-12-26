//! Turns assembly sources into one image that holds only reachable functions.

use std::collections::{BTreeMap, HashMap};

use crate::{Inst, parse_inst};

/// Linked code, one nibble per element.
#[derive(Debug)]
pub struct Program {
    pub origin: u32,
    pub nibbles: Vec<u8>,
    /// Nibble addresses of the global symbols that were linked in.
    pub symbols: BTreeMap<String, u32>,
}

enum Item<'a> {
    Label(&'a str),
    Inst(Inst),
    /// The offset after a test; `None` is RTNYES.
    Yes(Option<&'a str>),
    /// A branch or constant that refers to a label or symbol.
    Ref(&'a str, &'a str),
}

struct Function<'a> {
    name: &'a str,
    items: Vec<(usize, Item<'a>)>,
    unsupported: Option<&'a str>,
}

/// Links everything reachable from `entries`, placed from address `origin` on.
pub fn link(sources: &[&str], entries: &[&str], origin: u32) -> Result<Program, String> {
    let mut functions = Vec::new();
    for source in sources {
        parse(source, &mut functions)?;
    }
    let mut by_name = HashMap::new();
    for function in &functions {
        if by_name.insert(function.name, function).is_some() {
            return Err(format!("duplicate symbol {}", function.name));
        }
    }

    // Reachability. `chosen` doubles as the work list; keep who asked for what.
    let mut chosen: Vec<&Function> = Vec::new();
    let mut wanted: Vec<(&str, &str)> = entries.iter().rev().map(|e| (*e, "the entry")).collect();
    while let Some((name, from)) = wanted.pop() {
        if chosen.iter().any(|f| f.name == name) {
            continue;
        }
        let function = by_name
            .get(name)
            .ok_or_else(|| format!("undefined symbol {name}, referenced by {from}"))?;
        if let Some(reason) = function.unsupported {
            return Err(format!(
                "{name}, referenced by {from}, is not supported: {reason}"
            ));
        }
        chosen.push(function);
        for target in function.items.iter().filter_map(|(_, item)| item.target()) {
            if !function.has_label(target) {
                wanted.push((target, name));
            }
        }
    }

    let mut symbols = BTreeMap::new();
    let mut address = origin;
    for function in &chosen {
        // Function pointers hold byte addresses, so functions start on one.
        address += address % 2;
        symbols.insert(function.name.to_owned(), address);
        address += function
            .items
            .iter()
            .map(|(_, i)| i.len())
            .sum::<Result<u32, _>>()?;
    }
    if address > 1 << 20 {
        return Err("program does not fit the address space".into());
    }

    let mut nibbles = Vec::new();
    for function in &chosen {
        nibbles.resize((symbols[function.name] - origin) as usize, 0);
        function.emit(origin, &symbols, &mut nibbles)?;
    }
    Ok(Program {
        origin,
        nibbles,
        symbols,
    })
}

fn parse<'a>(source: &'a str, functions: &mut Vec<Function<'a>>) -> Result<(), String> {
    let mut after_test = false;
    for (index, line) in source.lines().enumerate() {
        let number = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let is_yes = matches!(word, "GOYES" | "RTNYES");
        if after_test != is_yes {
            return Err(format!(
                "line {number}: a test and GOYES/RTNYES must be used together"
            ));
        }
        after_test = false;
        if word == ".global" {
            functions.push(Function {
                name: rest,
                items: vec![],
                unsupported: None,
            });
            continue;
        }
        if word == ".unsupported" {
            let (name, reason) = rest.split_once(' ').unwrap_or((rest, "no reason given"));
            functions.push(Function {
                name,
                items: vec![],
                unsupported: Some(reason),
            });
            continue;
        }
        let item = if let Some(label) = line.strip_suffix(':') {
            Item::Label(label)
        } else if is_yes {
            Item::Yes((word == "GOYES").then_some(rest))
        } else {
            match parse_inst(line) {
                Ok(inst) => {
                    after_test = inst.is_test();
                    Item::Inst(inst)
                }
                // Not a plain instruction: perhaps one with a symbol operand.
                Err(_) if !rest.is_empty() && reference(word, 0, 0).is_ok() => {
                    Item::Ref(word, rest)
                }
                Err(e) => return Err(format!("line {number}: {e}")),
            }
        };
        let function = functions
            .last_mut()
            .filter(|f| f.unsupported.is_none())
            .ok_or_else(|| format!("line {number}: code outside of a function"))?;
        function.items.push((number, item));
    }
    if after_test {
        return Err("a test is the last line of the source".into());
    }
    Ok(())
}

/// Builds the instruction `mnemonic` at address `at` that refers to `to`.
fn reference(mnemonic: &str, at: u32, to: u32) -> Result<Inst, String> {
    let make = match mnemonic {
        "GOC" => Inst::Goc,
        "GONC" => Inst::Gonc,
        "GOTO" => Inst::Goto,
        "GOLONG" => Inst::Golong,
        "GOSUB" => Inst::Gosub,
        "GOSUBL" => Inst::Gosubl,
        _ => return parse_inst(&format!("{mnemonic} #{to:X}")),
    };
    let (base, nibs) = make(0).branch_base().expect("a relative branch");
    Ok(make(offset(at + base, to, nibs)?))
}

fn offset(base: u32, to: u32, nibs: u32) -> Result<i32, String> {
    let offset = to as i32 - base as i32;
    let limit = 1 << (4 * nibs - 1);
    if !(-limit..limit).contains(&offset) {
        return Err(format!("branch out of range: {offset}"));
    }
    Ok(offset)
}

impl<'a> Item<'a> {
    fn target(&self) -> Option<&'a str> {
        match self {
            Item::Yes(target) => *target,
            Item::Ref(_, target) => Some(target),
            Item::Label(_) | Item::Inst(_) => None,
        }
    }

    fn len(&self) -> Result<u32, String> {
        Ok(match self {
            Item::Label(_) => 0,
            Item::Inst(inst) => inst.encode().len() as u32,
            Item::Yes(_) => 2,
            Item::Ref(mnemonic, _) => reference(mnemonic, 0, 0)?.encode().len() as u32,
        })
    }
}

impl Function<'_> {
    fn has_label(&self, name: &str) -> bool {
        self.items
            .iter()
            .any(|(_, i)| matches!(i, Item::Label(l) if *l == name))
    }

    fn emit(
        &self,
        origin: u32,
        symbols: &BTreeMap<String, u32>,
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let mut labels = HashMap::new();
        let mut address = symbols[self.name];
        for (line, item) in &self.items {
            if let Item::Label(name) = item
                && labels.insert(*name, address).is_some()
            {
                return Err(format!(
                    "{}: line {line}: duplicate label {name}",
                    self.name
                ));
            }
            address += item.len()?;
        }
        let find = |name: &str| labels.get(name).copied().unwrap_or_else(|| symbols[name]);
        for (line, item) in &self.items {
            let at = origin + out.len() as u32;
            let context = |e| format!("{}: line {line}: {e}", self.name);
            match item {
                Item::Label(_) => {}
                Item::Inst(inst) => out.extend(inst.encode()),
                Item::Yes(target) => {
                    let offset = match target {
                        // An offset of 0 means RTNYES, so it cannot be a jump.
                        Some(t) if find(t) == at => {
                            return Err(context("GOYES to its own offset".into()));
                        }
                        Some(t) => offset(at, find(t), 2).map_err(context)?,
                        None => 0,
                    };
                    out.extend([offset as u8 & 0xF, (offset >> 4) as u8 & 0xF]);
                }
                Item::Ref(mnemonic, target) => {
                    out.extend(
                        reference(mnemonic, at, find(target))
                            .map_err(context)?
                            .encode(),
                    );
                }
            }
        }
        Ok(())
    }
}
