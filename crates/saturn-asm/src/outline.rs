//! Finds equal sequences of instructions in compiled functions, and moves them to
//! routines of their own, if that makes the program smaller.
//!
//! There are two ways. A sequence at the end of functions, or before the same jump,
//! becomes the target of a jump. Any other becomes a subroutine. That takes one more
//! level of the hardware return stack, so it must not call functions, which would keep
//! that level in use as long as they run.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::inst::{Inst, Reg};
use crate::link::{Flexible, Function, Item, Scope};

/// What a jump or call to a routine costs, in nibbles. They have 4, 6 or 7. Of the
/// numbers from 4 to 8, this one made the examples smallest.
const CALL: i64 = 7;
/// Sequences in loops only move if they have at least this many nibbles, because a call
/// and a return take about 25 cycles. With this, the examples became faster, not slower:
/// there is less to copy at their start.
const IN_LOOP: i64 = 14;
const RETURN: i64 = 2;

/// What an item means for the sequences that contain it.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    /// Puts a value on the return stack.
    Push,
    Pop,
    /// Only possible in sequences that are jumped to.
    Call,
    /// Execution never continues after this.
    End,
    /// Never part of a sequence.
    Barrier,
}

/// A sequence that can move, with everywhere it is.
struct Candidate {
    length: usize,
    starts: Vec<usize>,
    ends: bool,
}

/// All code as one list of numbers, which are equal for equal items.
#[derive(Default)]
struct Text {
    ids: Vec<usize>,
    kinds: Vec<Kind>,
    sizes: Vec<i64>,
    /// Whether it is in a loop.
    hot: Vec<bool>,
    /// The function and the item.
    places: Vec<(usize, usize)>,
}

pub(crate) struct Outliner<'s, 'a> {
    pub functions: &'s mut Vec<Function<'a>>,
    pub scope: &'s Scope<'a>,
    /// Which function to use instead of each. New ones are added.
    pub same: &'s mut HashMap<usize, usize>,
    /// The names for routines, and with that the limit for their number.
    pub names: &'a [String],
    pub new: Vec<usize>,
}

