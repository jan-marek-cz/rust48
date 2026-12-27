//! Decides which locals can share a frame slot, and where the slots are.

use std::borrow::Cow;
use std::collections::BTreeMap;

use rustc_index::IndexVec;
use rustc_index::bit_set::DenseBitSet;
use rustc_middle::mir::visit::{PlaceContext, Visitor};
use rustc_middle::mir::{
    BasicBlock, Body, Local, Location, NonDivergingIntrinsic, Operand, Place, RETURN_PLACE, Rvalue,
    Statement, StatementKind, TerminatorKind,
};
use rustc_middle::ty::TyCtxt;
use rustc_mir_dataflow::Analysis;
use rustc_mir_dataflow::impls::{
    DefUse, MaybeLiveLocals, MaybeStorageLive, always_storage_live_locals, borrowed_locals,
};

use crate::emit::{Emitter, HOME_COUNT, Reg};

/// What the lowering has to know about a function's locals.
pub struct Locals {
    /// Those whose address is taken. They exist as long as their storage.
    pub borrowed: DenseBitSet<Local>,
    /// Those whose value may still be used when a block starts.
    pub live_in: IndexVec<BasicBlock, DenseBitSet<Local>>,
    /// Which locals must not share memory with each one.
    conflicts: IndexVec<Local, DenseBitSet<Local>>,
    /// How often each one is mentioned.
    uses: IndexVec<Local, usize>,
    /// Those whose value is still needed after a call for which it is not the
    /// result.
    pub across_calls: DenseBitSet<Local>,
    /// How often each one is mentioned at a call.
    pub at_calls: IndexVec<Local, usize>,
    /// Pairs that would be good to have in the same slot, because one is copied
    /// to the other.
    copies: Vec<(Local, Local)>,
}

/// How to lay out a frame.
#[derive(Clone, Copy, PartialEq)]
pub enum Layout<'a> {
    /// Small and often used locals first.
    Dense,
    /// Nothing is shared, so that offsets say which local they belong to.
    Unshared,
    /// To make the moves short that code for the unshared layout had.
    Short(&'a Moves),
}

/// How many nibbles a frame can grow to make moves shorter.
const SPARE: i64 = 64;

/// A position in the frame, for any layout.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Spot {
    /// In nibbles from the frame's top down.
    Top(i64),
    /// In nibbles from the end of the local's slot up.
    Local(Local, i64),
    /// In nibbles from the frame's end down.
    Base(i64),
}

/// How often D1 moves between two places.
#[derive(PartialEq)]
pub struct Moves(Vec<(Spot, Spot, i64)>);

impl Moves {
    /// `depths` and `frame` are the layout that the moves were recorded for.
    pub fn new(
        moves: &[(i64, i64, i64)],
        depths: &IndexVec<Local, Option<i64>>,
        sizes: &IndexVec<Local, i64>,
        frame: i64,
        wanted: &[(Local, i64)],
    ) -> Self {
        let mut slots: Vec<_> = wanted
            .iter()
            .filter_map(|(local, _)| Some((depths[*local]?, *local)))
            .collect();
        slots.sort();
        let spot = |offset: i64| {
            let depth = frame - offset;
            if offset <= 0 {
                return Spot::Base(-offset);
            }
            // The first slot that ends at or below this.
            let index = slots.partition_point(|(end, _)| *end < depth);
            match slots.get(index) {
                Some(&(end, local)) if depth > end - sizes[local] => {
                    Spot::Local(local, end - depth)
                }
                _ => Spot::Top(depth),
            }
        };
        let mut counts = BTreeMap::new();
        for &(from, to, weight) in moves {
            *counts.entry((from.min(to), from.max(to))).or_insert(0) += weight;
        }
        let edges = counts.iter();
        Moves(edges.map(|(&(a, b), n)| (spot(a), spot(b), *n)).collect())
    }
}

/// Counts how often locals are mentioned, times a weight.
struct Uses<'a>(&'a mut IndexVec<Local, usize>, usize);

