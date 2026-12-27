//! Lowers the MIR of one function.
//!
//! Locals live in the frame, in their rustc layout. The frame grows down: the
//! return value is right below the caller's frame, followed by the return address,
//! the arguments and the other locals, so that a caller can find the first three
//! without knowing anything else about the function. At the call and the return,
//! D1 points at the return address's slot.
//!
//! A local gets no slot if every use finds its value still in a register. That
//! is found out by trying: the code is generated as if it were so for all that
//! might qualify, and again with slots for those where it was not.
//!
//! `#[track_caller]` functions get a pointer to the caller's location as a hidden
//! last argument.

use rustc_abi::{
    BackendRepr, ExternAbi, FieldIdx, Primitive, Signedness, TagEncoding, VariantIdx, Variants,
};
use rustc_index::IndexVec;
use rustc_index::bit_set::DenseBitSet;
use rustc_middle::mir::interpret::Scalar;
use rustc_middle::mir::traversal::mono_reachable_as_bitset;
use rustc_middle::mir::visit::{PlaceContext, Visitor};
use rustc_middle::mir::{
    AggregateKind, AssertKind, BasicBlock, BasicBlockData, BinOp, Body, CastKind, ConstValue,
    Local, Location, NonDivergingIntrinsic, Operand, Place, PlaceElem, RETURN_PLACE, Rvalue,
    SourceInfo, Statement, StatementKind, TerminatorKind, UnOp,
};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::layout::{LayoutCx, TyAndLayout};
use rustc_middle::ty::{self, Instance, InstanceKind, ShimKind, Ty, TyCtxt};
use rustc_span::{RemapPathScopeComponents, Span, Spanned, Symbol};

use crate::data::{Address, Data};
use crate::emit::{Emitter, Entry, Reg, State, VIRTUAL, home, opposite};
use crate::frame::{Layout, Locals, Moves, has_no_effect, unused_locals, weights};
use crate::place::{Base, Slot, is_simple_factor};

/// Defined by the runtime. Never returns.
pub const PANIC: &str = "__ferrosat_panic";
/// The same for a panic inside `core`, instead of its message.
pub const PANIC_IN_CORE: &str = "__ferrosat_panic_in_core";

/// Frame slots start on this boundary, in bytes.
const SLOT_ALIGN: u64 = 4;

/// Room for one address in the frame, in nibbles.
const RETURN_SLOT: i64 = 2 * SLOT_ALIGN as i64;

/// Why something cannot be compiled yet.
pub type Result<T> = std::result::Result<T, String>;

pub struct Lowering<'a, 'tcx> {
    pub tcx: TyCtxt<'tcx>,
    instance: Instance<'tcx>,
    body: &'tcx Body<'tcx>,
    data: &'a mut Data<'tcx>,
    /// Nibble offsets from the frame base.
    slots: IndexVec<Local, i64>,
    /// Where the hidden location argument is, if there is one.
    location: Option<i64>,
    /// Holds the address for a call's result while the call runs.
    result_address: i64,
    frame: i64,
    /// Where D1 points at the start and the end, which is where the return
    /// address goes if the function has to `save` it.
    return_slot: i64,
    save: bool,
    /// See `Entry`.
    check: bool,
    live_in: IndexVec<BasicBlock, DenseBitSet<Local>>,
    /// Blocks that are never reached.
    impossible: DenseBitSet<BasicBlock>,
    /// How often they run, roughly.
    weights: IndexVec<BasicBlock, i64>,
    /// Arguments that live in a register: their frame offset, and that of the
    /// register.
    moved: Vec<(Local, i64)>,
    /// Locals that do not matter.
    unused: DenseBitSet<Local>,
    /// Where calls want their arguments and results: locals that are used for
    /// that, and frame offsets.
    wishes: Vec<(Local, i64)>,
    /// How often the second field of each local is used, or a high number for any
    /// other use of the whole local.
    flags: IndexVec<Local, usize>,
    /// How many jumps to each block there are.
    jumps: IndexVec<BasicBlock, usize>,
    /// What is known at the start of the blocks that have been jumped to.
    starts: IndexVec<BasicBlock, Option<State>>,
    /// Whether the code jumps to the panic at its end.
    panics: bool,
    /// Whether what is above a loaded operand may be garbage.
    raw: bool,
    pub out: Emitter,
}

/// A condition that is computed by a test, for the end of the block to use.
struct Condition {
    test: String,
    /// The value of the local that the block branches on if the test holds, and
    /// if it does not.
    values: (u128, u128),
}

/// What an operand is.
#[derive(Clone)]
pub enum Value<'tcx> {
    /// Bits, and size in bytes.
    Number(u128, u64),
    /// A constant pointer, and the length for one to a slice.
    Pointer(String, u64, Option<u64>),
    Place(Slot<'tcx>),
}

/// An integer-like type: `bytes` is 1, 2, 4 or 8.
#[derive(Clone, Copy)]
pub struct Int {
    pub bytes: u64,
    pub signed: bool,
}

impl Int {
    fn sign_bit(self) -> u64 {
        1 << (8 * self.bytes - 1)
    }
}

/// The test for an unsigned comparison of A and C.
fn test(op: BinOp) -> &'static str {
    match op {
        BinOp::Eq => "?A=C W",
        BinOp::Ne => "?A#C W",
        BinOp::Lt => "?A<C W",
        BinOp::Le => "?A<=C W",
        BinOp::Gt => "?A>C W",
        BinOp::Ge => "?A>=C W",
        _ => unreachable!("{op:?} is not a comparison"),
    }
}

fn is_comparison(op: BinOp) -> bool {
    use BinOp::*;
    matches!(op, Eq | Ne | Lt | Le | Gt | Ge | Cmp)
}

fn truncate(value: u128, bytes: u64) -> u64 {
    value as u64 & (u64::MAX >> (64 - 8 * bytes))
}

/// The absolute value of a constant, and whether it is negative.
fn absolute(int: Int, value: u128) -> (u64, bool) {
    let value = truncate(value, int.bytes);
    if int.signed && value & int.sign_bit() != 0 {
        (truncate(u128::from(value.wrapping_neg()), int.bytes), true)
    } else {
        (value, false)
    }
}

pub fn lower<'tcx>(
    tcx: TyCtxt<'tcx>,
    instance: Instance<'tcx>,
    body: &'tcx Body<'tcx>,
    data: &mut Data<'tcx>,
) -> Result<String> {
    let mut fx = Lowering {
        tcx,
        instance,
        body,
        data,
        slots: IndexVec::new(),
        location: None,
        result_address: 0,
        frame: 0,
        return_slot: 0,
        save: false,
        check: false,
        live_in: IndexVec::new(),
        impossible: DenseBitSet::new_empty(body.basic_blocks.len()),
        weights: IndexVec::new(),
        moved: vec![],
        unused: DenseBitSet::new_empty(body.local_decls.len()),
        wishes: vec![],
        flags: IndexVec::from_elem(0, &body.local_decls),
        jumps: IndexVec::from_elem(0, &body.basic_blocks),
        starts: IndexVec::new(),
        panics: false,
        raw: false,
        out: Emitter::default(),
    };

    fx.find_impossible();
    // Constants can rule out blocks for these generic arguments. What only they
    // use is never compiled, so they must not refer to it.
    let reachable = mono_reachable_as_bitset(body, tcx, instance);
    let mut blocks = DenseBitSet::new_empty(body.basic_blocks.len());
    let mut todo = vec![BasicBlock::ZERO];
    while let Some(block) = todo.pop() {
        if !blocks.insert(block) {
            continue;
        }
        for next in fx.successors(&body.basic_blocks[block]) {
            assert!(reachable.contains(next), "a jump to an unreachable block");
            fx.jumps[next] += 1;
            todo.push(next);
        }
    }
    fx.weights = weights(body, &blocks);
    let ends = || blocks.iter().map(|b| &body.basic_blocks[b].terminator.kind);
    // A call that does not return is only a jump.
    let calls = ends().any(|end| {
        matches!(
            end,
            TerminatorKind::Call {
                target: Some(_),
                ..
            } | TerminatorKind::Drop { .. }
        )
    });
    let returns = ends().any(|end| matches!(end, TerminatorKind::Return));
    let results_elsewhere = ends().any(|end| match end {
        TerminatorKind::Call { destination, .. } => destination
            .projection
            .iter()
            .any(|elem| matches!(elem, PlaceElem::Deref | PlaceElem::Index(_))),
        _ => false,
    });

    fx.unused = unused_locals(body, &blocks);
    Flags(&mut fx.flags).visit_body(body);

    // The return value and the arguments have fixed places.
    let mut depth = 0;
    let mut fixed = vec![];
    let mut reserved = vec![];
    let mut location = None;
    let mut return_slot = (0, 0);
    // Some functions want the arguments of a closure as a tuple. Calls pass its
    // fields as separate arguments, so these have to be put together.
    let mut spread = vec![];
    let mut add = |size: i64| {
        depth += size;
        (depth - size, depth)
    };
    for local in (0..=body.arg_count).map(Local::from_usize) {
        let ty = fx.mono(body.local_decls[local].ty);
        if body.spread_arg == Some(local) {
            for field in ty.tuple_fields() {
                let slot = add(fx.slot_size(field)?);
                spread.push(slot.1);
                reserved.push(slot);
            }
            // The tuple's own slot is added below, after the last argument.
        } else {
            fixed.push((local, add(fx.slot_size(ty)?)));
        }
        if local == RETURN_PLACE {
            return_slot = add(RETURN_SLOT);
        }
    }
    if instance.def.requires_caller_location(tcx) {
        let slot = add(RETURN_SLOT);
        location = Some(slot.1);
        reserved.push(slot);
    }
    if let Some(tuple) = body.spread_arg {
        let ty = fx.mono(body.local_decls[tuple].ty);
        fixed.push((tuple, add(fx.slot_size(ty)?)));
    }

    fx.save = calls && returns;
    // Without a return, a call that is only a jump can lead here again, too.
    fx.check = calls || !returns;
    if fx.save {
        reserved.push(return_slot);
    }
    let result_address = results_elsewhere.then(|| {
        let slot = add(RETURN_SLOT);
        reserved.push(slot);
        slot.1
    });

    // The others are placed as needed.
    let mut mentioned = DenseBitSet::new_empty(body.local_decls.len());
    let mut sizes = IndexVec::from_elem(0, &body.local_decls);
    for block in blocks.iter() {
        let data = &body.basic_blocks[block];
        for (statement_index, statement) in data.statements.iter().enumerate() {
            if !fx.is_nop(statement) {
                let location = Location {
                    block,
                    statement_index,
                };
                Mentioned(&mut mentioned).visit_statement(statement, location);
            }
        }
        let location = body.terminator_loc(block);
        Mentioned(&mut mentioned).visit_terminator(&data.terminator, location);
    }
    let mut small = DenseBitSet::new_empty(body.local_decls.len());
    for (local, _) in &fixed {
        mentioned.insert(*local);
    }
    for local in mentioned.iter() {
        let ty = fx.mono(body.local_decls[local].ty);
        sizes[local] = fx.slot_size(ty)?;
        if fx.layout(ty)?.size.bytes() <= 8 {
            small.insert(local);
        }
    }
    let locals = Locals::new(tcx, body, &blocks, &small, &fx.weights);
    fx.live_in = locals.live_in.clone();

    // What several jumps to a block have to agree on must be in memory.
    let mut in_memory = locals.borrowed.clone();
    for block in blocks.iter().filter(|block| fx.jumps[*block] != 1) {
        in_memory.union(&locals.live_in[block]);
    }
    in_memory.union(&locals.live_in[BasicBlock::ZERO]);
    for (local, _) in &fixed {
        in_memory.insert(*local);
        mentioned.remove(*local);
    }
    // Set once it is known which locals need slots.
    let mut tracing = false;
    let mut moves: Option<Moves> = None;
    let mut best: Option<Emitter> = None;
    let mut below = vec![];
    let mut homes: Vec<(Local, usize)> = vec![];
    let mut retries = 4;
    loop {
        let wanted = mentioned.iter().filter(|local| {
            in_memory.contains(*local)
                && !below.iter().any(|(other, _)| other == local)
                && !homes.iter().any(|(other, _)| other == local)
        });
        let wanted = wanted
            .map(|local| (local, sizes[local]))
            .collect::<Vec<_>>();
        let empty = |(_, size): &(Local, i64)| *size == 0;
        let (none, wanted): (Vec<_>, Vec<_>) = wanted.into_iter().partition(empty);
        let layout = match &moves {
            Some(moves) => Layout::Short(moves),
            None if tracing => Layout::Unshared,
            None => Layout::Dense,
        };
        let (depths, size) = locals.place(layout, fixed.clone(), &reserved, wanted.clone());
        fx.frame = size;
        let mut next = VIRTUAL;
        fx.slots = depths
            .iter_enumerated()
            .map(|(local, depth)| {
                depth.map_or_else(
                    || {
                        next += sizes[local] + 2;
                        next - sizes[local] - 2
                    },
                    |depth| size - depth,
                )
            })
            .collect();
        for (local, _) in none {
            fx.slots[local] = 0;
        }
        for (local, offset) in &below {
            fx.slots[*local] = *offset;
        }
        fx.moved.clear();
        fx.out.homes = homes.iter().map(|(_, index)| index + 1).max().unwrap_or(0);
        for &(local, index) in &homes {
            if depths[local].is_some() {
                fx.moved.push((local, fx.slots[local]));
            }
            fx.slots[local] = home(index);
        }
        fx.wishes.clear();
        fx.location = location.map(|depth| size - depth);
        fx.return_slot = size - return_slot.1;
        fx.result_address = result_address.map_or(0, |depth| size - depth);
        fx.out.exposed = locals
            .borrowed
            .iter()
            .filter(|local| sizes[*local] > 0 && depths[*local].is_some())
            .map(|local| (fx.slots[local], fx.slots[local] + sizes[local]))
            .collect();
        fx.function(&spread)?;
        let out = std::mem::take(&mut fx.out);
        if !out.spilled.is_empty() {
            if best.is_some() {
                if retries == 0 {
                    break;
                }
                retries -= 1;
            }
            let before = in_memory.count();
            for offset in out.spilled {
                // The last one that starts at or before this offset.
                let starts = fx.slots.iter_enumerated().filter(|(_, at)| **at <= offset);
                let (local, _) = starts.max_by_key(|(_, at)| **at).expect("a local");
                in_memory.insert(local);
            }
            assert!(in_memory.count() > before, "no progress");
            continue;
        }
        if tracing && moves.is_none() {
            moves = Some(Moves::new(&out.moves, &depths, &sizes, size, &wanted));
            continue;
        }
        let first = best.is_none();
        if best.as_ref().is_none_or(|best| out.cost < best.cost) {
            best = Some(out);
        }
        if !first {
            break;
        }
        // Now it is known which locals have to be in memory. The next round
        // records how D1 moves between them, and the last one makes use of it.
        fx.wishes.retain(|(local, _)| mentioned.contains(*local));
        below = locals.below_frame(&fx.wishes, &sizes);
        let mut candidates = DenseBitSet::new_empty(body.local_decls.len());
        for local in in_memory.iter() {
            let is_below = below.iter().any(|(other, _)| *other == local);
            let layout = fx.layout(fx.mono(body.local_decls[local].ty))?;
            let is_argument = fixed.iter().any(|(other, _)| *other == local);
            let is_useful = if is_argument {
                local != RETURN_PLACE && locals.uses(local) > 3
            } else {
                mentioned.contains(local)
            };
            if !is_below
                && is_useful
                && matches!(layout.backend_repr, BackendRepr::Scalar(_))
                && small.contains(local)
            {
                candidates.insert(local);
            }
        }
        homes = locals.homes(&candidates);
        tracing = true;
    }
    let (text, shared) = best.expect("the loop only ends with a result").finish();
    fx.data.shared.extend(shared);
    Ok(text)
}

