//! Turns assembly sources into one image that holds only reachable functions.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::outline::Outliner;
use crate::{Inst, parse_inst};

/// Linked code, one nibble per element.
#[derive(Debug)]
pub struct Program {
    pub origin: u32,
    pub nibbles: Vec<u8>,
    /// Nibble addresses of the global symbols that were linked in.
    pub symbols: BTreeMap<String, u32>,
    /// What to change to run the program elsewhere, in ascending order.
    pub relocations: Vec<Relocation>,
}

/// Five nibbles that hold an address in the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Relocation {
    /// Where, in nibbles from the start of the program.
    pub at: u32,
    /// Whether it is a byte address, as in Rust pointers, or a nibble address.
    pub bytes: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Item<'a> {
    Label(&'a str),
    Inst(Inst),
    /// The offset after a test; `None` is RTNYES.
    Yes(Option<&'a str>),
    /// A branch or constant that refers to a label or symbol, plus an offset
    /// in nibbles.
    Ref(&'a str, &'a str, u32),
    /// The shortest jump or call that reaches a label or symbol.
    Flexible(Flexible, &'a str),
    /// `LC(5)` with a byte address, plus an offset in bytes.
    LoadPointer(&'a str, u32),
    Data(Vec<u8>),
    Zeros(u32),
    /// A 32-bit byte address, as Rust pointers are: symbol, and offset in bytes.
    Pointer(&'a str, u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Flexible {
    Jump,
    Call,
    /// A jump if the test holds.
    Branch(Inst),
    /// A jump if carry has this value.
    BranchCarry(bool),
}

impl Flexible {
    /// Whether a form contains the address, not the distance to it. It is at the
    /// end then.
    fn is_absolute(self, form: usize) -> bool {
        match self {
            Flexible::Call => form == 2,
            _ => form == 3,
        }
    }

    /// The code for one of the possible forms, which get longer and reach
    /// further. Fails if this one does not reach, or does not exist.
    fn encode(self, form: usize, at: u32, to: u32) -> Result<Vec<u8>, String> {
        let long = |mnemonics: &[&str], form: usize, at| {
            let mnemonic = mnemonics.get(form).ok_or("no jump is long enough")?;
            Ok(reference(mnemonic, at, to)?.encode())
        };
        let jump = ["GOTO", "GOLONG", "GOVLNG"];
        match self {
            Flexible::Jump if form == 0 && at == to => Ok(vec![]),
            Flexible::Jump if form == 0 => Err("not the next instruction".into()),
            Flexible::Jump => long(&jump, form - 1, at),
            Flexible::Call => long(&["GOSUB", "GOSUBL", "GOSBVL"], form, at),
            Flexible::Branch(test) if form == 0 => {
                let mut code = test.encode();
                let at = at + code.len() as u32;
                let offset = offset(at, to, 2)?;
                code.extend([offset as u8 & 0xF, (offset >> 4) as u8 & 0xF]);
                Ok(code)
            }
            Flexible::BranchCarry(carry) => {
                let short = |carry| if carry { "GOC" } else { "GONC" };
                if form == 0 {
                    return Ok(reference(short(carry), at, to)?.encode());
                }
                let jump = long(&jump, form - 1, at + 3)?;
                let after = at + 3 + jump.len() as u32;
                let mut code = reference(short(!carry), at, after)?.encode();
                code.extend(jump);
                Ok(code)
            }
            Flexible::Branch(test) => {
                // Skip the jump if the test does not hold.
                let test = test.opposite().ok_or("a test without an opposite")?;
                let mut code = test.encode();
                let jump = long(&jump, form - 1, at + code.len() as u32 + 2)?;
                code.extend([jump.len() as u8 + 2, 0]);
                code.extend(jump);
                Ok(code)
            }
        }
    }
}

/// A function or a data object.
pub(crate) struct Function<'a> {
    pub name: &'a str,
    /// Which unit it is from. Local symbols are only visible there.
    pub source: usize,
    global: bool,
    /// Global, but other sources may define it as well.
    shared: bool,
    /// Whether the linker made it.
    is_routine: bool,
    /// In nibbles.
    align: u32,
    pub items: Vec<(usize, Item<'a>)>,
    /// Whether it may have the same address as others that are equal.
    pub foldable: bool,
    unsupported: Option<&'a str>,
}

/// All functions by name. Local ones are only found from their own source.
pub(crate) struct Scope<'a> {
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
            if old.is_some_and(|old| !(function.shared && functions[old].shared)) {
                return Err(format!("duplicate symbol {}", function.name));
            }
        }
        Ok(scope)
    }

    pub fn find(&self, source: usize, name: &str) -> Option<usize> {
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
    let mut scope = Scope::new(&functions)?;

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
        let labels = function.labels();
        for target in function.items.iter().filter_map(|(_, item)| item.target()) {
            if !labels.contains(target) {
                let found = scope.find(function.source, target);
                wanted.push((found, target.to_owned(), function.name));
            }
        }
    }

    let mut same = fold(&functions, &chosen, &scope);
    // A routine replaces at least two items in two places each.
    let items = chosen.iter().map(|index| functions[*index].items.len());
    let names: Vec<_> = (0..items.sum::<usize>() / 4)
        .map(|i| format!("__routine{i}"))
        .collect();
    let outliner = Outliner {
        functions: &mut functions,
        scope: &scope,
        same: &mut same,
        names: &names,
        new: vec![],
    };
    let chosen = outliner.run(&chosen);
    for &index in &chosen {
        if functions[index].is_routine {
            scope.global.insert(functions[index].name, index);
        }
    }
    let (nibbles, relocations, addresses) = place(&functions, &chosen, &scope, &same, origin)?;
    let globals = chosen.iter().filter(|index| functions[**index].global);
    let symbols = globals
        .map(|i| (functions[*i].name.to_owned(), addresses[&same[i]]))
        .collect();
    Ok(Program {
        origin,
        nibbles,
        symbols,
        relocations,
    })
}

/// Finds functions and constants that are equal, and may be the same. Returns
/// which one to use instead of each.
fn fold(functions: &[Function], chosen: &[usize], scope: &Scope) -> HashMap<usize, usize> {
    let mut same: HashMap<_, _> = chosen.iter().map(|index| (*index, *index)).collect();
    // Folding some can make those that refer to them equal.
    loop {
        let mut first = HashMap::new();
        let mut next = same.clone();
        for &index in chosen {
            let function = &functions[index];
            if !function.foldable {
                continue;
            }
            let labels = function.labels();
            let resolve = |(_, item): &(usize, _)| {
                let item: &Item = item;
                match item.target() {
                    Some(name) if !labels.contains(name) => {
                        let target = scope.find(function.source, name).expect("reachable");
                        (item.without_target(), Some(same[&target]))
                    }
                    _ => (item.clone(), None),
                }
            };
            let items: Vec<_> = function.items.iter().map(resolve).collect();
            next.insert(
                index,
                *first.entry((function.align, items)).or_insert(index),
            );
        }
        if next == same {
            return same;
        }
        same = next;
    }
}

/// Code, its relocations, and the address of every function.
type Placed = (Vec<u8>, Vec<Relocation>, HashMap<usize, u32>);

/// Assigns addresses and encodes everything.
fn place(
    functions: &[Function],
    chosen: &[usize],
    scope: &Scope,
    same: &HashMap<usize, usize>,
    origin: u32,
) -> Result<Placed, String> {
    let used = chosen.iter().copied().filter(|index| same[index] == *index);
    let chosen: Vec<_> = used.collect();
    let mut sizes = Vec::new();
    for &index in &chosen {
        let items = functions[index].items.iter();
        sizes.push(items.map(|(_, i)| i.len()).collect::<Result<Vec<_>, _>>()?);
    }
    let mut forms: Vec<_> = sizes.iter().map(|sizes| vec![0; sizes.len()]).collect();
    // Start with the shortest forms, and lengthen what does not reach. That
    // moves other code apart, so repeat until everything reaches.
    loop {
        let mut addresses = HashMap::new();
        let mut address = origin;
        for (index, sizes) in chosen.iter().zip(&sizes) {
            address = address.next_multiple_of(functions[*index].align);
            addresses.insert(*index, address);
            address += sizes.iter().sum::<u32>();
        }
        if address > 1 << 20 {
            return Err("program does not fit the address space".into());
        }
        let mut done = true;
        let mut nibbles = Vec::new();
        let mut relocations = Vec::new();
        for ((index, sizes), forms) in chosen.iter().zip(&mut sizes).zip(&mut forms) {
            let function = &functions[*index];
            nibbles.resize((addresses[index] - origin) as usize, 0);
            let find = |name: &str| {
                addresses[&same[&scope.find(function.source, name).expect("reachable")]]
            };
            let start = addresses[index];
            let (complete, found) = function.emit(start, find, sizes, forms, &mut nibbles)?;
            done &= complete;
            relocations.extend(found.into_iter().map(|(address, bytes)| Relocation {
                at: address - origin,
                bytes,
            }));
        }
        if done {
            return Ok((nibbles, relocations, addresses));
        }
    }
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
        if matches!(word, ".global" | ".local" | ".shared") {
            functions.push(Function {
                name: rest,
                source: *unit,
                global: word != ".local",
                shared: word == ".shared",
                is_routine: false,
                // Function pointers hold byte addresses.
                align: 2,
                items: vec![],
                foldable: false,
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
        if word == ".foldable" {
            function.foldable = true;
            continue;
        }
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
        } else if matches!(word, ".jump" | ".call") {
            let kind = if word == ".jump" {
                Flexible::Jump
            } else {
                Flexible::Call
            };
            Item::Flexible(kind, rest)
        } else if word == ".branch" {
            let (target, test) = rest.split_once(' ').ok_or_else(bad)?;
            let kind = match test {
                "GOC" => Flexible::BranchCarry(true),
                "GONC" => Flexible::BranchCarry(false),
                _ => {
                    let test = parse_inst(test).ok().filter(Inst::is_test);
                    Flexible::Branch(test.ok_or_else(bad)?)
                }
            };
            Item::Flexible(kind, target)
        } else if word == ".loadpointer" {
            let (symbol, offset) = split_offset(rest);
            Item::LoadPointer(symbol, offset)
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
    pub fn target(&self) -> Option<&'a str> {
        match self {
            Item::Yes(target) => *target,
            Item::Ref(_, target, _)
            | Item::Pointer(target, _)
            | Item::LoadPointer(target, _)
            | Item::Flexible(_, target) => Some(target),
            Item::Label(_) | Item::Inst(_) | Item::Data(_) | Item::Zeros(_) => None,
        }
    }

    pub fn without_target(&self) -> Item<'a> {
        match self.clone() {
            Item::Yes(_) => Item::Yes(Some("")),
            Item::Ref(mnemonic, _, offset) => Item::Ref(mnemonic, "", offset),
            Item::Pointer(_, offset) => Item::Pointer("", offset),
            Item::LoadPointer(_, offset) => Item::LoadPointer("", offset),
            Item::Flexible(kind, _) => Item::Flexible(kind, ""),
            other => other,
        }
    }

    pub fn len(&self) -> Result<u32, String> {
        Ok(match self {
            Item::Label(_) => 0,
            Item::Inst(inst) => inst.encode().len() as u32,
            Item::Yes(_) => 2,
            Item::Data(data) => data.len() as u32,
            Item::Zeros(n) => *n,
            // Grows if that does not reach.
            Item::Flexible(kind, _) => match kind {
                Flexible::Jump => 0,
                Flexible::Call => 4,
                Flexible::BranchCarry(_) => 3,
                Flexible::Branch(test) => test.encode().len() as u32 + 2,
            },
            Item::LoadPointer(..) => 7,
            Item::Pointer(..) => 8,
            Item::Ref(mnemonic, ..) => reference(mnemonic, 0, 0)?.encode().len() as u32,
        })
    }
}

impl<'a> Function<'a> {
    /// One that the linker made. It sees the same symbols as `source`.
    pub fn routine(name: &'a str, source: usize, items: Vec<(usize, Item<'a>)>) -> Self {
        Function {
            name,
            source,
            global: false,
            shared: false,
            is_routine: true,
            align: 1,
            items,
            foldable: false,
            unsupported: None,
        }
    }

    pub fn labels(&self) -> HashSet<&'a str> {
        let labels = self.items.iter().filter_map(|(_, item)| match item {
            Item::Label(label) => Some(*label),
            _ => None,
        });
        labels.collect()
    }

    /// Encodes the function at address `start`. Returns false if some branches
    /// needed a longer form, so that the result is not usable yet, and where
    /// there are absolute addresses, and whether these count bytes.
    fn emit(
        &self,
        start: u32,
        find_symbol: impl Fn(&str) -> u32,
        sizes: &mut [u32],
        forms: &mut [usize],
        out: &mut Vec<u8>,
    ) -> Result<(bool, Vec<(u32, bool)>), String> {
        let mut relocations = Vec::new();
        let mut labels = HashMap::new();
        let mut address = start;
        for ((line, item), size) in self.items.iter().zip(&*sizes) {
            if let Item::Label(name) = item
                && labels.insert(*name, address).is_some()
            {
                return Err(format!(
                    "{}: line {line}: duplicate label {name}",
                    self.name
                ));
            }
            address += size;
        }
        let find = |name: &str| {
            labels
                .get(name)
                .copied()
                .unwrap_or_else(|| find_symbol(name))
        };
        let mut done = true;
        let mut next = start;
        for (i, (line, item)) in self.items.iter().enumerate() {
            let at = next;
            next += sizes[i];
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
                    // All these end with the address.
                    match *mnemonic {
                        "GOSBVL" | "GOVLNG" | "D0=(5)" | "D1=(5)" | "LC(5)" => {
                            relocations.push((next - 5, false));
                        }
                        "GOC" | "GONC" | "GOTO" | "GOLONG" | "GOSUB" | "GOSUBL" => {}
                        _ => return Err(context(format!("{mnemonic} with a symbol"))),
                    }
                }
                Item::Flexible(kind, target) => {
                    let to = find(target);
                    let code = loop {
                        match kind.encode(forms[i], at, to) {
                            Ok(code) => break code,
                            Err(e) if forms[i] > 3 => return Err(context(e)),
                            Err(_) => forms[i] += 1,
                        }
                    };
                    done &= sizes[i] == code.len() as u32;
                    sizes[i] = code.len() as u32;
                    if kind.is_absolute(forms[i]) {
                        relocations.push((at + sizes[i] - 5, false));
                    }
                    out.extend(code);
                }
                Item::LoadPointer(target, offset) => {
                    let to = byte_address(find(target), target).map_err(context)? + offset;
                    out.extend(reference("LC(5)", at, to).map_err(context)?.encode());
                    relocations.push((next - 5, true));
                }
                Item::Data(data) => out.extend(data),
                Item::Zeros(n) => out.resize(out.len() + *n as usize, 0),
                Item::Pointer(target, offset) => {
                    let to = byte_address(find(target), target).map_err(context)? + offset;
                    out.extend((0..8).map(|i| (to >> (4 * i)) as u8 & 0xF));
                    relocations.push((at, true));
                }
            }
        }
        Ok((done, relocations))
    }
}

fn byte_address(address: u32, name: &str) -> Result<u32, String> {
    if !address.is_multiple_of(2) {
        return Err(format!("{name} is not at a byte address"));
    }
    Ok(address / 2)
}