/// How often each block runs, roughly: every loop around it counts as 8 times.
pub fn weights(body: &Body<'_>, blocks: &DenseBitSet<BasicBlock>) -> IndexVec<BasicBlock, i64> {
    let dominators = body.basic_blocks.dominators();
    let predecessors = body.basic_blocks.predecessors();
    let mut loops: BTreeMap<BasicBlock, DenseBitSet<BasicBlock>> = BTreeMap::new();
    for block in blocks.iter() {
        for head in body.basic_blocks[block].terminator.successors() {
            if !blocks.contains(head) || !dominators.dominates(head, block) {
                continue;
            }
            let empty = || DenseBitSet::new_empty(body.basic_blocks.len());
            let inside = loops.entry(head).or_insert_with(empty);
            inside.insert(head);
            let mut todo = vec![block];
            while let Some(block) = todo.pop() {
                if blocks.contains(block) && inside.insert(block) {
                    todo.extend(&predecessors[block]);
                }
            }
        }
    }
    let depth = |block| {
        loops
            .values()
            .filter(|inside| inside.contains(block))
            .count()
    };
    let blocks = body.basic_blocks.indices();
    blocks
        .map(|block| 8i64.pow(depth(block).min(4) as u32))
        .collect()
}

impl<'tcx> Visitor<'tcx> for Uses<'_> {
    fn visit_local(&mut self, local: Local, context: PlaceContext, _: Location) {
        if context.is_use() {
            self.0[local] += self.1;
        }
    }
}