/// See `Lowering::flags`.
struct Flags<'a>(&'a mut IndexVec<Local, usize>);

impl<'tcx> Visitor<'tcx> for Flags<'_> {
    fn visit_place(&mut self, place: &Place<'tcx>, context: PlaceContext, _: Location) {
        self.0[place.local] += match place.projection.first() {
            Some(PlaceElem::Field(FieldIdx::ONE, _)) => 1,
            Some(PlaceElem::Field(..)) => 0,
            None if context.is_mutating_use() && !context.is_borrow() => 0,
            _ => 100,
        };
    }
}

/// Collects the locals that the code of a block refers to.
struct Mentioned<'a>(&'a mut DenseBitSet<Local>);

impl<'tcx> Visitor<'tcx> for Mentioned<'_> {
    fn visit_local(&mut self, local: Local, context: PlaceContext, _: Location) {
        if context.is_use() {
            self.0.insert(local);
        }
    }
}

fn label(block: BasicBlock) -> String {
    format!(".bb{}", block.as_usize())
}

impl<'tcx> Lowering<'_, 'tcx> {
    /// Generates the function's code, for the current choice of slots.
    fn function(&mut self, spread: &[i64]) -> Result<()> {
        let body = self.body;
        self.panics = false;
        self.starts = IndexVec::from_elem(None, &body.basic_blocks);
        self.out.enter(Entry {
            frame: self.frame,
            return_slot: self.return_slot,
            save: self.save,
            check: self.check,
        });
        self.out.new_statement();
        if let Some(tuple) = body.spread_arg {
            let tuple = self.place(tuple.into())?;
            for (i, depth) in spread.iter().enumerate() {
                let layout = self.field(tuple.layout, i);
                let field = tuple.part(tuple.layout.fields.offset(i).bytes(), layout);
                let from = Slot::frame(self.frame - depth, layout);
                self.out.copy_place(&from, &field, layout.size.bytes());
            }
        }
        self.out.weight = 1;
        for (local, from) in self.moved.clone() {
            let to = self.place(local.into())?;
            let bytes = to.layout.size.bytes();
            self.out.clean = true;
            self.out
                .copy_place(&Slot::frame(from, to.layout), &to, bytes);
        }
        self.out.new_statement();
        if self.jumps[BasicBlock::ZERO] > 0 {
            self.starts[BasicBlock::ZERO] = Some(State::cursor_only(self.out.cursor()));
        } else {
            self.starts[BasicBlock::ZERO] = Some(self.out.state.clone());
        }
        // Continue with the block that the last one ends with a jump to, if
        // possible, because that jump then takes no code.
        let mut done = DenseBitSet::new_empty(body.basic_blocks.len());
        let mut todo = vec![BasicBlock::ZERO];
        while let Some(block) = todo.pop() {
            if !done.insert(block) {
                continue;
            }
            let start = self.starts[block].clone().expect("jumped to before");
            self.out.block(label(block), start);
            self.out.weight = self.weights[block];
            let data = &body.basic_blocks[block];
            self.block(block, data)?;
            let next = self.successors(data);
            todo.extend(next.into_iter().filter(|next| !done.contains(*next)));
        }
        if self.panics {
            self.out.label(".panic");
            self.out.op(format_args!("GOVLNG {PANIC}"));
        }
        Ok(())
    }

    fn is_nop(&self, statement: &Statement<'tcx>) -> bool {
        has_no_effect(statement, &self.unused)
    }

    /// Finds the blocks that certainly lead to undefined behavior, which means
    /// that they are never reached.
    fn find_impossible(&mut self) {
        loop {
            let mut changed = false;
            for (block, data) in self.body.basic_blocks.iter_enumerated() {
                let impossible = match &data.terminator.kind {
                    TerminatorKind::Unreachable => true,
                    // Others may not get to their successors.
                    TerminatorKind::Goto { .. } | TerminatorKind::SwitchInt { .. } => {
                        let next = self.successors(data);
                        next.iter().all(|next| self.impossible.contains(*next))
                    }
                    _ => false,
                };
                changed |= impossible && self.impossible.insert(block);
            }
            if !changed {
                break;
            }
        }
    }

    /// The value that a block's final switch is on, if that is a setting of the
    /// compiler. rustc leaves these for the backend.
    fn setting(&self, data: &BasicBlockData<'tcx>) -> Option<u128> {
        let TerminatorKind::SwitchInt { discr, .. } = &data.terminator.kind else {
            return None;
        };
        let mut value = discr;
        if let Some(local) = discr.place().and_then(|place| place.as_local()) {
            // The last assignment before the switch.
            let assign = data.statements.iter().rev().find_map(|s| match &s.kind {
                StatementKind::Assign(assign) => Some(assign),
                _ => None,
            })?;
            match &**assign {
                (dest, Rvalue::Use(operand, _)) if dest.as_local() == Some(local) => {
                    value = operand;
                }
                _ => return None,
            }
        }
        match value {
            Operand::RuntimeChecks(checks) => Some(checks.value(self.tcx.sess).into()),
            _ => None,
        }
    }

    /// Where a switch goes: values with their targets, and all other values.
    fn arms(&self, data: &BasicBlockData<'tcx>) -> (Vec<(u128, BasicBlock)>, Option<BasicBlock>) {
        let TerminatorKind::SwitchInt { targets, .. } = &data.terminator.kind else {
            unreachable!("not a switch");
        };
        if let Some(value) = self.setting(data) {
            return (vec![], Some(targets.target_for_value(value)));
        }
        let mut known = data.mono_successors(self.tcx, self.instance);
        if let (Some(only), None) = (known.next(), known.next()) {
            return (vec![], Some(only));
        }
        let mut arms: Vec<_> = targets.iter().collect();
        arms.retain(|(_, target)| !self.impossible.contains(*target));
        let mut otherwise = Some(targets.otherwise());
        if self.impossible.contains(targets.otherwise()) {
            otherwise = arms.pop().map(|(_, target)| target);
        }
        (arms, otherwise)
    }

    /// The blocks that the code for this one jumps to. The last jump is to the
    /// last one.
    fn successors(&self, data: &BasicBlockData<'tcx>) -> Vec<BasicBlock> {
        match &data.terminator.kind {
            TerminatorKind::SwitchInt { .. } => {
                let (arms, otherwise) = self.arms(data);
                arms.iter().map(|arm| arm.1).chain(otherwise).collect()
            }
            TerminatorKind::Goto { target, .. }
            | TerminatorKind::Assert { target, .. }
            | TerminatorKind::Drop { target, .. } => vec![*target],
            TerminatorKind::Call { target, .. } => target.iter().copied().collect(),
            _ => vec![],
        }
    }

    fn block(&mut self, block: BasicBlock, data: &BasicBlockData<'tcx>) -> Result<()> {
        if self.impossible.contains(block) {
            self.panic();
            return Ok(());
        }
        let last = data.statements.iter().rposition(|s| !self.is_nop(s));
        for (i, statement) in data.statements.iter().enumerate() {
            if self.is_nop(statement) {
                continue;
            }
            self.out.new_statement();
            if Some(i) == last
                && let Some(condition) = self.condition(statement, data)?
            {
                return self.branch_on(&condition, data);
            }
            if Some(i) == last && self.compute_or_panic(statement, &data.terminator.kind)? {
                return Ok(());
            }
            self.statement(statement)?;
        }
        self.out.new_statement();
        self.terminator(data)
    }

    /// Computes the value of this statement as a condition, if only the end of
    /// the block needs it.
    fn condition(
        &mut self,
        statement: &Statement<'tcx>,
        data: &BasicBlockData<'tcx>,
    ) -> Result<Option<Condition>> {
        let (StatementKind::Assign(assign), Some(operand)) = (
            &statement.kind,
            match &data.terminator.kind {
                TerminatorKind::SwitchInt { discr, .. } => Some(discr),
                TerminatorKind::Assert { cond, .. } => Some(cond),
                _ => None,
            },
        ) else {
            return Ok(None);
        };
        let (dest, value) = &**assign;
        let Some(dest) = dest.as_local() else {
            return Ok(None);
        };
        // Locals without a slot are only used where their value is known, so
        // nothing after a jump can need this one unless it is live there.
        if operand.place().and_then(|place| place.as_local()) != Some(dest)
            || self.slots[dest] < VIRTUAL
            || (self.successors(data).iter()).any(|next| self.live_in[*next].contains(dest))
        {
            return Ok(None);
        }
        match value {
            Rvalue::BinaryOp(op, operands) if is_comparison(*op) && *op != BinOp::Cmp => {
                let (left, right) = &**operands;
                let ty = self.operand_ty(left);
                let size = self.layout(ty)?.size.bytes();
                if size > 8 || ty.is_any_ptr() && size > 4 && !matches!(op, BinOp::Eq | BinOp::Ne) {
                    return Ok(None);
                }
                let int = self.int(ty)?;
                let test = self.comparison(*op, int, left, right)?;
                Ok(Some(Condition {
                    test,
                    values: (1, 0),
                }))
            }
            Rvalue::Discriminant(place) => {
                let place = self.place(*place)?;
                self.option_test(&place)
            }
            _ => Ok(None),
        }
    }

    /// Ends a block according to a condition.
    fn branch_on(&mut self, condition: &Condition, data: &BasicBlockData<'tcx>) -> Result<()> {
        let test = &condition.test;
        if let TerminatorKind::Assert {
            expected, target, ..
        } = &data.terminator.kind
        {
            let test = if *expected {
                opposite(test)
            } else {
                test.clone()
            };
            self.panic_if(&test);
            self.goto(*target);
            return Ok(());
        }
        let (arms, otherwise) = self.arms(data);
        let find = |value| {
            let arm = arms.iter().find(|arm| arm.0 == value);
            arm.map(|arm| arm.1).or(otherwise)
        };
        let (yes, no) = (find(condition.values.0), find(condition.values.1));
        match (yes, no) {
            (Some(yes), Some(no)) if yes == no => self.goto(yes),
            // End with the jump that `successors` expects to be last.
            (Some(yes), Some(no)) if Some(yes) == otherwise => {
                self.jump(no, Some(&opposite(test)));
                self.goto(yes);
            }
            (Some(yes), Some(no)) => {
                self.jump(yes, Some(test));
                self.goto(no);
            }
            _ => self.panic(),
        }
        // The other blocks cannot be reached from here, but others may expect
        // that they have been.
        for next in self.successors(data) {
            self.start(next);
        }
        Ok(())
    }

    /// Records what is known when jumping to a block, unless an earlier jump did.
    fn start(&mut self, target: BasicBlock) {
        if self.starts[target].is_none() {
            self.starts[target] = Some(if self.jumps[target] == 1 {
                self.out.state.clone()
            } else {
                State::cursor_only(self.out.cursor())
            });
        }
    }

    /// Jumps to a block, if `test` holds.
    fn jump(&mut self, target: BasicBlock, test: Option<&str>) {
        if let Some(start) = &self.starts[target] {
            let cursor = start.cursor;
            self.out.seek(cursor, None);
        }
        self.start(target);
        let label = label(target);
        match test {
            Some(test) => self.out.op(format_args!(".branch {label} {test}")),
            None => self.out.op(format_args!(".jump {label}")),
        }
    }

    fn goto(&mut self, target: BasicBlock) {
        self.jump(target, None);
    }

    fn panic_if(&mut self, test: &str) {
        self.panics = true;
        self.out.op(format_args!(".branch .panic {test}"));
    }

    pub fn panic(&mut self) {
        self.panics = true;
        self.out.op(".jump .panic");
    }

    pub fn typing_env(&self) -> ty::TypingEnv<'tcx> {
        ty::TypingEnv::fully_monomorphized()
    }

    fn mono<T: ty::TypeFoldable<TyCtxt<'tcx>>>(&self, value: T) -> T {
        self.instance.instantiate_mir_and_normalize_erasing_regions(
            self.tcx,
            self.typing_env(),
            ty::EarlyBinder::bind(self.tcx, value),
        )
    }

    pub fn layout(&self, ty: Ty<'tcx>) -> Result<TyAndLayout<'tcx>> {
        let layout = self.tcx.layout_of(self.typing_env().as_query_input(ty));
        layout.map_err(|_| format!("the layout of {ty}"))
    }

    /// The nibbles a local, argument or return value takes up in a frame.
    fn slot_size(&self, ty: Ty<'tcx>) -> Result<i64> {
        let layout = self.layout(ty)?;
        if !layout.is_sized() || layout.align.bytes() > SLOT_ALIGN {
            return Err(format!("a local of type {ty}"));
        }
        Ok(2 * layout.size.bytes().next_multiple_of(SLOT_ALIGN) as i64)
    }

    /// Integers, and what behaves like unsigned ones.
    pub fn int(&self, ty: Ty<'tcx>) -> Result<Int> {
        if !(ty.is_integral() || ty.is_bool() || ty.is_char() || ty.is_any_ptr()) {
            return Err(format!("arithmetic on {ty}"));
        }
        match self.layout(ty)?.size.bytes() {
            bytes @ 1..=8 => Ok(Int {
                bytes,
                signed: matches!(ty.kind(), ty::Int(_)),
            }),
            _ => Err(format!("arithmetic on {ty}")),
        }
    }

    pub fn operand_ty(&self, operand: &Operand<'tcx>) -> Ty<'tcx> {
        self.mono(operand.ty(self.body, self.tcx))
    }

    pub fn field(&self, layout: TyAndLayout<'tcx>, index: usize) -> TyAndLayout<'tcx> {
        layout.field(&LayoutCx::new(self.tcx, self.typing_env()), index)
    }

    fn variant(&self, layout: TyAndLayout<'tcx>, index: VariantIdx) -> TyAndLayout<'tcx> {
        layout.for_variant(&LayoutCx::new(self.tcx, self.typing_env()), index)
    }

    pub fn place(&self, place: Place<'tcx>) -> Result<Slot<'tcx>> {
        let layout = self.layout(self.mono(self.body.local_decls[place.local].ty))?;
        let mut slot = Slot::frame(self.slots[place.local], layout);
        for elem in place.projection {
            match elem {
                PlaceElem::Deref => {
                    let target = slot.layout.ty.builtin_deref(true);
                    let target = target.ok_or("this kind of dereference")?;
                    slot = slot.deref(self.layout(target)?)?;
                }
                PlaceElem::Field(field, _) => {
                    let layout = self.field(slot.layout, field.as_usize());
                    if layout.is_unsized() && self.is_dyn(layout.ty) {
                        return Err("a trait object as a field".into());
                    }
                    let offset = slot.layout.fields.offset(field.as_usize());
                    slot = slot.part(offset.bytes(), layout);
                }
                PlaceElem::Downcast(_, variant) => {
                    slot.layout = self.variant(slot.layout, variant);
                }
                PlaceElem::Index(local) => {
                    slot.layout = self.field(slot.layout, 0);
                    let stride = slot.layout.size.bytes();
                    slot.indices.push((self.slots[local], stride));
                }
                PlaceElem::ConstantIndex {
                    offset, from_end, ..
                } => {
                    let array = slot.layout;
                    slot.layout = self.field(array, 0);
                    let stride = slot.layout.size.bytes();
                    if from_end && array.is_unsized() {
                        slot.index_from_end(offset, stride);
                    } else {
                        // For arrays, it is never from the end.
                        slot.offset += 2 * (offset * stride) as i64;
                    }
                }
                PlaceElem::Subslice { from, to, from_end } => {
                    let elem = self.field(slot.layout, 0);
                    slot.offset += 2 * (from * elem.size.bytes()) as i64;
                    if from_end {
                        slot.shorten(from + to);
                    } else {
                        slot.layout = self.layout(Ty::new_array(self.tcx, elem.ty, to - from))?;
                    }
                }
                PlaceElem::OpaqueCast(ty) | PlaceElem::UnwrapUnsafeBinder(ty) => {
                    slot.layout = self.layout(self.mono(ty))?;
                }
                _ => return Err(format!("place projection {elem:?}")),
            }
        }
        if slot.layout.is_sized() {
            // It belongs to the slice that this is an element of.
            slot.meta = None;
        }
        Ok(slot)
    }

    pub fn is_dyn(&self, ty: Ty<'tcx>) -> bool {
        let tail = self.tcx.struct_tail_for_codegen(ty, self.typing_env());
        matches!(tail.kind(), ty::Dynamic(..))
    }

    fn constant(&mut self, value: ConstValue, ty: Ty<'tcx>) -> Result<Value<'tcx>> {
        let (id, offset, meta) = match value {
            ConstValue::ZeroSized => return Ok(Value::Number(0, 0)),
            ConstValue::Scalar(Scalar::Int(int)) => {
                return Ok(Value::Number(int.to_bits(int.size()), int.size().bytes()));
            }
            ConstValue::Scalar(Scalar::Ptr(pointer, _)) => {
                let (provenance, offset) = pointer.prov_and_relative_offset();
                (provenance.alloc_id(), offset, None)
            }
            ConstValue::Slice { alloc_id, meta } => (alloc_id, rustc_abi::Size::ZERO, Some(meta)),
            ConstValue::Indirect { alloc_id, offset } => {
                let layout = self.layout(ty)?;
                return match self.data.address(alloc_id, offset)? {
                    Address::Number(_) => Ok(Value::Number(0, 0)),
                    Address::Symbol(symbol, offset) => Ok(Value::Place(Slot {
                        base: Base::Symbol(symbol),
                        ..Slot::frame(2 * offset as i64, layout)
                    })),
                };
            }
        };
        Ok(match (self.data.address(id, offset)?, meta) {
            (Address::Number(n), None) => Value::Number(n.into(), 4),
            (Address::Number(n), Some(len)) => Value::Number((len << 32 | n).into(), 8),
            (Address::Symbol(symbol, offset), _) => Value::Pointer(symbol, offset, meta),
        })
    }

    pub fn value(&mut self, operand: &Operand<'tcx>) -> Result<Value<'tcx>> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => Ok(Value::Place(self.place(*place)?)),
            Operand::Constant(constant) => {
                let value = self
                    .mono(constant.const_)
                    .eval(self.tcx, self.typing_env(), constant.span)
                    .map_err(|_| "an erroneous constant")?;
                self.constant(value, self.operand_ty(operand))
            }
            Operand::RuntimeChecks(checks) => {
                Ok(Value::Number(checks.value(self.tcx.sess).into(), 1))
            }
        }
    }

    /// Loads an operand of at most 8 bytes. Keeps A if the register is C.
    pub fn load(&mut self, reg: Reg, operand: &Operand<'tcx>) -> Result<()> {
        match self.value(operand)? {
            Value::Place(slot) => {
                let bytes = slot.layout.size.bytes();
                if self.raw {
                    self.out.load_place_raw(reg, &slot, bytes);
                } else {
                    self.out.load_place(reg, &slot, bytes);
                }
                return Ok(());
            }
            Value::Number(bits, _) => self.out.const_c(bits as u64),
            Value::Pointer(symbol, offset, None) => self.out.symbol_c(&symbol, offset),
            Value::Pointer(_, _, Some(_)) => return Err("arithmetic on a slice pointer".into()),
        }
        if reg == Reg::A {
            self.out.copy_c_to_a();
        }
        Ok(())
    }

    /// Loads A and C.
    pub fn load_both(&mut self, left: &Operand<'tcx>, right: &Operand<'tcx>) -> Result<()> {
        // Loading A must not destroy the right operand.
        if self.is_held(right, Reg::A)
            && let Value::Place(slot) = self.value(left)?
            && Emitter::loading_keeps_c(&slot)
        {
            self.load(Reg::C, right)?;
            return self.load(Reg::A, left);
        }
        self.load(Reg::A, left)?;
        self.load(Reg::C, right)
    }

    /// Loads A and C for an operation that computes each bit of the result only
    /// from that bit and lower ones. So the rest may be garbage, if it also may
    /// be in the result.
    fn load_operands(&mut self, left: &Operand<'tcx>, right: &Operand<'tcx>) -> Result<()> {
        self.raw = !self.out.clean;
        let result = self.load_both(left, right);
        self.raw = false;
        result
    }

    /// Whether this register is the only one that holds an operand.
    fn is_held(&self, operand: &Operand<'tcx>, reg: Reg) -> bool {
        let slot = operand.place().and_then(|place| self.place(place).ok());
        slot.is_some_and(|slot| {
            let bytes = slot.layout.size.bytes();
            slot.frame_offset()
                .is_some_and(|at| self.out.held(at, bytes) == Some(reg))
        })
    }

    /// Whether an operation that allows it is better done with its operands
    /// exchanged.
    fn should_swap(&self, left: &Operand<'tcx>, right: &Operand<'tcx>) -> bool {
        self.is_held(right, Reg::A) && !self.is_held(left, Reg::A)
            || self.is_held(left, Reg::C) && !self.is_held(right, Reg::C)
            // Constants go to C first.
            || left.place().is_none() && right.place().is_some()
    }

    /// Stores a value, or as much of it as fits in `dest`.
    fn store_value(&mut self, dest: &Slot<'tcx>, value: &Value<'tcx>) {
        let bytes = dest.layout.size.bytes();
        match value {
            Value::Place(from) => self.out.copy_place(from, dest, bytes),
            Value::Number(bits, size) => {
                for at in (0..bytes.min(*size)).step_by(8) {
                    if let Some(offset) = dest.frame_offset() {
                        self.out.prepare_store(offset + 2 * at as i64);
                    }
                    self.out.const_c((bits >> (8 * at)) as u64);
                    let part = dest.part(at, dest.layout);
                    self.out.put(Reg::C, &part, (bytes - at).min(8));
                }
            }
            Value::Pointer(symbol, offset, len) => {
                if let Some(offset) = dest.frame_offset() {
                    let first = if len.is_some() { 8 } else { 0 };
                    self.out.prepare_store(offset + first);
                }
                if let Some(len) = len
                    && bytes == 8
                    && dest.frame_offset().is_some_and(|at| at >= VIRTUAL)
                {
                    // Each half in its own register.
                    self.out.const_c(*len);
                    self.out.copy_c_to_a();
                    self.out.put(Reg::A, &dest.part(4, dest.layout), 4);
                    self.out.symbol_c(symbol, *offset);
                    self.out.put(Reg::C, dest, 4);
                    return;
                }
                // The length first, because it leaves most of C 0.
                if let Some(len) = len
                    && bytes == 8
                {
                    self.out.const_c(*len);
                    self.out.put(Reg::C, &dest.part(4, dest.layout), 4);
                }
                self.out.symbol_c(symbol, *offset);
                self.out.put(Reg::C, dest, 4);
            }
        }
    }

    pub fn copy(&mut self, dest: &Slot<'tcx>, operand: &Operand<'tcx>) -> Result<()> {
        let value = self.value(operand)?;
        self.store_value(dest, &value);
        Ok(())
    }

    /// The source location that `Location::caller()` gives at `source`.
    fn caller_location(&mut self, source: SourceInfo) -> Result<Value<'tcx>> {
        enum Found {
            Argument(i64),
            Constant(ConstValue),
        }
        let argument = self.location.map(Found::Argument);
        let tcx = self.tcx;
        let found = self
            .body
            .caller_location_span(source, argument, tcx, |span| {
                let start = tcx.sess.source_map().lookup_char_pos(topmost(span).lo());
                let file = start
                    .file
                    .name
                    .display(RemapPathScopeComponents::MACRO)
                    .to_string_lossy();
                let file = Symbol::intern(short_path(&file));
                let (line, column) = (start.line as u32, start.col_display as u32 + 1);
                Found::Constant(tcx.const_caller_location(file, line, column))
            });
        let ty = tcx.caller_location_ty();
        match found {
            Found::Argument(slot) => Ok(Value::Place(Slot::frame(slot, self.layout(ty)?))),
            Found::Constant(value) => self.constant(value, ty),
        }
    }

    fn statement(&mut self, statement: &Statement<'tcx>) -> Result<()> {
        match &statement.kind {
            StatementKind::Assign(assign) => self.assign(assign.0, &assign.1),
            StatementKind::Intrinsic(intrinsic) => match **intrinsic {
                NonDivergingIntrinsic::Assume(_) => Ok(()),
                NonDivergingIntrinsic::CopyNonOverlapping(ref copy) => {
                    self.memory_copy(&copy.src, &copy.dst, &copy.count, false)
                }
            },
            StatementKind::SetDiscriminant {
                place,
                variant_index,
            } => {
                let place = self.place(**place)?;
                self.set_discriminant(&place, *variant_index)
            }
            // The rest only informs the borrow checker, Miri or debuggers.
            _ => Ok(()),
        }
    }

    fn assign(&mut self, dest: Place<'tcx>, value: &Rvalue<'tcx>) -> Result<()> {
        let dest = self.place(dest)?;
        self.out.clean = dest.frame_offset().is_some_and(|at| at >= VIRTUAL);
        let bytes = dest.layout.size.bytes();
        let result = match value {
            Rvalue::Use(operand, _) => return self.copy(&dest, operand),
            Rvalue::BinaryOp(op, operands) => {
                let (left, right) = &**operands;
                let ty = self.operand_ty(left);
                if ty.is_any_ptr() {
                    let result = self.pointer_binary(*op, ty, left, right)?;
                    self.out.put(result, &dest, bytes);
                    return Ok(());
                }
                if is_comparison(*op) && self.layout(ty)?.size.bytes() == 16 {
                    let signed = matches!(ty.kind(), ty::Int(_));
                    let result = self.compare_128(*op, signed, left, right)?;
                    self.out.put(result, &dest, bytes);
                    return Ok(());
                }
                let int = self.int(ty)?;
                let checked = match op {
                    BinOp::AddWithOverflow => Some('+'),
                    BinOp::SubWithOverflow => Some('-'),
                    BinOp::MulWithOverflow => Some('*'),
                    _ => None,
                };
                if let Some(op) = checked {
                    if op == '*' {
                        let overflow = self.checked_multiply(int, left, right)?;
                        self.out.test_to_c(overflow);
                    } else {
                        self.load_both(left, right)?;
                        self.checked(op, int);
                    }
                    let flag = dest.layout.fields.offset(1).bytes();
                    self.out.store_place(Reg::A, &dest, int.bytes);
                    let flag = dest.part(flag, dest.layout);
                    self.out.put(Reg::C, &flag, 1);
                    return Ok(());
                }
                self.binary(*op, int, left, right)?
            }
            Rvalue::UnaryOp(UnOp::PtrMetadata, operand) => {
                match self.value(operand)? {
                    _ if bytes == 0 => {}
                    Value::Place(slot) => {
                        let meta = slot.part(4, dest.layout);
                        self.out.copy_place(&meta, &dest, bytes);
                    }
                    Value::Number(bits, _) => {
                        self.store_value(&dest, &Value::Number(bits >> 32, bytes));
                    }
                    Value::Pointer(_, _, len) => {
                        let len = len.ok_or("this kind of pointer metadata")?;
                        self.store_value(&dest, &Value::Number(len.into(), bytes));
                    }
                }
                return Ok(());
            }
            Rvalue::UnaryOp(op, operand) => {
                let ty = self.operand_ty(operand);
                let bytes = self.int(ty)?.bytes;
                self.load(Reg::A, operand)?;
                match op {
                    UnOp::Not if ty.is_bool() => {
                        self.out.const_c(1);
                        self.out.op("C=C-A W");
                        self.out.assume_clean(Reg::C, 1);
                        Reg::C
                    }
                    UnOp::Not => {
                        self.out.compute("A=-A-1", bytes);
                        Reg::A
                    }
                    UnOp::Neg => {
                        self.out.compute("A=-A", bytes);
                        Reg::A
                    }
                    UnOp::PtrMetadata => unreachable!("handled above"),
                }
            }
            Rvalue::Cast(CastKind::IntToInt, operand, _)
                if bytes == 16 || self.layout(self.operand_ty(operand))?.size.bytes() == 16 =>
            {
                return self.cast_128(&dest, operand);
            }
            Rvalue::Cast(CastKind::IntToInt, operand, _) => {
                let from = self.int(self.operand_ty(operand))?;
                self.int(dest.layout.ty)?;
                self.load(Reg::A, operand)?;
                self.extend(from, bytes);
                Reg::A
            }
            Rvalue::Cast(
                CastKind::PointerCoercion(PointerCoercion::ReifyFnPointer(_), _),
                operand,
                _,
            ) => {
                let ty = self.operand_ty(operand);
                let ty::FnDef(def_id, args) = ty.kind() else {
                    return Err(format!("a function pointer to {ty}"));
                };
                let env = self.typing_env();
                let args = args.no_bound_vars().ok_or("higher-ranked generics")?;
                let function = Instance::resolve_for_fn_ptr(self.tcx, env, def_id, args)
                    .ok_or("an unresolved function")?;
                let symbol = self.tcx.symbol_name(function).name;
                self.out.symbol_c(symbol, 0);
                Reg::C
            }
            Rvalue::Cast(CastKind::PointerCoercion(PointerCoercion::Unsize, _), operand, to) => {
                return self.unsize(&dest, operand, self.mono(*to));
            }
            Rvalue::Cast(
                CastKind::PointerCoercion(PointerCoercion::ClosureFnPointer(_), _),
                operand,
                _,
            ) => {
                let ty = self.operand_ty(operand);
                let ty::Closure(def_id, args) = ty.kind() else {
                    return Err(format!("a function pointer to {ty}"));
                };
                let kind = ty::ClosureKind::FnOnce;
                let function = Instance::resolve_closure(self.tcx, def_id, args, kind);
                let symbol = self.tcx.symbol_name(function).name;
                self.out.symbol_c(symbol, 0);
                self.out.put(Reg::C, &dest, bytes);
                return Ok(());
            }
            // These only change the type, or drop a pointer's metadata.
            Rvalue::Cast(
                CastKind::PointerCoercion(
                    PointerCoercion::UnsafeFnPointer
                    | PointerCoercion::MutToConstPointer
                    | PointerCoercion::ArrayToPointer,
                    _,
                )
                | CastKind::PointerExposeProvenance
                | CastKind::PointerWithExposedProvenance
                | CastKind::PtrToPtr
                | CastKind::FnPtrToPtr
                | CastKind::Transmute
                | CastKind::Subtype,
                operand,
                _,
            ) => return self.copy(&dest, operand),
            Rvalue::Cast(kind, ..) => return Err(format!("{kind:?} casts")),
            Rvalue::Ref(_, _, place) | Rvalue::RawPtr(_, place) => {
                let place = self.place(*place)?;
                self.out.address(&place);
                if let Some(meta) = place.meta {
                    self.out.load_meta(meta);
                    let part = dest.part(4, dest.layout);
                    self.out.store_place(Reg::C, &part, 4);
                }
                self.out.put(Reg::A, &dest, 4);
                return Ok(());
            }
            Rvalue::CopyForDeref(place) => {
                let place = self.place(*place)?;
                self.out.copy_place(&place, &dest, bytes);
                return Ok(());
            }
            Rvalue::Aggregate(kind, fields) => return self.aggregate(&dest, kind, fields),
            Rvalue::Repeat(value, _) => return self.repeat(&dest, value),
            Rvalue::Discriminant(place) => {
                let place = self.place(*place)?;
                self.discriminant(&place, bytes)?
            }
            _ => return Err("this kind of expression".into()),
        };
        self.out.put(result, &dest, bytes);
        Ok(())
    }

    /// Sign-extends A, if the type is signed. Destroys C.
    pub fn extend(&mut self, from: Int, bytes: u64) {
        if from.signed && bytes > from.bytes {
            // Flipping the sign bit and subtracting it extends it.
            self.out.const_c(from.sign_bit());
            self.out.narrow('+', from.bytes);
            self.out.compute("A=A-C", bytes);
        }
    }

    /// Casts between integers of which at least one has 128 bits.
    fn cast_128(&mut self, dest: &Slot<'tcx>, operand: &Operand<'tcx>) -> Result<()> {
        let from = self.operand_ty(operand);
        if self.layout(from)?.size.bytes() == 16 {
            return self.copy(dest, operand);
        }
        let int = self.int(from)?;
        self.load(Reg::A, operand)?;
        self.extend(int, 8);
        self.out.store_place(Reg::A, dest, 8);
        self.out.op("C=0 W");
        if int.signed {
            // Doubling carries the sign bit out.
            let end = self.out.new_label();
            self.out.op("A=A+A W");
            self.out.op(format_args!("GONC {end}"));
            self.out.op("C=C-1 W");
            self.out.label(&end);
        }
        self.out.put(Reg::C, &dest.part(8, dest.layout), 8);
        Ok(())
    }

    /// Turns a pointer to an array into one to a slice.
    fn unsize(&mut self, dest: &Slot<'tcx>, operand: &Operand<'tcx>, to: Ty<'tcx>) -> Result<()> {
        let from = self.operand_ty(operand);
        let (Some(source), Some(target)) = (from.builtin_deref(true), to.builtin_deref(true))
        else {
            return Err(format!("unsizing {from}"));
        };
        let env = self.typing_env();
        let (source, target) = self
            .tcx
            .struct_lockstep_tails_for_codegen(source, target, env);
        let meta = match (source.kind(), target.kind()) {
            (ty::Array(_, len), ty::Slice(_)) => {
                let len = len.try_to_target_usize(self.tcx);
                Address::Number(len.ok_or("an unknown array length")?)
            }
            (ty::Dynamic(from, _), ty::Dynamic(to, _)) => {
                // Dropping auto traits keeps the vtable.
                let to = to.principal_def_id();
                if to.is_some() && from.principal_def_id() != to {
                    return Err("trait upcasting".into());
                }
                return self.copy(dest, operand);
            }
            (_, ty::Dynamic(traits, _)) => {
                let principal = traits
                    .principal()
                    .map(|p| self.tcx.instantiate_bound_regions_with_erased(p));
                let id = self.tcx.vtable_allocation((source, principal));
                self.data.address(id, rustc_abi::Size::ZERO)?
            }
            _ => return Err(format!("unsizing {from}")),
        };
        self.load(Reg::A, operand)?;
        self.out.put(Reg::A, dest, 4);
        match meta {
            Address::Number(len) => self.out.const_c(len),
            Address::Symbol(symbol, offset) => self.out.symbol_c(&symbol, offset),
        }
        self.out.put(Reg::C, &dest.part(4, dest.layout), 4);
        Ok(())
    }

    fn aggregate(
        &mut self,
        dest: &Slot<'tcx>,
        kind: &AggregateKind<'tcx>,
        fields: &IndexVec<FieldIdx, Operand<'tcx>>,
    ) -> Result<()> {
        if let AggregateKind::RawPtr(..) = kind {
            // The address, then the metadata.
            for (at, field) in (0..).step_by(4).zip(fields) {
                let layout = self.layout(self.operand_ty(field))?;
                self.copy(&dest.part(at, layout), field)?;
            }
            return Ok(());
        }
        let (variant, union_field) = match kind {
            AggregateKind::Adt(_, variant, _, _, field) => (*variant, *field),
            AggregateKind::Array(_) | AggregateKind::Tuple | AggregateKind::Closure(..) => {
                (rustc_abi::FIRST_VARIANT, None)
            }
            _ => return Err("coroutines".into()),
        };
        let layout = self.variant(dest.layout, variant);
        for (index, field) in fields.iter_enumerated() {
            let index = union_field.unwrap_or(index).as_usize();
            let part = dest.part(
                layout.fields.offset(index).bytes(),
                self.field(layout, index),
            );
            self.copy(&part, field)?;
        }
        self.set_discriminant(dest, variant)
    }

    /// Fills an array with copies of one value.
    fn repeat(&mut self, dest: &Slot<'tcx>, value: &Operand<'tcx>) -> Result<()> {
        let elem = self.field(dest.layout, 0);
        let (total, stride) = (dest.layout.size.bytes(), elem.size.bytes());
        if total == 0 {
            return Ok(());
        }
        // The loop copies the array onto its own later part, 8 bytes at a time.
        let start = 8u64.next_multiple_of(stride).min(total);
        let value = self.value(value)?;
        if let Value::Number(bits, size @ (1 | 2 | 4 | 8)) = value
            && size == stride
        {
            let ones = u64::MAX / (u64::MAX >> (64 - 8 * size));
            let pattern = truncate(bits, size).wrapping_mul(ones);
            if total > 32 {
                self.out.fill_place(dest, pattern, total);
                return Ok(());
            }
            for at in (0..total).step_by(8) {
                let bytes = (total - at).min(8);
                let part = dest.part(at, dest.layout);
                self.out.const_c(truncate(pattern.into(), bytes));
                self.out.put(Reg::C, &part, bytes);
            }
            return Ok(());
        }
        for at in (0..start).step_by(stride as usize) {
            self.store_value(&dest.part(at, elem), &value);
        }
        if start < total {
            self.out.address_to_r0(&dest.part(start, elem));
            self.out.point(dest);
            self.out.const_c(total - start);
            self.out.op("B=C A");
            self.out.copy_forward();
        }
        Ok(())
    }

    /// The type and place of an enum's tag.
    fn tag(&self, place: &Slot<'tcx>) -> Result<Option<(Int, Slot<'tcx>)>> {
        let Variants::Multiple { tag, tag_field, .. } = &place.layout.variants else {
            return Ok(None);
        };
        let int = Int {
            bytes: tag.size(&self.tcx).bytes(),
            signed: matches!(tag.primitive(), Primitive::Int(_, Signedness::Signed)),
        };
        if int.bytes > 8 {
            return Err("a 128-bit enum tag".into());
        }
        let offset = place.layout.fields.offset(tag_field.as_usize()).bytes();
        Ok(Some((int, place.part(offset, place.layout))))
    }

    /// Loads the discriminant, for a type of `bytes` bytes.
    fn discriminant(&mut self, place: &Slot<'tcx>, bytes: u64) -> Result<Reg> {
        let ty = place.layout.ty;
        let Some((int, tag)) = self.tag(place)? else {
            let value = match place.layout.variants {
                Variants::Single { index } if !place.layout.is_uninhabited() => {
                    ty.discriminant_for_variant(self.tcx, index)
                }
                _ => None,
            };
            self.out.const_c(value.map_or(0, |d| d.val as u64));
            return Ok(Reg::C);
        };
        if let Some(condition) = self.option_test(place)? {
            match condition.values {
                (1, 0) => self.out.test_to_c(&condition.test),
                (0, 1) => self.out.test_to_c(&opposite(&condition.test)),
                values => unreachable!("the discriminants of an option are {values:?}"),
            }
            return Ok(Reg::C);
        }
        self.out.load_place(Reg::A, &tag, int.bytes);
        let Variants::Multiple {
            tag_encoding:
                TagEncoding::Niche {
                    untagged_variant,
                    niche_variants,
                    niche_start,
                },
            ..
        } = &place.layout.variants
        else {
            self.extend(int, bytes);
            return Ok(Reg::A);
        };
        // Tags from `niche_start` on stand for the `niche_variants`. All other
        // values belong to the untagged variant's data.
        let first = u64::from(niche_variants.start.as_u32());
        let count = u64::from(niche_variants.last.as_u32()) - first;
        let (niche, end) = (self.out.new_label(), self.out.new_label());
        self.out.const_c(truncate(*niche_start, int.bytes));
        self.out.narrow('-', int.bytes);
        self.out.const_c(count);
        self.out.branch_if("?A<=C W", &niche);
        self.out.const_c(untagged_variant.as_u32().into());
        self.out.op(format_args!("GOTO {end}"));
        self.out.label(&niche);
        self.out.const_c(first);
        self.out.op("C=C+A W");
        self.out.label(&end);
        // Variant numbers are small.
        self.out.assume_clean(Reg::C, bytes);
        Ok(Reg::C)
    }

    /// For enums like `Option` whose first two variants, 0 and 1, are told apart
    /// by whether a tag has one particular value: a test for that.
    fn option_test(&mut self, place: &Slot<'tcx>) -> Result<Option<Condition>> {
        let Some((int, tag)) = self.tag(place)? else {
            return Ok(None);
        };
        let Variants::Multiple {
            tag_encoding:
                TagEncoding::Niche {
                    untagged_variant,
                    niche_variants,
                    niche_start,
                },
            ..
        } = &place.layout.variants
        else {
            return Ok(None);
        };
        let first = niche_variants.start.as_u32();
        let other = untagged_variant.as_u32();
        if niche_variants.last.as_u32() != first || first + other != 1 {
            return Ok(None);
        }
        let niche = truncate(*niche_start, int.bytes);
        let field = if int.bytes == 1 {
            self.out.load_place_raw(Reg::A, &tag, 1);
            "B"
        } else {
            self.out.load_place(Reg::A, &tag, int.bytes);
            "W"
        };
        let test = match niche {
            0 => format!("?A=0 {field}"),
            _ if int.bytes == 1 => {
                self.out.const_byte(niche as u8);
                "?A=C B".into()
            }
            _ => {
                self.out.const_c(niche);
                "?A=C W".into()
            }
        };
        Ok(Some(Condition {
            test,
            values: (first.into(), other.into()),
        }))
    }

    fn set_discriminant(&mut self, place: &Slot<'tcx>, variant: VariantIdx) -> Result<()> {
        let Some((int, tag)) = self.tag(place)? else {
            return Ok(());
        };
        let Variants::Multiple { tag_encoding, .. } = &place.layout.variants else {
            unreachable!("only these have a tag");
        };
        let value = match tag_encoding {
            TagEncoding::Direct => {
                let ty = place.layout.ty;
                let discriminant = ty.discriminant_for_variant(self.tcx, variant);
                discriminant.ok_or("coroutines")?.val
            }
            TagEncoding::Niche {
                untagged_variant, ..
            } if *untagged_variant == variant => return Ok(()),
            TagEncoding::Niche {
                niche_variants,
                niche_start,
                ..
            } => {
                let index = variant.as_u32().wrapping_sub(niche_variants.start.as_u32());
                niche_start.wrapping_add(index.into())
            }
        };
        self.out.const_c(truncate(value, int.bytes));
        self.out.put(Reg::C, &tag, int.bytes);
        Ok(())
    }

    fn pointer_binary(
        &mut self,
        op: BinOp,
        ty: Ty<'tcx>,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<Reg> {
        if op == BinOp::Offset {
            let target = ty.builtin_deref(true).expect("offsets are from pointers");
            self.offset(left, right, target)?;
            return Ok(Reg::A);
        }
        let int = self.int(ty)?;
        if int.bytes > 4 && !matches!(op, BinOp::Eq | BinOp::Ne) {
            return Err("ordering of wide pointers".into());
        }
        self.binary(op, int, left, right)
    }

    /// Sets A to `pointer + count * size_of::<target>()`.
    pub fn offset(
        &mut self,
        pointer: &Operand<'tcx>,
        count: &Operand<'tcx>,
        target: Ty<'tcx>,
    ) -> Result<()> {
        let size = self.layout(target)?.size.bytes();
        self.raw = !self.out.clean;
        if size.is_power_of_two() {
            self.load(Reg::A, count)?;
            self.out.shift_left_by(size.ilog2(), "W");
        } else {
            self.load(Reg::C, count)?;
            self.out.times(size, "W");
        }
        let loaded = self.load(Reg::C, pointer);
        self.raw = false;
        loaded?;
        self.out.compute("A=A+C", 4);
        Ok(())
    }

    /// Loads A and C so that comparing them as unsigned numbers compares the
    /// operands. For single bytes, only the lowest ones are set.
    fn load_for_comparison(
        &mut self,
        op: BinOp,
        int: Int,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<()> {
        if !int.signed || matches!(op, BinOp::Eq | BinOp::Ne) {
            return self.load_both(left, right);
        }
        // Flipping the sign bits turns this into an unsigned comparison.
        let sign = int.sign_bit();
        if let Value::Number(right, _) = self.value(right)? {
            self.load(Reg::A, left)?;
            self.out.const_c(sign);
            self.out.narrow('+', int.bytes);
            self.out.const_c(truncate(right, int.bytes) ^ sign);
            return Ok(());
        }
        self.load(Reg::A, left)?;
        self.out.const_c(sign);
        self.out.narrow('+', int.bytes);
        self.out.op("R0=A");
        self.load(Reg::A, right)?;
        self.out.const_c(sign);
        self.out.narrow('+', int.bytes);
        self.out.ops(&["C=A W", "A=R0"]);
        Ok(())
    }

    /// Prepares a comparison and returns a test for its result.
    fn comparison(
        &mut self,
        op: BinOp,
        int: Int,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<String> {
        let (op, left, right) = if self.should_swap(left, right) {
            let op = match op {
                BinOp::Lt => BinOp::Gt,
                BinOp::Le => BinOp::Ge,
                BinOp::Gt => BinOp::Lt,
                BinOp::Ge => BinOp::Le,
                other => other,
            };
            (op, right, left)
        } else {
            (op, left, right)
        };
        if let (BinOp::Eq | BinOp::Ne, Value::Number(0, _)) = (op, self.value(right)?) {
            let sign = if op == BinOp::Eq { '=' } else { '#' };
            if int.bytes == 1 {
                let reg = self.load_low(left)?;
                return Ok(format!("?{reg}{sign}0 B"));
            }
            self.load(Reg::A, left)?;
            return Ok(format!("?A{sign}0 W"));
        }
        if int.bytes == 1 && (!int.signed || matches!(op, BinOp::Eq | BinOp::Ne)) {
            // Nothing above the byte matters.
            self.raw = true;
            let result = self.load_both(left, right);
            self.raw = false;
            result?;
            return Ok(test(op).replace('W', "B"));
        }
        self.load_for_comparison(op, int, left, right)?;
        Ok(test(op).into())
    }

    /// Computes into the returned register. Bits above the type's size may be
    /// garbage; storing the result drops them.
    fn binary(
        &mut self,
        op: BinOp,
        int: Int,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<Reg> {
        if op == BinOp::Cmp {
            self.load_for_comparison(op, int, left, right)?;
            self.compare(op);
            return Ok(Reg::C);
        }
        if is_comparison(op) {
            let test = self.comparison(op, int, left, right)?;
            self.out.test_to_c(&test);
            return Ok(Reg::C);
        }

        if matches!(
            op,
            BinOp::Shl | BinOp::ShlUnchecked | BinOp::Shr | BinOp::ShrUnchecked
        ) {
            let left_shift = matches!(op, BinOp::Shl | BinOp::ShlUnchecked);
            return self.shift(left_shift, int, left, right);
        }

        if matches!(op, BinOp::Div | BinOp::Rem) {
            return self.divide(op == BinOp::Rem, int, left, right);
        }

        let is_sub = matches!(op, BinOp::Sub | BinOp::SubUnchecked);
        let (left, right) = if !is_sub && self.should_swap(left, right) {
            (right, left)
        } else {
            (left, right)
        };
        if matches!(op, BinOp::Add | BinOp::AddUnchecked) || is_sub {
            let one = truncate(1, int.bytes);
            let minus_one = truncate(u128::MAX, int.bytes);
            let step = match self.value(right)? {
                Value::Number(n, _) if truncate(n, int.bytes) == one => Some(!is_sub),
                Value::Number(n, _) if truncate(n, int.bytes) == minus_one => Some(is_sub),
                _ => None,
            };
            if let Some(up) = step {
                self.load(Reg::A, left)?;
                self.out
                    .compute(if up { "A=A+1" } else { "A=A-1" }, int.bytes);
                return Ok(Reg::A);
            }
        }
        if matches!(op, BinOp::Mul | BinOp::MulUnchecked)
            && let Value::Number(factor, _) = self.value(right)?
            && let (factor, negative) = absolute(int, factor)
            && is_simple_factor(factor)
        {
            self.raw = !self.out.clean;
            let loaded = self.load(Reg::C, left);
            self.raw = false;
            loaded?;
            let field = match int.bytes {
                1 => "B",
                2 | 4 if self.out.clean => "WP",
                _ => "W",
            };
            if field != "W" {
                self.out.op("A=0 W");
            }
            if field == "WP" {
                self.out.op(format_args!("P= {}", 2 * int.bytes - 1));
            }
            self.out.times(factor, field);
            if negative {
                self.out.op(format_args!("A=-A {field}"));
            }
            if field == "WP" {
                self.out.op("P= 0");
            }
            if field != "W" {
                self.out.assume_clean(Reg::A, int.bytes);
            }
            return Ok(Reg::A);
        }
        self.load_operands(left, right)?;
        let widths = [Reg::A, Reg::C].map(|reg| self.out.is_clean(reg, int.bytes));
        match op {
            BinOp::Add | BinOp::AddUnchecked => self.out.compute("A=A+C", int.bytes),
            BinOp::Sub | BinOp::SubUnchecked => self.out.compute("A=A-C", int.bytes),
            BinOp::Mul | BinOp::MulUnchecked => self.out.multiply(int.bytes),
            BinOp::BitAnd => self.out.op("A=A&C W"),
            BinOp::BitOr => self.out.op("A=A!C W"),
            BinOp::BitXor => self.out.xor(int.bytes),
            _ => return Err(format!("the {op:?} operator")),
        }
        if matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor) && widths == [true, true] {
            self.out.assume_clean(Reg::A, int.bytes);
        }
        Ok(Reg::A)
    }

    /// Shifts A right by a constant.
    fn shift_right_by(&mut self, count: u32) {
        (0..count / 4).for_each(|_| self.out.op("ASR W"));
        (0..count % 4).for_each(|_| self.out.op("ASRB"));
    }

    /// The same for a signed value whose sign bit has been flipped. Undoes that, too.
    fn shift_right_flipped(&mut self, count: u32, int: Int) {
        self.shift_right_by(count);
        self.out.const_c(int.sign_bit() >> count);
        self.out.op("A=A-C W");
    }

    /// Sets C to the result of an unsigned comparison of A and C.
    fn compare(&mut self, op: BinOp) {
        if op != BinOp::Cmp {
            self.out.test_to_c(test(op));
            return;
        }
        let (less, end) = (self.out.new_label(), self.out.new_label());
        self.out.branch_if("?A<C W", &less);
        self.out.test_to_c("?A>C W");
        self.out.op(format_args!("GOTO {end}"));
        self.out.label(&less);
        self.out.ops(&["C=0 W", "C=C-1 W"]);
        self.out.label(&end);
    }

    /// Compares 128-bit integers.
    fn compare_128(
        &mut self,
        op: BinOp,
        signed: bool,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<Reg> {
        self.load_half(Reg::A, left, 0)?;
        self.out.op("R0=A");
        self.load_half(Reg::A, right, 0)?;
        self.out.op("B=A W");
        self.load_half(Reg::A, left, 1)?;
        self.load_half(Reg::C, right, 1)?;
        if signed {
            self.out.op("R1=C");
            self.out.const_c(1 << 63);
            self.out.ops(&["A=A+C W", "D=C W", "C=R1", "C=C+D W"]);
        }
        // The low halves only matter if the high ones are equal.
        let decide = self.out.new_label();
        self.out.branch_if("?A#C W", &decide);
        self.out.ops(&["A=R0", "C=B W"]);
        self.out.label(&decide);
        self.compare(op);
        Ok(Reg::C)
    }

    /// Loads the low (0) or high (1) 8 bytes of a 128-bit operand.
    fn load_half(&mut self, reg: Reg, operand: &Operand<'tcx>, half: u64) -> Result<()> {
        match self.value(operand)? {
            Value::Place(slot) => {
                let part = slot.part(8 * half, slot.layout);
                self.out.load_place(reg, &part, 8);
            }
            Value::Number(bits, _) => {
                self.out.const_c((bits >> (64 * half)) as u64);
                if reg == Reg::A {
                    self.out.op("A=C W");
                }
            }
            Value::Pointer(..) => return Err("a 128-bit pointer".into()),
        }
        Ok(())
    }

    /// Shifts bit by bit, with the count in B and masked to the type's width.
    fn shift(
        &mut self,
        left_shift: bool,
        int: Int,
        value: &Operand<'tcx>,
        count: &Operand<'tcx>,
    ) -> Result<Reg> {
        self.int(self.operand_ty(count))?;
        let arithmetic = int.signed && !left_shift;
        if let Value::Number(count, _) = self.value(count)? {
            const LIMIT: u32 = 10;
            let bits = 8 * int.bytes as u32;
            let count = count as u32 & (bits - 1);
            let few = count / 4 + count % 4 <= LIMIT;
            if arithmetic && count == bits - 1 {
                // Adding the sign bit carries if it is set.
                let end = self.out.new_label();
                self.load(Reg::A, value)?;
                self.out.const_c(int.sign_bit());
                self.out.narrow('+', int.bytes);
                self.out.op("A=0 W");
                self.out.op(format_args!("GONC {end}"));
                self.out.op("A=A-1 W");
                self.out.label(&end);
                return Ok(Reg::A);
            }
            if arithmetic && few {
                self.load(Reg::A, value)?;
                self.out.const_c(int.sign_bit());
                self.out.narrow('+', int.bytes);
                self.shift_right_flipped(count, int);
                return Ok(Reg::A);
            }
            if few && !arithmetic {
                self.load(Reg::A, value)?;
                let width = self.out.is_clean(Reg::A, int.bytes);
                if left_shift {
                    self.out.shift_left_clean(count, int.bytes);
                } else {
                    self.shift_right_by(count);
                    if width {
                        self.out.assume_clean(Reg::A, int.bytes);
                    }
                }
                return Ok(Reg::A);
            }
        }
        self.load(Reg::A, count)?;
        self.out.const_c(8 * int.bytes - 1);
        self.out.ops(&["A=A&C W", "B=A W"]);
        self.load(Reg::A, value)?;
        if arithmetic {
            // Shift with the sign bit flipped, and undo that afterwards.
            self.out.const_c(int.sign_bit());
            self.out.narrow('+', int.bytes);
            self.out.shift_right_signed();
        } else if left_shift {
            self.out.shift_left();
        } else {
            self.out.shift_right();
        }
        Ok(Reg::A)
    }

    /// Computes a quotient or a remainder.
    pub fn divide(
        &mut self,
        remainder: bool,
        int: Int,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<Reg> {
        if let Value::Number(divisor, _) = self.value(right)?
            && let (divisor, negative) = absolute(int, divisor)
            && divisor.is_power_of_two()
        {
            self.load(Reg::A, left)?;
            self.divide_by_power(remainder, int, divisor);
            if negative && !remainder {
                self.out.op("A=-A W");
            }
            return Ok(Reg::A);
        }
        if !int.signed {
            self.load_both(left, right)?;
            self.out.divide(int.bytes);
            return Ok(if remainder { Reg::C } else { Reg::A });
        }
        // Divide the absolute values. The remainder has the sign of the left
        // operand, which R0 keeps, and the quotient that of R0 xor R1.
        self.load(Reg::A, right)?;
        self.extend(int, 8);
        self.out.op("R0=A");
        self.load(Reg::A, left)?;
        self.extend(int, 8);
        self.out.ops(&["C=R0", "R0=A", "R1=C"]);
        self.out.negate_if(Reg::A, Reg::A);
        self.out.negate_if(Reg::C, Reg::C);
        self.out.divide(int.bytes);
        if remainder {
            self.out.op("A=R0");
        } else {
            self.out.ops(&["C=A W", "D=C W", "A=R0", "C=R1"]);
            self.out.xor(8);
            self.out.op("C=D W");
        }
        self.out.negate_if(Reg::C, Reg::A);
        Ok(Reg::C)
    }

    /// Divides A by a power of two. This rounds towards 0, but shifts round down, so
    /// negative numbers first need the largest possible remainder added.
    fn divide_by_power(&mut self, remainder: bool, int: Int, divisor: u64) {
        let rest = divisor - 1;
        let count = divisor.ilog2();
        if !remainder && !int.signed {
            self.shift_right_by(count);
        } else if !remainder {
            let positive = self.out.new_label();
            self.out.const_c(int.sign_bit());
            self.out.narrow('+', int.bytes);
            if rest != 0 {
                // With its sign bit flipped, a negative number is small, so this
                // cannot overflow.
                self.out.op(format_args!("GONC {positive}"));
                self.out.const_c(rest);
                self.out.op("A=A+C W");
                self.out.label(&positive);
            }
            self.shift_right_flipped(count, int);
        } else if rest == 0 {
            self.out.op("A=0 W");
        } else if !int.signed {
            self.out.const_c(rest);
            self.out.op("A=A&C W");
        } else {
            // Doubling carries the sign bit out.
            let positive = self.out.new_label();
            let nibbles = rest.ilog2() / 4 + 1;
            self.out.op("C=A W");
            self.out.op(format_args!("P= {}", 2 * int.bytes - 1));
            self.out.ops(&["C=C+C WP", "P= 0", "C=0 W"]);
            self.out.op(format_args!("GONC {positive}"));
            self.out.op(format_args!("LC({nibbles}) #{rest:X}"));
            self.out.label(&positive);
            self.out.ops(&["B=C W", "A=A+C W"]);
            self.out.const_c(rest);
            self.out.ops(&["A=A&C W", "A=A-B W"]);
        }
    }

    /// `A = left * right`. Returns a test for whether that overflowed.
    fn checked_multiply(
        &mut self,
        int: Int,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<&'static str> {
        if int.bytes == 8 {
            self.load_both(left, right)?;
            self.out.multiply_overflowing(int.signed);
            return Ok("?C#0 W");
        }
        let (left, right) = if left.place().is_none() {
            (right, left)
        } else {
            (left, right)
        };
        let max = truncate(u128::MAX, int.bytes);
        // In any case, the 64-bit product is exact.
        let factor = match self.value(right)? {
            Value::Number(factor, _) => Some(absolute(int, factor)),
            _ => None,
        };
        let Some((factor, negative)) = factor.filter(|(factor, _)| is_simple_factor(*factor))
        else {
            self.load_both(left, right)?;
            if int.signed {
                return Ok(self.out.multiply_signed(int.bytes));
            }
            self.out.multiply(8);
            self.out.const_c(max);
            return Ok("?A>C W");
        };
        if !int.signed {
            self.load(Reg::C, left)?;
            self.out.times(factor, "W");
            self.out.const_c(max);
            return Ok("?A>C W");
        }
        // With the sign bit flipped, this multiplies `left + sign`. Correct that so that
        // the result is `left * right + sign`, which must be from 0 to `max`.
        let sign = int.sign_bit();
        self.load(Reg::A, left)?;
        self.out.const_c(sign);
        self.out.narrow('+', int.bytes);
        self.out.op("C=A W");
        self.out.times(factor, "W");
        if negative {
            self.out.op("A=-A W");
            self.out.const_c(sign * (factor + 1));
            self.out.op("A=A+C W");
        } else if factor == 0 {
            self.out.const_c(sign);
            self.out.op("A=A+C W");
        } else if factor > 1 {
            self.out.const_c(sign * (factor - 1));
            self.out.op("A=A-C W");
        }
        self.out.op("B=A W");
        self.out.const_c(sign);
        self.out.op("A=A-C W");
        self.out.const_c(max);
        Ok("?B>C W")
    }

    /// Computes the first field of a checked operation that `end` checks
    /// for overflow, if nothing else needs to know whether there was one.
    fn compute_or_panic(
        &mut self,
        statement: &Statement<'tcx>,
        end: &TerminatorKind<'tcx>,
    ) -> Result<bool> {
        let (
            StatementKind::Assign(assign),
            TerminatorKind::Assert {
                cond,
                expected: false,
                target,
                ..
            },
        ) = (&statement.kind, end)
        else {
            return Ok(false);
        };
        let (dest, Rvalue::BinaryOp(op, operands)) = &**assign else {
            return Ok(false);
        };
        let op = match op {
            BinOp::AddWithOverflow => '+',
            BinOp::SubWithOverflow => '-',
            BinOp::MulWithOverflow => '*',
            _ => return Ok(false),
        };
        let flag = cond
            .place()
            .filter(|flag| matches!(flag.projection[..], [PlaceElem::Field(FieldIdx::ONE, _)]));
        let Some(result) = dest.as_local() else {
            return Ok(false);
        };
        if flag.is_none_or(|flag| flag.local != result) || self.flags[result] != 1 {
            return Ok(false);
        }
        let (left, right) = &**operands;
        let int = self.int(self.operand_ty(left))?;
        let dest = self.place(*dest)?;
        let field = self.field(dest.layout, 0);
        let dest = dest.part(0, field);
        self.out.clean = dest.frame_offset().is_some_and(|at| at >= VIRTUAL);
        if op != '*' {
            self.load_operands(left, right)?;
        }
        let clean = self.out.is_clean(Reg::A, int.bytes);
        if op == '*' {
            let overflow = self.checked_multiply(int, left, right)?;
            self.panic_if(overflow);
        } else if int.signed {
            let name = if op == '+' { "add" } else { "subtract" };
            let name = format!("{name}_or_panic{}", int.bytes);
            self.out
                .call_shared(&name, |out| checked_signed(out, op, int, true));
            if clean {
                self.out.assume_clean(Reg::A, int.bytes);
            }
        } else {
            self.out.narrow(op, int.bytes);
            self.panic_if("GOC");
        }
        self.out.put(Reg::A, &dest, int.bytes);
        self.out.new_statement();
        self.goto(*target);
        Ok(true)
    }

    /// `A = A op C`, and C = 1 if that overflowed, else 0.
    pub fn checked(&mut self, op: char, int: Int) {
        let clean = self.out.is_clean(Reg::A, int.bytes);
        if int.signed {
            let name = if op == '+' { "add" } else { "subtract" };
            self.out
                .call_shared(&format!("checked_{name}{}", int.bytes), |out| {
                    checked_signed(out, op, int, false);
                });
            self.out.assume_clean(Reg::C, 1);
        } else {
            let end = self.out.new_label();
            self.out.narrow(op, int.bytes);
            self.out.op("C=0 W");
            self.out.carry_to_c(&end);
        }
        if clean {
            self.out.assume_clean(Reg::A, int.bytes);
        }
    }

    fn call(
        &mut self,
        func: &Operand<'tcx>,
        args: &[Spanned<Operand<'tcx>>],
        dest: Place<'tcx>,
        returns: bool,
        source: SourceInfo,
    ) -> Result<()> {
        // The return stack is small, so leave nothing there if nobody returns.
        let jump = if returns { ".call" } else { ".jump" };
        let ty = self.operand_ty(func);
        let sig = ty.fn_sig(self.tcx);
        if sig.c_variadic() {
            return Err("variadic calls".into());
        }
        // The vtable entry to call.
        let mut method = None;
        // `None` means a call through a function pointer.
        let callee = match ty.kind() {
            ty::FnDef(def_id, generics) => {
                let generics = generics.no_bound_vars().ok_or("higher-ranked generics")?;
                let env = self.typing_env();
                let instance =
                    Instance::expect_resolve(self.tcx, env, def_id, generics, source.span);
                match instance.def {
                    InstanceKind::Virtual(_, entry) => {
                        method = Some(entry);
                        Some(instance)
                    }
                    InstanceKind::LlvmIntrinsic(_) => return Err("LLVM intrinsics".into()),
                    InstanceKind::Intrinsic(def_id) => {
                        let dest = self.place(dest)?;
                        self.out.clean = dest.frame_offset().is_some_and(|at| at >= VIRTUAL);
                        if self.intrinsic(instance, args, &dest, source)? {
                            return Ok(());
                        }
                        if self.tcx.is_intrinsic_that_must_be_overridden(def_id) {
                            let name = self.tcx.item_name(def_id);
                            return Err(format!("the {name} intrinsic"));
                        }
                        // The others have a body to fall back to.
                        Some(Instance::new_raw(def_id, instance.args))
                    }
                    InstanceKind::Shim(ShimKind::DropGlue(_, None)) => return Ok(()),
                    // Like the `Drop` terminator, for `drop_in_place`.
                    InstanceKind::Shim(ShimKind::DropGlue(_, Some(ty)))
                        if matches!(ty.kind(), ty::Dynamic(..)) =>
                    {
                        let pointer = self.pointer_in_frame(&args[0].node)?;
                        let object = pointer.deref(self.layout(ty)?)?;
                        return self.drop_slot(&object);
                    }
                    InstanceKind::Item(_) | InstanceKind::Shim(_) => Some(instance),
                }
            }
            _ => None,
        };

        // The callee may change what the result's address depends on.
        let result_local = dest.as_local();
        let mut dest = self.place(dest)?;
        self.out.new_statement();
        if !dest.is_in_frame() {
            self.out.address(&dest);
            self.out.store(Reg::A, self.result_address, 4);
            dest = Slot {
                base: Base::Pointer(self.result_address),
                ..Slot::frame(0, dest.layout)
            };
        }

        // Fill the callee's first slots, which are right below our own frame.
        let mut offset = -self.slot_size(dest.layout.ty)?;
        let result = Slot::frame(offset, dest.layout);
        self.wish(result_local, offset);
        offset -= RETURN_SLOT;
        let return_slot = offset;
        let mut vtable = None;
        let mut passed = vec![];
        for (i, arg) in args.iter().enumerate() {
            let mut ty = self.operand_ty(&arg.node);
            if method.is_some() && i == 0 {
                // Methods take a thin `self`, whose type here does not matter.
                let object = self.pointer_in_frame(&arg.node)?;
                vtable = Some(object.part(4, object.layout));
                ty = Ty::new_imm_ptr(self.tcx, self.tcx.types.unit);
            }
            let value = self.value(&arg.node)?;
            if sig.abi() == ExternAbi::RustCall && i == args.len() - 1 {
                self.spread(ty, &value, &mut offset, &mut passed)?;
                continue;
            }
            offset -= self.slot_size(ty)?;
            if self.slot_size(self.operand_ty(&arg.node))? == self.slot_size(ty)? {
                self.wish(arg.node.place().and_then(|p| p.as_local()), offset);
            }
            passed.push((Slot::frame(offset, self.layout(ty)?), value));
        }
        if callee.is_some_and(|callee| callee.def.requires_caller_location(self.tcx)) {
            offset -= RETURN_SLOT;
            let location = self.caller_location(source)?;
            let layout = self.layout(self.tcx.caller_location_ty())?;
            passed.push((Slot::frame(offset, layout), location));
        }
        self.pass(passed);
        self.out.new_statement();
        if let (Some(entry), Some(vtable)) = (method, vtable) {
            self.out.load_entry(&vtable, entry as u64);
            self.out.seek(return_slot, None);
            self.out.call_c();
        } else if let Some(callee) = callee {
            self.out.seek(return_slot, None);
            self.out
                .op(format_args!("{jump} {}", self.tcx.symbol_name(callee).name));
        } else {
            self.load(Reg::C, func)?;
            self.out.seek(return_slot, None);
            self.out.call_c();
        }
        self.out.new_statement();
        self.out.clean = dest.frame_offset().is_some_and(|at| at >= VIRTUAL);
        let bytes = dest.layout.size.bytes();
        self.out.copy_place(&result, &dest, bytes);
        Ok(())
    }

    pub fn store_location(&mut self, dest: &Slot<'tcx>, source: SourceInfo) -> Result<()> {
        let location = self.caller_location(source)?;
        self.store_value(dest, &location);
        Ok(())
    }

    /// Notes that it would be good to have a local at this frame offset.
    fn wish(&mut self, local: Option<Local>, offset: i64) {
        self.wishes.extend(local.map(|local| (local, offset)));
    }

    /// Stores arguments in their slots.
    fn pass(&mut self, args: Vec<(Slot<'tcx>, Value<'tcx>)>) {
        // First what is in a register, and may be nowhere else. Then what is in
        // the frame, all at once.
        let mut copies = vec![];
        let mut others = vec![];
        for (to, value) in args {
            self.out.reach(to.offset);
            let bytes = to.layout.size.bytes();
            match &value {
                _ if bytes == 0 => {}
                Value::Place(from) if from.is_in_frame() && bytes <= 64 => {
                    let (from, to) = (from.offset, to.offset);
                    copies.extend((0..bytes).step_by(8).map(|at| {
                        let offset = 2 * at as i64;
                        (from + offset, to + offset, (bytes - at).min(8))
                    }));
                }
                _ => others.push((to, value)),
            }
        }
        self.out.new_statement();
        self.out.copy_slots(copies);
        // The first one last: D1 has to go to the return address above it.
        for (to, value) in others.into_iter().rev() {
            self.out.new_statement();
            self.store_value(&to, &value);
        }
    }

    /// Finds the slots for the fields of a tuple as separate arguments, below
    /// `offset`.
    fn spread(
        &mut self,
        ty: Ty<'tcx>,
        value: &Value<'tcx>,
        offset: &mut i64,
        passed: &mut Vec<(Slot<'tcx>, Value<'tcx>)>,
    ) -> Result<()> {
        let layout = self.layout(ty)?;
        for (i, field) in ty.tuple_fields().iter().enumerate() {
            *offset -= self.slot_size(field)?;
            let from = layout.fields.offset(i).bytes();
            let field = self.layout(field)?;
            let part = match value {
                Value::Place(slot) => Value::Place(slot.part(from, field)),
                Value::Number(bits, size) if from < *size => {
                    Value::Number(bits >> (8 * from), size - from)
                }
                Value::Pointer(..) if from == 0 => value.clone(),
                // Only fields without a size are left.
                Value::Number(..) | Value::Pointer(..) => Value::Number(0, 0),
            };
            passed.push((Slot::frame(*offset, field), part));
        }
        Ok(())
    }

    fn drop_slot(&mut self, place: &Slot<'tcx>) -> Result<()> {
        let ty = place.layout.ty;
        let glue = Instance::resolve_drop_glue(self.tcx, ty);
        if let InstanceKind::Shim(ShimKind::DropGlue(_, None)) = glue.def {
            return Ok(());
        }
        // The glue returns nothing, and takes a pointer.
        let layout = self.layout(Ty::new_mut_ptr(self.tcx, ty))?;
        let bytes = layout.size.bytes();
        let argument = Slot::frame(-RETURN_SLOT - 2 * bytes as i64, layout);
        self.out.address(place);
        if let Some(meta) = place.meta {
            self.out.load_meta(meta);
        }
        if !matches!(ty.kind(), ty::Dynamic(..)) {
            self.out.store_place(Reg::A, &argument, 4);
            if place.meta.is_some() {
                self.out.store_place(Reg::C, &argument.part(4, layout), 4);
            }
            self.out.seek(-RETURN_SLOT, None);
            let symbol = self.tcx.symbol_name(glue).name;
            self.out.op(format_args!(".call {symbol}"));
            return Ok(());
        }
        // Like methods, the glue in a vtable takes a thin pointer. Keep the
        // vtable below it.
        self.out.store_place(Reg::A, &argument.part(4, layout), 4);
        self.out.store_place(Reg::C, &argument, 4);
        // The first vtable entry is null if there is nothing to do.
        let end = self.out.new_label();
        self.out.load_entry(&argument, 0);
        self.out.seek(-RETURN_SLOT, None);
        self.out.branch_if("?C=0 W", &end);
        self.out.call_c();
        self.out.label(&end);
        Ok(())
    }

    /// Ends a block.
    fn terminator(&mut self, data: &BasicBlockData<'tcx>) -> Result<()> {
        let end = &data.terminator;
        match &end.kind {
            TerminatorKind::Goto { target, .. } => self.goto(*target),
            TerminatorKind::Return => self.out.leave(),
            TerminatorKind::Unreachable => self.panic(),
            // The optimizer uses this for panics inside `core`.
            TerminatorKind::UnwindTerminate(_) => {
                self.out.op(format_args!(".jump {PANIC_IN_CORE}"));
            }
            TerminatorKind::SwitchInt { discr, .. } => {
                let (arms, otherwise) = self.arms(data);
                if !arms.is_empty() {
                    self.switch(discr, &arms)?;
                }
                match otherwise {
                    Some(target) => self.goto(target),
                    None => self.panic(),
                }
            }
            TerminatorKind::Assert {
                cond,
                expected,
                msg,
                target,
                ..
            } => {
                if let AssertKind::ResumedAfterReturn(_) = **msg {
                    return Err("coroutines".into());
                }
                let reg = self.load_low(cond)?;
                let fails = if *expected { '=' } else { '#' };
                self.panic_if(&format!("?{reg}{fails}0 B"));
                self.goto(*target);
            }
            TerminatorKind::Call {
                func,
                args,
                destination,
                target,
                ..
            } => {
                self.call(func, args, *destination, target.is_some(), end.source_info)?;
                if let Some(target) = target {
                    self.goto(*target);
                }
            }
            TerminatorKind::TailCall { .. } => return Err("tail calls".into()),
            TerminatorKind::Drop { place, target, .. } => {
                let place = self.place(*place)?;
                self.drop_slot(&place)?;
                self.goto(*target);
            }
            TerminatorKind::InlineAsm { .. } => return Err("inline assembly".into()),
            other => return Err(format!("the {} terminator", other.name())),
        }
        Ok(())
    }

    /// Jumps to the target of the operand's value, if it is among `arms`.
    fn switch(&mut self, value: &Operand<'tcx>, arms: &[(u128, BasicBlock)]) -> Result<()> {
        let bytes = self.int(self.operand_ty(value))?.bytes;
        let only_zero = arms.iter().all(|arm| arm.0 == 0);
        let (reg, field) = match bytes {
            1 => (self.load_low(value)?, "B"),
            _ => {
                self.load(Reg::A, value)?;
                (Reg::A, "W")
            }
        };
        if reg == Reg::C && !only_zero {
            self.out.op("A=C W");
        }
        let reg = if only_zero { reg } else { Reg::A };
        for (value, target) in arms {
            // Before the constant, which moving D1 could destroy.
            if let Some(start) = &self.starts[*target] {
                let cursor = start.cursor;
                self.out.seek(cursor, None);
            }
            let test = if *value == 0 {
                format!("?{reg}=0 {field}")
            } else {
                if bytes == 1 {
                    self.out.const_byte(*value as u8);
                } else {
                    self.out.const_c(*value as u64);
                }
                format!("?A=C {field}")
            };
            self.jump(*target, Some(&test));
        }
        Ok(())
    }

    /// Loads an operand of one byte into either register. The rest may be
    /// garbage.
    fn load_low(&mut self, operand: &Operand<'tcx>) -> Result<Reg> {
        if let Value::Place(slot) = self.value(operand)? {
            let held = slot.frame_offset().and_then(|at| self.out.held(at, 1));
            let reg = held.unwrap_or(Reg::A);
            self.out.load_place_raw(reg, &slot, 1);
            return Ok(reg);
        }
        self.load(Reg::C, operand)?;
        Ok(Reg::C)
    }
}

/// `A = A op C` for signed integers, which panics or sets C to 1 if that
/// overflowed. If not, C is 0.
fn checked_signed(out: &mut Emitter, op: char, int: Int, panics: bool) {
    // With A's sign bit flipped, carry says whether this overflowed if C is not
    // negative, and the opposite if it is.
    let [carry, fine, overflow] = [(); 3].map(|()| out.new_label());
    out.op(format_args!("P= {}", 2 * int.bytes - 1));
    out.ops(&["B=C WP", "LC(1) 8", "A=A+C P", "C=B P"]);
    out.op(format_args!("A=A{op}C WP"));
    out.op(format_args!("GOC {carry}"));
    out.op("C=C+C P");
    out.op(format_args!("GONC {fine}"));
    out.label(&overflow);
    if panics {
        out.op(".jump __ferrosat_panic");
    } else {
        out.ops(&["LC(1) 8", "A=A+C P", "P= 0", "C=0 W", "C=C+1 A", "RTN"]);
    }
    out.label(&carry);
    out.op("C=C+C P");
    out.op(format_args!("GONC {overflow}"));
    out.label(&fine);
    out.ops(&["LC(1) 8", "A=A+C P", "P= 0"]);
    if !panics {
        out.op("C=0 W");
    }
}

/// Where a macro was used, for code that comes from one.
pub fn topmost(span: Span) -> Span {
    span.ctxt().outer_expn().expansion_cause().unwrap_or(span)
}

/// Drops the directories above a crate's from an absolute path: the names of
/// source files are part of the program, and `core`'s are over 100 bytes long.
fn short_path(path: &str) -> &str {
    if !path.starts_with('/') {
        return path;
    }
    let Some(source) = path.rfind("/src/") else {
        return path;
    };
    let start = path[..source].rfind('/').map_or(0, |slash| slash + 1);
    &path[start..]
}