impl<'a> Outliner<'_, 'a> {
    /// Returns all functions in the order in which to place them.
    pub fn run(mut self, chosen: &[usize]) -> Vec<usize> {
        let compiled = |index: &usize| {
            let function = &self.functions[*index];
            // Shared routines run with less space on the return stack.
            self.same[index] == *index
                && function.foldable
                && !function.name.starts_with("__saturn_")
        };
        let compiled: Vec<_> = chosen.iter().copied().filter(compiled).collect();
        for &index in &compiled {
            simplify(&mut self.functions[index].items);
        }
        for _ in 0..8 {
            let text = self.text(&compiled);
            let mut candidates = text.candidates();
            // Most useful first. The rest only makes the order certain.
            candidates
                .sort_by_cached_key(|c| (-text.saving(c, c.starts.len()), c.length, c.starts[0]));
            let before = self.new.len();
            self.apply(&text, candidates);
            if self.new.len() == before {
                break;
            }
        }
        self.arrange(chosen)
    }

    /// The new functions, by name.
    fn routines(&self) -> HashMap<&'a str, usize> {
        let names = self.new.iter();
        names
            .map(|index| (self.functions[*index].name, *index))
            .collect()
    }

    /// Puts every routine in the middle between those who use it, so that short calls
    /// and jumps reach it from as many places as possible.
    fn arrange(&self, chosen: &[usize]) -> Vec<usize> {
        let routines = self.routines();
        let mut users: HashMap<usize, Vec<i64>> = HashMap::new();
        let mut order = vec![];
        let mut at = 0;
        for &index in chosen {
            order.push((at, index));
            if self.same[&index] != index {
                continue;
            }
            for (_, item) in &self.functions[index].items {
                at += item.len().map_or(0, i64::from);
                if let Some(routine) = item.target().and_then(|name| routines.get(name)) {
                    users.entry(*routine).or_default().push(at);
                }
            }
        }
        // Later ones can jump to earlier ones, so these come last.
        for &index in self.new.iter().rev() {
            let mut users_of = users.remove(&index).expect("a routine is used");
            users_of.sort_unstable();
            let middle = users_of[users_of.len() / 2];
            order.push((middle, index));
            for (_, item) in &self.functions[index].items {
                if let Some(routine) = item.target().and_then(|name| routines.get(name)) {
                    users.entry(*routine).or_default().push(middle);
                }
            }
        }
        order.sort_unstable();
        order.into_iter().map(|(_, index)| index).collect()
    }

    fn text(&self, compiled: &[usize]) -> Text {
        let routines = self.routines();
        let mut numbers = HashMap::new();
        let mut text = Text::default();
        for &index in compiled {
            let function = &self.functions[index];
            let labels = function.labels();
            text.hot.extend(loops(&function.items));
            for (at, (_, item)) in function.items.iter().enumerate() {
                let target = item.target();
                let local = target.is_some_and(|target| labels.contains(target));
                let kind = if local {
                    Kind::Barrier
                } else {
                    self.kind(item)
                };
                let fresh = numbers.len();
                let key = if kind == Kind::Barrier {
                    // Equal to nothing.
                    (Item::Zeros(text.ids.len() as u32), None)
                } else {
                    let target = target.map(|name| {
                        let routine = routines.get(name).copied();
                        let target = routine.or_else(|| self.scope.find(function.source, name));
                        self.same[&target.expect("reachable")]
                    });
                    (item.without_target(), target)
                };
                text.ids.push(*numbers.entry(key).or_insert(fresh));
                text.kinds.push(kind);
                text.sizes.push(size(item));
                text.places.push((index, at));
            }
            text.end();
        }
        text
    }

    fn kind(&self, item: &Item) -> Kind {
        match item {
            Item::LoadPointer(..) => Kind::Plain,
            Item::Ref("LC(5)" | "D0=(5)" | "D1=(5)", ..) => Kind::Plain,
            Item::Ref("GOVLNG", ..) | Item::Flexible(Flexible::Jump, _) => Kind::End,
            Item::Flexible(Flexible::Call, name) => {
                // These call nothing. The exception jumps to a function.
                if name.starts_with("__saturn_") && *name != "__saturn_call_c" {
                    Kind::Plain
                } else {
                    Kind::Call
                }
            }
            Item::Inst(inst) => match inst {
                Inst::Push => Kind::Push,
                Inst::Pop => Kind::Pop,
                Inst::Rtn | Inst::Jump(Reg::A | Reg::C) => Kind::End,
                Inst::Alu(..)
                | Inst::Rol(_)
                | Inst::Ror(_)
                | Inst::ShrBit(_)
                | Inst::Load(..)
                | Inst::Store(..)
                | Inst::SetPtr(..)
                | Inst::SwapPtr(..)
                | Inst::AddPtr(..)
                | Inst::SubPtr(..)
                | Inst::LoadPtr(..)
                | Inst::LoadConst(..)
                | Inst::ToScratch(..)
                | Inst::FromScratch(..)
                | Inst::SwapScratch(..)
                | Inst::SetP(_)
                | Inst::ClearHst(_) => Kind::Plain,
                _ => Kind::Barrier,
            },
            _ => Kind::Barrier,
        }
    }

    /// Moves the candidates that do not overlap with better ones.
    fn apply(&mut self, text: &Text, candidates: Vec<Candidate>) {
        let mut taken = vec![false; text.ids.len()];
        let mut changes: HashMap<usize, Vec<(Range<usize>, Item)>> = HashMap::new();
        for mut candidate in candidates {
            let length = candidate.length;
            let mut last = 0;
            let large = text.size(&candidate) >= IN_LOOP;
            candidate.starts.retain(|&start| {
                let free = (large || !text.hot[start])
                    && start >= last
                    && !taken[start..start + length].contains(&true);
                if free {
                    last = start + length;
                }
                free
            });
            let starts = candidate.starts.len();
            if starts < 2 || text.saving(&candidate, starts) <= 0 {
                continue;
            }
            let Some(name) = self.names.get(self.new.len()) else {
                return;
            };
            let (function, at) = text.places[candidate.starts[0]];
            let mut items = self.functions[function].items[at..at + length].to_vec();
            if !candidate.ends {
                items.push((0, Item::Inst(Inst::Rtn)));
            }
            let index = self.functions.len();
            let source = self.functions[function].source;
            self.functions.push(Function::routine(name, source, items));
            self.same.insert(index, index);
            self.new.push(index);
            let kind = if candidate.ends {
                Flexible::Jump
            } else {
                Flexible::Call
            };
            for start in candidate.starts {
                taken[start..start + length].fill(true);
                let (function, at) = text.places[start];
                let change = (at..at + length, Item::Flexible(kind, name));
                changes.entry(function).or_default().push(change);
            }
        }
        for (function, mut changes) in changes {
            changes.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
            let items = &mut self.functions[function].items;
            for (range, item) in changes {
                let line = items[range.start].0;
                items.splice(range, [(line, item)]);
            }
        }
    }
}

impl Text {
    /// Keeps sequences from continuing into the next function.
    fn end(&mut self) {
        self.ids.push(usize::MAX - self.ids.len());
        self.kinds.push(Kind::Barrier);
        self.sizes.push(0);
        self.hot.push(false);
        self.places.push((0, 0));
    }

    fn size(&self, candidate: &Candidate) -> i64 {
        let start = candidate.starts[0];
        self.sizes[start..start + candidate.length].iter().sum()
    }

    /// How many nibbles this saves if it is moved from so many places.
    fn saving(&self, candidate: &Candidate, places: usize) -> i64 {
        let size = self.size(candidate);
        let places = places as i64;
        let end = if candidate.ends { 0 } else { RETURN };
        places * (size - CALL) - size - end
    }