impl Locals {
    /// `small` says whether a local has at most 8 bytes.
    pub fn new<'tcx>(
        tcx: TyCtxt<'tcx>,
        body: &'tcx Body<'tcx>,
        blocks: &DenseBitSet<BasicBlock>,
        small: &DenseBitSet<Local>,
        weights: &IndexVec<BasicBlock, i64>,
    ) -> Self {
        let count = body.local_decls.len();
        let empty = DenseBitSet::new_empty(count);
        let borrowed = borrowed_locals(body);
        let mut live = MaybeLiveLocals
            .iterate_to_fixpoint(tcx, body, None)
            .into_results_cursor(body);
        let always = always_storage_live_locals(body);
        let mut storage = MaybeStorageLive::new(Cow::Owned(always))
            .iterate_to_fixpoint(tcx, body, None)
            .into_results_cursor(body);
        let mut locals = Locals {
            live_in: IndexVec::from_elem(empty.clone(), &body.basic_blocks),
            conflicts: IndexVec::from_elem(empty.clone(), &body.local_decls),
            uses: IndexVec::from_elem(0, &body.local_decls),
            copies: vec![],
            across_calls: empty.clone(),
            at_calls: IndexVec::from_elem(0, &body.local_decls),
            borrowed,
        };
        for block in blocks.iter() {
            let data = &body.basic_blocks[block];
            Uses(&mut locals.uses, weights[block] as usize).visit_basic_block_data(block, data);
            // What is in use before each statement, before the terminator, and
            // after it. This analysis runs backwards.
            let end = data.statements.len();
            let mut used = vec![empty.clone(); end + 2];
            live.seek_to_block_end(block);
            used[end + 1] = live.get().clone();
            let call = &data.terminator.kind;
            if let TerminatorKind::Call { .. } | TerminatorKind::Drop { .. } = call {
                let mut across = live.get().clone();
                if let TerminatorKind::Call { destination, .. } = call
                    && let Some(result) = destination.as_local()
                {
                    across.remove(result);
                }
                locals.across_calls.union(&across);
                let location = body.terminator_loc(block);
                Uses(&mut locals.at_calls, 1).visit_terminator(&data.terminator, location);
            }
            for statement_index in (0..=end).rev() {
                live.seek_after_primary_effect(Location {
                    block,
                    statement_index,
                });
                used[statement_index] = live.get().clone();
            }
            locals.live_in[block] = used[0].clone();
            // Pointers to borrowed locals can be used at any time.
            for (statement_index, used) in used.iter_mut().enumerate() {
                if statement_index <= end {
                    storage.seek_before_primary_effect(Location {
                        block,
                        statement_index,
                    });
                }
                used.subtract(&locals.borrowed);
                let mut stored = storage.get().clone();
                stored.intersect(&locals.borrowed);
                used.union(&stored);
            }
            for (i, now) in used.iter().enumerate() {
                if i == 0 || used[i - 1] != *now {
                    for local in now.iter() {
                        locals.conflicts[local].union(now);
                    }
                }
            }
            // What is written must not be shared with what is still needed, even
            // if the written value is not.
            for (i, statement) in data.statements.iter().enumerate() {
                let dest = match &statement.kind {
                    StatementKind::Assign(assign) => {
                        let (dest, value) = &**assign;
                        if let Some(dest) = dest.as_local()
                            && small.contains(dest)
                            && reads_first(value)
                        {
                            // It can take the place of an operand.
                            locals.conflict(dest, &used[i + 1]);
                            if let Rvalue::Use(Operand::Copy(from) | Operand::Move(from), _) = value
                                && let Some(from) = from.as_local()
                            {
                                locals.copies.push((dest, from));
                            }
                            continue;
                        }
                        *dest
                    }
                    StatementKind::SetDiscriminant { place, .. } => **place,
                    _ => continue,
                };
                locals.write(dest, &used[i], &used[i + 1]);
            }
            if let TerminatorKind::Call { destination, .. } = &data.terminator.kind {
                locals.write(*destination, &used[end], &used[end + 1]);
            }
        }
        // Conflicts are mutual.
        for local in body.local_decls.indices() {
            for other in locals.conflicts[local].clone().iter() {
                locals.conflicts[other].insert(local);
            }
        }
        locals
    }

    fn write(&mut self, dest: Place<'_>, before: &DenseBitSet<Local>, after: &DenseBitSet<Local>) {
        if !dest.is_indirect() {
            self.conflict(dest.local, before);
            self.conflict(dest.local, after);
        }
    }

    /// Which of these locals can be where a call expects its arguments or leaves
    /// its result, below the frame. `wishes` are the places, in nibbles from the
    /// frame base, for every such use.
    pub fn below_frame(
        &self,
        wishes: &[(Local, i64)],
        sizes: &IndexVec<Local, i64>,
    ) -> Vec<(Local, i64)> {
        let mut chosen: Vec<(Local, i64)> = vec![];
        for &(local, offset) in wishes {
            // Calls overwrite everything there, and passing arguments may.
            if self.borrowed.contains(local) || self.across_calls.contains(local) {
                continue;
            }
            let same: Vec<_> = wishes.iter().filter(|wish| wish.0 == local).collect();
            if same.len() != self.at_calls[local] || same.iter().any(|wish| wish.1 != offset) {
                continue;
            }
            let clear = |&(other, at): &(Local, i64)| {
                other != local
                    && (!self.conflicts[local].contains(other)
                        || at + sizes[other] <= offset
                        || offset + sizes[local] <= at)
            };
            if chosen.iter().all(clear) {
                chosen.push((local, offset));
            }
        }
        chosen
    }

    /// Which locals are best kept in registers that only calls change, and in which
    /// of these. Only `candidates` can be.
    pub fn homes(&self, candidates: &DenseBitSet<Local>) -> Vec<(Local, usize)> {
        let mut order: Vec<_> = candidates
            .iter()
            .filter(|local| !self.borrowed.contains(*local) && !self.across_calls.contains(*local))
            .collect();
        order.sort_by_key(|local| std::cmp::Reverse(self.uses[*local]));
        let mut homes: Vec<(Local, usize)> = vec![];
        for local in order {
            let is_free = |home: &usize| {
                let clash = |(other, at): &(Local, usize)| {
                    at == home && self.conflicts[local].contains(*other)
                };
                !homes.iter().any(clash)
            };
            if let Some(home) = (0..HOME_COUNT).find(is_free) {
                homes.push((local, home));
            }
        }
        homes
    }

    /// How often a local is used, with weights for loops.
    pub fn uses(&self, local: Local) -> usize {
        self.uses[local]
    }

    fn conflict(&mut self, local: Local, others: &DenseBitSet<Local>) {
        self.conflicts[local].union(others);
    }

    /// Finds slots for `wanted`, which gives sizes in nibbles, next to `fixed`
    /// ones. All are counted from the top of the frame down: a slot of size 8 at
    /// the top is (0, 8). Returns the size of the frame as well.
    pub fn place(
        &self,
        layout: Layout<'_>,
        mut fixed: Vec<(Local, (i64, i64))>,
        reserved: &[(i64, i64)],
        mut wanted: Vec<(Local, i64)>,
    ) -> (IndexVec<Local, Option<i64>>, i64) {
        let mut depths = IndexVec::from_elem(None, &self.uses);
        for (local, (_, end)) in &fixed {
            depths[*local] = Some(*end);
        }
        wanted
            .sort_by_key(|(local, size)| std::cmp::Reverse(self.uses[*local] as i64 * 256 / size));
        if layout == Layout::Unshared {
            let ends = fixed.iter().map(|(_, slot)| slot).chain(reserved);
            let mut depth = ends.map(|slot| slot.1).max().unwrap_or(0);
            for (local, size) in wanted {
                depth += size;
                depths[local] = Some(depth);
            }
            // So that no local is at offset 0, which means the frame's end.
            return (depths, depth + 8);
        }
        let first_wanted = fixed.len();
        for (local, size) in wanted {
            let mut taken: Vec<_> = fixed
                .iter()
                .filter(|(other, _)| self.conflicts[local].contains(*other))
                .map(|(_, slot)| *slot)
                .chain(reserved.iter().copied())
                .collect();
            taken.sort();
            let fits = |start: i64| {
                let clear = |slot: &(i64, i64)| slot.1 <= start || start + size <= slot.0;
                taken.iter().all(clear)
            };
            let partners = self.copies.iter().filter_map(|(a, b)| {
                let other = match local {
                    _ if local == *a => *b,
                    _ if local == *b => *a,
                    _ => return None,
                };
                Some(depths[other]? - size)
            });
            let ends = taken.iter().map(|slot| slot.1);
            let start = partners
                .chain([0])
                .chain(ends)
                .find(|start| *start >= 0 && fits(*start))
                .expect("there is room after the last one");
            depths[local] = Some(start + size);
            fixed.push((local, (start, start + size)));
        }
        if let Layout::Short(moves) = layout {
            self.shorten(moves, &mut fixed, first_wanted, reserved, &mut depths);
        }
        let slots = fixed.iter().map(|(_, slot)| slot).chain(reserved);
        let frame = slots.map(|slot| slot.1).max().unwrap_or(0);
        (depths, frame)
    }

    /// Moves slots, from index `first` on, to where they are cheaper to reach.
    fn shorten(
        &self,
        moves: &Moves,
        slots: &mut [(Local, (i64, i64))],
        first: usize,
        reserved: &[(i64, i64)],
        depths: &mut IndexVec<Local, Option<i64>>,
    ) {
        let mut edges: IndexVec<Local, Vec<_>> = IndexVec::from_elem(vec![], &self.uses);
        for edge @ (a, b, _) in &moves.0 {
            if let Spot::Local(local, _) = a {
                edges[*local].push(edge);
            }
            if let Spot::Local(local, _) = b
                && !matches!(a, Spot::Local(other, _) if other == local)
            {
                edges[*local].push(edge);
            }
        }
        let is_base = |spot: &Spot| matches!(spot, Spot::Base(_));
        let at_base: Vec<_> = (moves.0.iter())
            .filter(|(a, b, _)| is_base(a) != is_base(b))
            .collect();
        let cost = |edges: &[&(Spot, Spot, i64)], depths: &IndexVec<Local, Option<i64>>, frame| {
            let depth = |spot| match spot {
                Spot::Top(depth) => depth,
                Spot::Local(local, up) => depths[local].expect("it has a slot") - up,
                Spot::Base(down) => frame + down,
            };
            let cost = |(a, b, count): &&(Spot, Spot, i64)| {
                count * Emitter::move_cost(depth(*a) - depth(*b), Some(Reg::C))
            };
            edges.iter().map(cost).sum::<i64>()
        };
        // Every move can leave a hole, and with large locals that adds up.
        let ends = slots.iter().map(|(_, slot)| slot).chain(reserved);
        let limit = ends.map(|slot| slot.1).max().unwrap_or(0) + SPARE;
        for _ in 0..4 {
            let mut changed = false;
            for i in first..slots.len() {
                let (local, old) = slots[i];
                let size = old.1 - old.0;
                let others = slots.iter().enumerate().filter(|(j, _)| *j != i);
                let ends = others
                    .clone()
                    .map(|(_, slot)| slot.1)
                    .chain(reserved.iter().copied());
                let rest = ends.map(|slot| slot.1).max().unwrap_or(0);
                let mut taken: Vec<_> = others
                    .filter(|(_, (other, _))| self.conflicts[local].contains(*other))
                    .map(|(_, slot)| slot.1)
                    .chain(reserved.iter().copied())
                    .collect();
                taken.sort();
                let fits = |start: i64| {
                    let clear = |slot: &(i64, i64)| slot.1 <= start || start + size <= slot.0;
                    start >= 0 && taken.iter().all(clear)
                };
                let mut starts = vec![old.0, 0];
                starts.extend(taken.iter().flat_map(|slot| [slot.1, slot.0 - size]));
                let partners = |start: i64| {
                    let same = |(a, b): &&(Local, Local)| {
                        let other = if local == *a { *b } else { *a };
                        (local == *a || local == *b) && depths[other] == Some(start + size)
                    };
                    self.copies.iter().filter(same).count() as i64
                };
                let partners: Vec<_> = starts.iter().map(|start| partners(*start)).collect();
                let mut best = None;
                for (start, partners) in starts.into_iter().zip(partners) {
                    if start + size > limit || !fits(start) {
                        continue;
                    }
                    depths[local] = Some(start + size);
                    let frame = rest.max(start + size);
                    // A copy to the same place is free.
                    let total = cost(&edges[local], depths, frame) + cost(&at_base, depths, frame)
                        - 12 * partners;
                    if best.is_none_or(|(least, _)| total < least) {
                        best = Some((total, start));
                    }
                }
                let (_, start) = best.expect("the old place fits");
                depths[local] = Some(start + size);
                slots[i].1 = (start, start + size);
                changed |= start != old.0;
            }
            if !changed {
                break;
            }
        }
    }
}

