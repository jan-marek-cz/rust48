//! Turns assembly sources into one image that holds only reachable functions.

use std::collections::{BTreeMap, HashMap, HashSet};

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
    /// A branch or constant that refers to a label or symbol, plus an offset
    /// in nibbles.
    Ref(&'a str, &'a str, u32),
    Data(Vec<u8>),
    Zeros(u32),
    /// A 32-bit byte address, as Rust pointers are: symbol, and offset in bytes.
    Pointer(&'a str, u32),
}

/// A function or a data object.
struct Function<'a> {
    name: &'a str,
    /// Which unit it is from. Local symbols are only visible there.
    source: usize,
    global: bool,
    /// In nibbles.
    align: u32,
    items: Vec<(usize, Item<'a>)>,
    unsupported: Option<&'a str>,
}

/// All functions by name. Local ones are only found from their own source.
struct Scope<'a> {
    global: HashMap<&'a str, usize>,
    local: HashMap<(usize, &'a str), usize>,
}

impl<'a> Scope<'a> {
    fn new(functions: &[Function<'a>]) -> Result<Self, String> {
        let mut scope = Scope {
            global: HashMap::new(),
            local: HashMap::new(),
        };
        for (index, function) in functions.iter().enumerate() {
            let old = if function.global {
                scope.global.insert(function.name, index)
            } else {
                scope.local.insert((function.source, function.name), index)
            };
            if old.is_some() {
                return Err(format!("duplicate symbol {}", function.name));
            }
        }
        Ok(scope)
    }

    fn find(&self, source: usize, name: &str) -> Option<usize> {
        self.local
            .get(&(source, name))
            .or_else(|| self.global.get(name))
            .copied()
    }
}

/// Links everything reachable from `entries`, which must be global, placed from
/// address `origin` on.
pub fn link(sources: &[&str], entries: &[&str], origin: u32) -> Result<Program, String> {
    let mut functions = Vec::new();
    let mut unit = 0;
    for source in sources {
        unit += 1;
        parse(&mut unit, source, &mut functions)?;
    }
    let scope = Scope::new(&functions)?;

    // Reachability, keeping who asked for what for error messages.
    let mut chosen = Vec::new();
    let mut seen = HashSet::new();
    let entry = |name: &&str| {
        (
            scope.global.get(*name).copied(),
            name.to_string(),
            "the entry",
        )
    };
    let mut wanted: Vec<_> = entries.iter().rev().map(entry).collect();
    while let Some((index, name, from)) = wanted.pop() {
        let index =
            index.ok_or_else(|| format!("undefined symbol {name}, referenced by {from}"))?;
        if !seen.insert(index) {
            continue;
        }
        let function = &functions[index];
        if let Some(reason) = function.unsupported {
            return Err(format!(
                "{name}, referenced by {from}, is not supported: {reason}"
            ));
        }
        chosen.push(index);
        for target in function.items.iter().filter_map(|(_, item)| item.target()) {
            if !function.has_label(target) {
                let found = scope.find(function.source, target);
                wanted.push((found, target.to_owned(), function.name));
            }
        }
    }

    let mut addresses = HashMap::new();
    let mut address = origin;
    for &index in &chosen {
        address = address.next_multiple_of(functions[index].align);
        addresses.insert(index, address);
        address += functions[index]
            .items
            .iter()
            .map(|(_, i)| i.len())
            .sum::<Result<u32, _>>()?;
    }
    if address > 1 << 20 {
        return Err("program does not fit the address space".into());
    }

    let mut nibbles = Vec::new();
    for index in &chosen {
        let function = &functions[*index];
        nibbles.resize((addresses[index] - origin) as usize, 0);
        let find = |name: &str| addresses[&scope.find(function.source, name).expect("reachable")];
        function.emit(origin, addresses[index], find, &mut nibbles)?;
    }
    let globals = chosen.iter().filter(|index| functions[**index].global);
    let symbols = globals
        .map(|i| (functions[*i].name.to_owned(), addresses[i]))
        .collect();
    Ok(Program {
        origin,
        nibbles,
        symbols,
    })
}

fn parse<'a>(
    unit: &mut usize,
    source: &'a str,
    functions: &mut Vec<Function<'a>>,
) -> Result<(), String> {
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
        if word == ".unit" {
            *unit += 1;
            continue;
        }
        if matches!(word, ".global" | ".local") {
            functions.push(Function {
                name: rest,
                source: *unit,
                global: word == ".global",
                // Function pointers hold byte addresses.
                align: 2,
                items: vec![],
                unsupported: None,
            });
            continue;
        }
        let function = functions
            .last_mut()
            .filter(|f| f.source == *unit && f.unsupported.is_none())
            .ok_or_else(|| format!("line {number}: code outside of a function"))?;
        if word == ".unsupported" {
            function.unsupported = Some(rest);
            continue;
        }
        let bad = || format!("line {number}: bad operand: {line}");
        if word == ".align" {
            let bytes = rest.parse().ok().filter(|n: &u32| n.is_power_of_two());
            function.align = 2 * bytes.ok_or_else(bad)?;
            continue;
        }
        let item = if let Some(label) = line.strip_suffix(':') {
            Item::Label(label)
        } else if is_yes {
            Item::Yes((word == "GOYES").then_some(rest))
        } else if word == "NIBHEX" {
            let digits = rest.chars().map(|c| c.to_digit(16).map(|d| d as u8));
            Item::Data(digits.collect::<Option<_>>().ok_or_else(bad)?)
        } else if word == "BSS" {
            Item::Zeros(rest.parse().map_err(|_| bad())?)
        } else if word == ".pointer" {
            let (symbol, offset) = split_offset(rest);
            Item::Pointer(symbol, offset)
        } else {
            match parse_inst(line) {
                Ok(inst) => {
                    after_test = inst.is_test();
                    Item::Inst(inst)
                }
                // Not a plain instruction: perhaps one with a symbol operand.
                Err(_) if !rest.is_empty() && reference(word, 0, 0).is_ok() => {
                    let (symbol, offset) = split_offset(rest);
                    Item::Ref(word, symbol, offset)
                }
                Err(e) => return Err(format!("line {number}: {e}")),
            }
        };
        function.items.push((number, item));
    }
    if after_test {
        return Err("a test is the last line of the source".into());
    }
    Ok(())
}