    fn candidates(&self) -> Vec<Candidate> {
        let mut found = vec![];
        // Sequences up to the next barrier or call.
        let mut limits = vec![0; self.ids.len() + 1];
        for at in (0..self.ids.len()).rev() {
            let inside = !matches!(self.kinds[at], Kind::Barrier | Kind::Call | Kind::End);
            limits[at] = if inside { limits[at + 1] + 1 } else { 0 };
        }
        let starts = (0..self.ids.len()).filter(|at| limits[*at] > 0).collect();
        repeats(
            starts,
            |at| &self.ids[at..at + limits[at]],
            |length, starts| {
                let mut starts = starts.to_vec();
                starts.sort_unstable();
                let length = self.balanced(starts[0], length);
                found.push(Candidate {
                    length,
                    starts,
                    ends: false,
                });
            },
        );
        // Sequences before the end of something, backwards.
        let mut tails = HashMap::new();
        for end in 0..self.ids.len() {
            if self.kinds[end] == Kind::End {
                let inside = |at: &usize| !matches!(self.kinds[*at], Kind::Barrier | Kind::End);
                let length = (0..end).rev().take_while(inside).count();
                let ids: Vec<_> = self.ids[end - length..=end].iter().rev().copied().collect();
                tails.insert(end, ids);
            }
        }
        let mut ends: Vec<_> = tails.keys().copied().collect();
        ends.sort_unstable();
        repeats(
            ends,
            |end| &tails[&end],
            |length, ends| {
                let mut starts: Vec<_> = ends.iter().map(|end| end + 1 - length).collect();
                starts.sort_unstable();
                found.push(Candidate {
                    length,
                    starts,
                    ends: true,
                });
            },
        );
        found.retain(|c| c.length > 0 && self.saving(c, c.starts.len()) > 0);
        found
    }

    /// The most items, up to a limit, after which the return stack is as before.
    fn balanced(&self, start: usize, limit: usize) -> usize {
        let mut depth = 0;
        let mut length = 0;
        for i in 0..limit {
            match self.kinds[start + i] {
                Kind::Push => depth += 1,
                Kind::Pop if depth == 0 => break,
                Kind::Pop => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                length = i + 1;
            }
        }
        length
    }
}

/// Reports every sequence that several of the lists start with, and that is not only
/// the start of a longer one which all of them start with: its length, and the lists.
fn repeats<'t>(
    mut starts: Vec<usize>,
    list: impl Fn(usize) -> &'t [usize],
    mut found: impl FnMut(usize, &[usize]),
) {
    starts.sort_by(|a, b| list(*a).cmp(list(*b)).then(a.cmp(b)));
    // Where the sequences that are still equal started, and their lengths.
    let mut open: Vec<(usize, usize)> = vec![];
    for next in 1..=starts.len() {
        let common = starts.get(next).map_or(0, |start| {
            let pairs = list(starts[next - 1]).iter().zip(list(*start));
            pairs.take_while(|(a, b)| a == b).count()
        });
        let mut first = next - 1;
        while let Some(&(start, length)) = open.last()
            && length > common
        {
            open.pop();
            found(length, &starts[start..next]);
            first = start;
        }
        if common > 0 && open.last().is_none_or(|(_, length)| *length < common) {
            open.push((first, common));
        }
    }
}

/// Removes jumps to the next instruction, labels that nothing refers to, and code
/// that nothing leads to: these would split sequences.
fn simplify(items: &mut Vec<(usize, Item)>) {
    loop {
        let before = items.len();
        let mut at = 0;
        while at < items.len() {
            if let Item::Flexible(Flexible::Jump, target) = items[at].1 {
                let labels = items[at + 1..].iter();
                let mut labels = labels.map_while(|(_, item)| match item {
                    Item::Label(label) => Some(*label),
                    _ => None,
                });
                if labels.any(|label| label == target) {
                    items.remove(at);
                    continue;
                }
            }
            at += 1;
        }
        let used: HashSet<_> = items.iter().filter_map(|(_, item)| item.target()).collect();
        let mut dead = false;
        items.retain(|(_, item)| match item {
            Item::Label(label) if used.contains(label) => {
                dead = false;
                true
            }
            Item::Label(_) => false,
            _ if dead => false,
            Item::Flexible(Flexible::Jump, _) | Item::Inst(Inst::Rtn) => {
                dead = true;
                true
            }
            _ => true,
        });
        if items.len() == before {
            return;
        }
    }
}

/// Which items are between a label and a jump back to it.
fn loops(items: &[(usize, Item)]) -> Vec<bool> {
    let mut hot = vec![false; items.len()];
    let mut labels = HashMap::new();
    for (at, (_, item)) in items.iter().enumerate() {
        if let Item::Label(label) = item {
            labels.insert(*label, at);
        } else if let Some(start) = item.target().and_then(|target| labels.get(target)) {
            hot[*start..=at].fill(true);
        }
    }
    hot
}

/// In nibbles, with what the loader needs to relocate it.
fn size(item: &Item) -> i64 {
    match item {
        Item::Flexible(Flexible::Jump | Flexible::Call, _) => CALL,
        Item::LoadPointer(..) | Item::Ref(..) => 9,
        // It only fails for what never moves.
        _ => item.len().map_or(0, i64::from),
    }
}