/// Whether the code for this reads all operands before it writes the result, if
/// that has at most 8 bytes.
fn reads_first(value: &Rvalue<'_>) -> bool {
    matches!(
        value,
        Rvalue::Use(..)
            | Rvalue::BinaryOp(..)
            | Rvalue::UnaryOp(..)
            | Rvalue::Cast(..)
            | Rvalue::CopyForDeref(_)
            | Rvalue::Discriminant(_)
            | Rvalue::Ref(..)
            | Rvalue::RawPtr(..)
    )
}

/// Locals whose value is never used, except to tell the optimizer something, or
/// for others that are never used.
pub fn unused_locals<'tcx>(
    body: &'tcx Body<'tcx>,
    blocks: &DenseBitSet<BasicBlock>,
) -> DenseBitSet<Local> {
    let mut unused = DenseBitSet::new_empty(body.local_decls.len());
    loop {
        let mut reads = Reads(DenseBitSet::new_empty(body.local_decls.len()));
        // The caller uses it.
        reads.0.insert(RETURN_PLACE);
        for block in blocks.iter() {
            let data = &body.basic_blocks[block];
            for (statement_index, statement) in data.statements.iter().enumerate() {
                if !has_no_effect(statement, &unused) {
                    let location = Location {
                        block,
                        statement_index,
                    };
                    reads.visit_statement(statement, location);
                }
            }
            reads.visit_terminator(&data.terminator, body.terminator_loc(block));
        }
        let mut next = DenseBitSet::new_filled(body.local_decls.len());
        next.subtract(&reads.0);
        if next == unused {
            return unused;
        }
        unused = next;
    }
}

