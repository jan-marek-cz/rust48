//! Decides which locals can share a frame slot, and where the slots are.

use std::borrow::Cow;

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

/// Which locals get their slots first, and so end up close to the arguments.
#[derive(Clone, Copy, PartialEq)]
pub enum Order {
    /// Small and often used ones.
    Dense,
    /// The opposite: these are close to the next function's frame.
    Sparse,
    /// The order in which they are declared.
    Declared,
}

impl Order {
    pub const ALL: [Order; 3] = [Order::Dense, Order::Sparse, Order::Declared];
}

/// Counts how often locals are mentioned.
struct Uses<'a>(&'a mut IndexVec<Local, usize>);

impl<'tcx> Visitor<'tcx> for Uses<'_> {
    fn visit_local(&mut self, local: Local, context: PlaceContext, _: Location) {
        if context.is_use() {
            self.0[local] += 1;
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
            Uses(&mut locals.uses).visit_basic_block_data(block, data);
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
                Uses(&mut locals.at_calls).visit_terminator(&data.terminator, location);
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

    fn conflict(&mut self, local: Local, others: &DenseBitSet<Local>) {
        self.conflicts[local].union(others);
    }

    /// Finds slots for `wanted`, which gives sizes in nibbles, next to `fixed`
    /// ones. All are counted from the top of the frame down: a slot of size 8 at
    /// the top is (0, 8). Returns the size of the frame as well.
    pub fn place(
        &self,
        order: Order,
        mut fixed: Vec<(Local, (i64, i64))>,
        reserved: &[(i64, i64)],
        mut wanted: Vec<(Local, i64)>,
    ) -> (IndexVec<Local, Option<i64>>, i64) {
        let mut depths = IndexVec::from_elem(None, &self.uses);
        for (local, (_, end)) in &fixed {
            depths[*local] = Some(*end);
        }
        let density = |(local, size): &(Local, i64)| self.uses[*local] as i64 * 256 / size;
        match order {
            Order::Dense => wanted.sort_by_key(|slot| std::cmp::Reverse(density(slot))),
            Order::Sparse => wanted.sort_by_key(density),
            Order::Declared => {}
        }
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
        let slots = fixed.iter().map(|(_, slot)| slot).chain(reserved);
        let frame = slots.map(|slot| slot.1).max().unwrap_or(0);
        (depths, frame)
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