/// Splits `symbol+123`.
fn split_offset(text: &str) -> (&str, u32) {
    let split = text
        .rsplit_once('+')
        .and_then(|(name, n)| Some((name, n.parse().ok()?)));
    split.unwrap_or((text, 0))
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
            Item::Ref(_, target, _) | Item::Pointer(target, _) => Some(target),
            Item::Label(_) | Item::Inst(_) | Item::Data(_) | Item::Zeros(_) => None,
        }
    }

    fn len(&self) -> Result<u32, String> {
        Ok(match self {
            Item::Label(_) => 0,
            Item::Inst(inst) => inst.encode().len() as u32,
            Item::Yes(_) => 2,
            Item::Data(data) => data.len() as u32,
            Item::Zeros(n) => *n,
            Item::Pointer(..) => 8,
            Item::Ref(mnemonic, ..) => reference(mnemonic, 0, 0)?.encode().len() as u32,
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
        start: u32,
        find_symbol: impl Fn(&str) -> u32,
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let mut labels = HashMap::new();
        let mut address = start;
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
        let find = |name: &str| {
            labels
                .get(name)
                .copied()
                .unwrap_or_else(|| find_symbol(name))
        };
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
                Item::Ref(mnemonic, target, offset) => {
                    let to = find(target) + offset;
                    out.extend(reference(mnemonic, at, to).map_err(context)?.encode());
                }
                Item::Data(data) => out.extend(data),
                Item::Zeros(n) => out.resize(out.len() + *n as usize, 0),
                Item::Pointer(target, offset) => {
                    let to = find(target);
                    if to % 2 != 0 {
                        return Err(context(format!("{target} is not at a byte address")));
                    }
                    let to = to / 2 + offset;
                    out.extend((0..8).map(|i| (to >> (4 * i)) as u8 & 0xF));
                }
            }
        }
        Ok(())
    }
}