/// Whether there is nothing to do for a statement: it only informs the borrow
/// checker, the optimizer or debuggers, or it sets an unused local.
pub fn has_no_effect(statement: &Statement<'_>, unused: &DenseBitSet<Local>) -> bool {
    let is_unused = |place: &Place<'_>| !place.is_indirect() && unused.contains(place.local);
    match &statement.kind {
        StatementKind::Assign(assign) => is_unused(&assign.0),
        StatementKind::SetDiscriminant { place, .. } => is_unused(place),
        StatementKind::Intrinsic(intrinsic) => {
            matches!(**intrinsic, NonDivergingIntrinsic::Assume(_))
        }
        _ => true,
    }
}

/// Collects the locals that are used other than by setting them.
struct Reads(DenseBitSet<Local>);

impl<'tcx> Visitor<'tcx> for Reads {
    fn visit_place(&mut self, place: &Place<'tcx>, context: PlaceContext, location: Location) {
        if let DefUse::Use = DefUse::for_place(*place, context) {
            self.0.insert(place.local);
        }
        self.visit_projection(place.as_ref(), context, location);
    }

    fn visit_local(&mut self, local: Local, context: PlaceContext, _: Location) {
        if let DefUse::Use = DefUse::for_place(local.into(), context) {
            self.0.insert(local);
        }
    }
}
