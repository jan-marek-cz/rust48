//! Lowers the MIR of one function.
//!
//! Every local lives in the frame, in its rustc layout. The frame grows down:
//! the return value is right below the caller's stack pointer, followed by the
//! arguments and the other locals, so that a caller can find the first two
//! without knowing anything else about the function.
//!
//! `#[track_caller]` functions get a pointer to the caller's location as a hidden
//! last argument.

use rustc_abi::{ExternAbi, FieldIdx, Primitive, Signedness, TagEncoding, VariantIdx, Variants};
use rustc_index::IndexVec;
use rustc_middle::mir::interpret::Scalar;
use rustc_middle::mir::traversal::mono_reachable_as_bitset;
use rustc_middle::mir::{
    AggregateKind, AssertKind, BasicBlock, BinOp, Body, CastKind, ConstValue, Local,
    NonDivergingIntrinsic, Operand, Place, PlaceElem, Rvalue, SourceInfo, Statement, StatementKind,
    Terminator, TerminatorKind, UnOp,
};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::layout::{LayoutCx, TyAndLayout};
use rustc_middle::ty::{self, Instance, InstanceKind, ShimKind, Ty, TyCtxt};
use rustc_span::Spanned;

use crate::data::{Address, Data};
use crate::emit::{Emitter, Reg};
use crate::place::{Base, Slot};

/// Defined by the runtime. Never returns.
pub const PANIC: &str = "__ferrosat_panic";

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
    /// Whether the function calls others, and so has a return address slot.
    calls: bool,
    pub out: Emitter,
}

/// What an operand is.
#[derive(Clone)]
enum Value<'tcx> {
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

fn is_comparison(op: BinOp) -> bool {
    use BinOp::*;
    matches!(op, Eq | Ne | Lt | Le | Gt | Ge | Cmp)
}

fn truncate(value: u128, bytes: u64) -> u64 {
    value as u64 & (u64::MAX >> (64 - 8 * bytes))
}

pub fn lower<'tcx>(
    tcx: TyCtxt<'tcx>,
    instance: Instance<'tcx>,
    data: &mut Data<'tcx>,
) -> Result<String> {
    let body = tcx.instance_mir(instance.def);
    let mut fx = Lowering {
        tcx,
        instance,
        body,
        data,
        slots: IndexVec::new(),
        location: None,
        result_address: 0,
        frame: 0,
        calls: body.basic_blocks.iter().any(|block| {
            let end = &block.terminator.kind;
            !block.is_cleanup
                && matches!(
                    end,
                    TerminatorKind::Call { .. } | TerminatorKind::Drop { .. }
                )
        }),
        out: Emitter::default(),
    };

    let mut depths = IndexVec::<Local, i64>::new();
    let mut depth = 0;
    let mut location = None;
    // Some functions want the arguments of a closure as a tuple. Calls pass its
    // fields as separate arguments, so these have to be put together.
    let mut spread = vec![];
    for (local, decl) in body.local_decls.iter_enumerated() {
        let ty = fx.mono(decl.ty);
        if body.spread_arg == Some(local) {
            for field in ty.tuple_fields() {
                depth += fx.slot_size(field)?;
                spread.push(depth);
            }
            // The tuple's own slot is added below, after the last argument.
            depths.push(0);
        } else {
            depth += fx.slot_size(ty)?;
            depths.push(depth);
        }
        if local.as_usize() == body.arg_count {
            if instance.def.requires_caller_location(tcx) {
                depth += RETURN_SLOT;
                location = Some(depth);
            }
            if let Some(tuple) = body.spread_arg {
                depth += fx.slot_size(fx.mono(body.local_decls[tuple].ty))?;
                depths[tuple] = depth;
            }
        }
    }
    // The result address, and the return address below it.
    fx.frame = depth + if fx.calls { 2 * RETURN_SLOT } else { 0 };
    fx.result_address = RETURN_SLOT;
    fx.slots = depths.iter().map(|depth| fx.frame - depth).collect();
    fx.location = location.map(|depth| fx.frame - depth);

    fx.out.enter(fx.frame, fx.calls);
    if let Some(tuple) = body.spread_arg {
        let tuple = fx.place(tuple.into())?;
        for (i, depth) in spread.iter().enumerate() {
            let layout = fx.field(tuple.layout, i);
            let field = tuple.part(tuple.layout.fields.offset(i).bytes(), layout);
            let from = Slot::frame(fx.frame - depth, layout);
            fx.out.copy_place(&from, &field, layout.size.bytes());
        }
        fx.out.home();
    }
    // Constants can rule out blocks for these generic arguments. What only they
    // use is never compiled, so they must not refer to it.
    let reachable = mono_reachable_as_bitset(body, tcx, instance);
    // Panics abort, so cleanup blocks are never reached.
    let mut blocks = body
        .basic_blocks
        .iter_enumerated()
        .filter(|(_, b)| !b.is_cleanup)
        .peekable();
    while let Some((block, data)) = blocks.next() {
        fx.out.label(label(block));
        if !reachable.contains(block) {
            fx.out.op(format_args!("GOVLNG {PANIC}"));
            continue;
        }
        for statement in &data.statements {
            fx.statement(statement)?;
        }
        fx.terminator(&data.terminator, blocks.peek().map(|b| b.0))?;
    }
    Ok(fx.out.finish())
}

fn label(block: BasicBlock) -> String {
    format!(".bb{}", block.as_usize())
}

impl<'tcx> Lowering<'_, 'tcx> {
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

    fn value(&mut self, operand: &Operand<'tcx>) -> Result<Value<'tcx>> {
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
                self.out.load_place(reg, &slot, bytes);
                return Ok(());
            }
            Value::Number(bits, _) => self.out.const_c(bits as u64),
            Value::Pointer(symbol, offset, None) => self.symbol_c(&symbol, offset),
            Value::Pointer(_, _, Some(_)) => return Err("arithmetic on a slice pointer".into()),
        }
        if reg == Reg::A {
            self.out.op("A=C W");
        }
        Ok(())
    }

    /// Sets C to a pointer to a symbol.
    fn symbol_c(&mut self, symbol: &str, offset: u64) {
        self.out.op("C=0 W");
        self.out.op(format_args!("LC(5) {symbol}+{}", 2 * offset));
        // Pointers hold byte addresses.
        self.out.op("CSRB");
    }

    /// Stores a value, or as much of it as fits in `dest`.
    fn store_value(&mut self, dest: &Slot<'tcx>, value: &Value<'tcx>) {
        let bytes = dest.layout.size.bytes();
        match value {
            Value::Place(from) => self.out.copy_place(from, dest, bytes),
            Value::Number(bits, size) => {
                for at in (0..bytes.min(*size)).step_by(8) {
                    self.out.const_c((bits >> (8 * at)) as u64);
                    let part = dest.part(at, dest.layout);
                    self.out.store_place(Reg::C, &part, (bytes - at).min(8));
                }
            }
            Value::Pointer(symbol, offset, len) => {
                self.symbol_c(symbol, *offset);
                self.out.store_place(Reg::C, dest, 4);
                if let Some(len) = len
                    && bytes == 8
                {
                    self.out.const_c(*len);
                    self.out.store_place(Reg::C, &dest.part(4, dest.layout), 4);
                }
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
                Found::Constant(tcx.span_as_caller_location(span))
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
        let bytes = dest.layout.size.bytes();
        let result = match value {
            Rvalue::Use(operand, _) => return self.copy(&dest, operand),
            Rvalue::BinaryOp(op, operands) => {
                let (left, right) = &**operands;
                let ty = self.operand_ty(left);
                if ty.is_any_ptr() {
                    let result = self.pointer_binary(*op, ty, left, right)?;
                    self.out.store_place(result, &dest, bytes);
                    return Ok(());
                }
                if is_comparison(*op) && self.layout(ty)?.size.bytes() == 16 {
                    let signed = matches!(ty.kind(), ty::Int(_));
                    let result = self.compare_128(*op, signed, left, right)?;
                    self.out.store_place(result, &dest, bytes);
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
                        self.checked_multiply(int, left, right)?;
                    } else {
                        self.load(Reg::A, left)?;
                        self.load(Reg::C, right)?;
                        self.checked(op, int);
                    }
                    let flag = dest.layout.fields.offset(1).bytes();
                    self.out.store_place(Reg::A, &dest, int.bytes);
                    let flag = dest.part(flag, dest.layout);
                    self.out.store_place(Reg::C, &flag, 1);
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
                self.int(ty)?;
                self.load(Reg::A, operand)?;
                match op {
                    UnOp::Not if ty.is_bool() => {
                        self.out.const_c(1);
                        self.out.op("C=C-A W");
                        Reg::C
                    }
                    UnOp::Not => {
                        self.out.op("A=-A-1 W");
                        Reg::A
                    }
                    UnOp::Neg => {
                        self.out.op("A=-A W");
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
                self.symbol_c(symbol, 0);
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
                self.symbol_c(symbol, 0);
                self.out.store_place(Reg::C, &dest, bytes);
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
                self.out.store_place(Reg::A, &dest, 4);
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
        self.out.store_place(result, &dest, bytes);
        Ok(())
    }

    /// Sign-extends A, if the type is signed. Destroys C.
    pub fn extend(&mut self, from: Int, bytes: u64) {
        if from.signed && bytes > from.bytes {
            // Flipping the sign bit and subtracting it extends it.
            self.out.const_c(from.sign_bit());
            self.out.narrow('+', from.bytes);
            self.out.op("A=A-C W");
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
        self.out.store_place(Reg::C, &dest.part(8, dest.layout), 8);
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
        self.out.store_place(Reg::A, dest, 4);
        match meta {
            Address::Number(len) => self.out.const_c(len),
            Address::Symbol(symbol, offset) => self.symbol_c(&symbol, offset),
        }
        self.out.store_place(Reg::C, &dest.part(4, dest.layout), 4);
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
        for at in (0..start).step_by(stride as usize) {
            self.store_value(&dest.part(at, elem), &value);
        }
        if start < total {
            self.out.address(&dest.part(start, elem));
            self.out.ops(&["A=A+A A", "R0=A"]);
            self.out.address(dest);
            self.out.ops(&["A=A+A A", "D0=A"]);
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
        Ok(Reg::C)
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
        self.out.store_place(Reg::C, &tag, int.bytes);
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
        self.load(Reg::C, count)?;
        self.out.times(size, "W");
        self.load(Reg::C, pointer)?;
        self.out.op("A=A+C W");
        Ok(())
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
        if is_comparison(op) {
            self.load(Reg::A, left)?;
            if int.signed && !matches!(op, BinOp::Eq | BinOp::Ne) {
                // Flipping the sign bits turns this into an unsigned comparison.
                self.out.const_c(int.sign_bit());
                self.out.narrow('+', int.bytes);
                self.out.op("R0=A");
                self.load(Reg::A, right)?;
                self.out.const_c(int.sign_bit());
                self.out.narrow('+', int.bytes);
                self.out.ops(&["C=A W", "A=R0"]);
            } else {
                self.load(Reg::C, right)?;
            }
            self.compare(op);
            return Ok(Reg::C);
        }

        if matches!(
            op,
            BinOp::Shl | BinOp::ShlUnchecked | BinOp::Shr | BinOp::ShrUnchecked
        ) {
            let left_shift = matches!(op, BinOp::Shl | BinOp::ShlUnchecked);
            return self.shift(left_shift, int, left, right);
        }

        if matches!(op, BinOp::Div | BinOp::Rem)
            && !int.signed
            && let Value::Number(divisor, _) = self.value(right)?
            && divisor.is_power_of_two()
        {
            self.load(Reg::A, left)?;
            if op == BinOp::Rem {
                self.out.const_c(divisor as u64 - 1);
                self.out.op("A=A&C W");
            } else {
                (0..divisor.ilog2()).for_each(|_| self.out.op("ASRB"));
            }
            return Ok(Reg::A);
        }
        if matches!(op, BinOp::Div | BinOp::Rem) {
            return self.divide(op == BinOp::Rem, int, left, right);
        }

        self.load(Reg::A, left)?;
        self.load(Reg::C, right)?;
        match op {
            BinOp::Add | BinOp::AddUnchecked => self.out.op("A=A+C W"),
            BinOp::Sub | BinOp::SubUnchecked => self.out.op("A=A-C W"),
            BinOp::Mul | BinOp::MulUnchecked => self.out.multiply(),
            BinOp::BitAnd => self.out.op("A=A&C W"),
            BinOp::BitOr => self.out.op("A=A!C W"),
            BinOp::BitXor => self.out.xor(),
            _ => return Err(format!("the {op:?} operator")),
        }
        Ok(Reg::A)
    }

    /// Sets C to the result of an unsigned comparison of A and C.
    fn compare(&mut self, op: BinOp) {
        let test = match op {
            BinOp::Eq => "?A=C W",
            BinOp::Ne => "?A#C W",
            BinOp::Lt => "?A<C W",
            BinOp::Le => "?A<=C W",
            BinOp::Gt => "?A>C W",
            BinOp::Ge => "?A>=C W",
            BinOp::Cmp => {
                let (less, end) = (self.out.new_label(), self.out.new_label());
                self.out.branch_if("?A<C W", &less);
                self.out.test_to_c("?A>C W");
                self.out.op(format_args!("GOTO {end}"));
                self.out.label(&less);
                self.out.ops(&["C=0 W", "C=C-1 W"]);
                self.out.label(&end);
                return;
            }
            _ => unreachable!("{op:?} is not a comparison"),
        };
        self.out.test_to_c(test);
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
        self.load(Reg::A, count)?;
        self.out.const_c(8 * int.bytes - 1);
        self.out.ops(&["A=A&C W", "B=A W"]);
        self.load(Reg::A, value)?;
        let arithmetic = int.signed && !left_shift;
        if arithmetic {
            // Shift with the sign bit flipped, and undo that afterwards by
            // subtracting the sign bit's shifted position, tracked in D.
            self.out.const_c(int.sign_bit());
            self.out.narrow('+', int.bytes);
            self.out.op("D=C W");
        }
        let (again, end) = (self.out.new_label(), self.out.new_label());
        self.out.label(&again);
        self.out.op("B=B-1 B");
        self.out.op(format_args!("GOC {end}"));
        self.out.op(if left_shift { "A=A+A W" } else { "ASRB" });
        if arithmetic {
            self.out.op("DSRB");
        }
        self.out.op(format_args!("GOTO {again}"));
        self.out.label(&end);
        if arithmetic {
            self.out.ops(&["C=D W", "A=A-C W"]);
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
        if !int.signed {
            self.load(Reg::A, left)?;
            self.load(Reg::C, right)?;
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
            self.out.ops(&["R2=A", "A=R0", "C=R1"]);
            self.out.xor();
            self.out.op("C=R2");
        }
        self.out.negate_if(Reg::C, Reg::A);
        Ok(Reg::C)
    }

    /// `A = left * right`, and C = 1 if that overflowed, else 0.
    fn checked_multiply(
        &mut self,
        int: Int,
        left: &Operand<'tcx>,
        right: &Operand<'tcx>,
    ) -> Result<()> {
        if int.bytes > 4 {
            return Err("checked 64-bit multiplication".into());
        }
        // The 64-bit product is exact, so see whether it survives truncation.
        self.load(Reg::A, right)?;
        self.extend(int, 8);
        self.out.op("R0=A");
        self.load(Reg::A, left)?;
        self.extend(int, 8);
        self.out.op("C=R0");
        self.out.multiply();
        self.out.op("R0=A");
        self.out.const_c(truncate(u64::MAX.into(), int.bytes));
        self.out.op("A=A&C W");
        self.extend(int, 8);
        self.out.op("C=R0");
        self.out.test_to_c("?A#C W");
        Ok(())
    }

    /// `A = A op C`, and C = 1 if that overflowed, else 0.
    fn checked(&mut self, op: char, int: Int) {
        let end = self.out.new_label();
        if !int.signed {
            self.out.narrow(op, int.bytes);
            self.out.op("C=0 W");
            self.out.op(format_args!("GONC {end}"));
            self.out.op("LC(1) 1");
            self.out.label(&end);
            return;
        }
        // R0 is the result, R1 the left operand. Overflow happened if the left
        // operand's sign differs from the result's, and the right operand's
        // sign differs from the result's (+) or the left operand's (-).
        self.out.op("R1=A");
        self.out.narrow(op, int.bytes);
        self.out.op("R0=A");
        if op == '-' {
            self.out.op("A=R1");
        }
        self.out.xor();
        self.out.ops(&["R2=A", "A=R0", "C=R1"]);
        self.out.xor();
        self.out.ops(&["C=R2", "A=A&C W"]);
        self.out.const_c(int.sign_bit());
        self.out.ops(&["A=A&C W", "C=0 W"]);
        self.out.branch_if("?A=0 W", &end);
        self.out.op("LC(1) 1");
        self.out.label(&end);
        self.out.op("A=R0");
    }

    fn call(
        &mut self,
        func: &Operand<'tcx>,
        args: &[Spanned<Operand<'tcx>>],
        dest: Place<'tcx>,
        source: SourceInfo,
    ) -> Result<()> {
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
        let mut dest = self.place(dest)?;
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
        let mut vtable = None;
        for (i, arg) in args.iter().enumerate() {
            let mut ty = self.operand_ty(&arg.node);
            if method.is_some() && i == 0 {
                // Methods take a thin `self`, whose type here does not matter.
                let object = self.pointer_in_frame(&arg.node)?;
                vtable = Some(object.part(4, object.layout));
                ty = Ty::new_imm_ptr(self.tcx, self.tcx.types.unit);
            }
            if sig.abi() == ExternAbi::RustCall && i == args.len() - 1 {
                offset = self.spread(&arg.node, offset)?;
                continue;
            }
            offset -= self.slot_size(ty)?;
            self.copy(&Slot::frame(offset, self.layout(ty)?), &arg.node)?;
        }
        if callee.is_some_and(|callee| callee.def.requires_caller_location(self.tcx)) {
            offset -= RETURN_SLOT;
            let location = self.caller_location(source)?;
            let layout = self.layout(self.tcx.caller_location_ty())?;
            self.store_value(&Slot::frame(offset, layout), &location);
        }
        if let (Some(entry), Some(vtable)) = (method, vtable) {
            self.out.load_entry(&vtable, entry as u64);
            self.out.home();
            self.out.call_c();
        } else if let Some(callee) = callee {
            self.out.home();
            self.out
                .op(format_args!("GOSBVL {}", self.tcx.symbol_name(callee).name));
        } else {
            self.load(Reg::C, func)?;
            self.out.home();
            self.out.call_c();
        }
        let bytes = dest.layout.size.bytes();
        self.out.copy_place(&result, &dest, bytes);
        Ok(())
    }

    pub fn store_location(&mut self, dest: &Slot<'tcx>, source: SourceInfo) -> Result<()> {
        let location = self.caller_location(source)?;
        self.store_value(dest, &location);
        Ok(())
    }

    /// Passes the fields of a tuple as separate arguments, in the slots below
    /// `offset`. Returns the lowest slot's offset.
    fn spread(&mut self, tuple: &Operand<'tcx>, mut offset: i64) -> Result<i64> {
        let ty = self.operand_ty(tuple);
        let layout = self.layout(ty)?;
        let value = self.value(tuple)?;
        for (i, field) in ty.tuple_fields().iter().enumerate() {
            offset -= self.slot_size(field)?;
            let from = layout.fields.offset(i).bytes();
            let field = self.layout(field)?;
            let part = match &value {
                Value::Place(slot) => Value::Place(slot.part(from, field)),
                Value::Number(bits, size) if from < *size => {
                    Value::Number(bits >> (8 * from), size - from)
                }
                Value::Pointer(..) if from == 0 => value.clone(),
                // Only fields without a size are left.
                Value::Number(..) | Value::Pointer(..) => Value::Number(0, 0),
            };
            self.store_value(&Slot::frame(offset, field), &part);
        }
        Ok(offset)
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
        let argument = Slot::frame(-2 * bytes as i64, layout);
        self.out.address(place);
        if let Some(meta) = place.meta {
            self.out.load_meta(meta);
        }
        if !matches!(ty.kind(), ty::Dynamic(..)) {
            self.out.store_place(Reg::A, &argument, 4);
            if place.meta.is_some() {
                self.out.store_place(Reg::C, &argument.part(4, layout), 4);
            }
            self.out.home();
            let symbol = self.tcx.symbol_name(glue).name;
            self.out.op(format_args!("GOSBVL {symbol}"));
            return Ok(());
        }
        // Like methods, the glue in a vtable takes a thin pointer. Keep the
        // vtable below it.
        self.out.store_place(Reg::A, &argument.part(4, layout), 4);
        self.out.store_place(Reg::C, &argument, 4);
        // The first vtable entry is null if there is nothing to do.
        let end = self.out.new_label();
        self.out.load_entry(&argument, 0);
        self.out.home();
        self.out.branch_if("?C=0 W", &end);
        self.out.call_c();
        self.out.label(&end);
        Ok(())
    }

    fn goto(&mut self, target: BasicBlock, next: Option<BasicBlock>) {
        if Some(target) != next {
            self.out.op(format_args!("GOLONG {}", label(target)));
        }
    }

    /// Ends a block; `next` is the block that will follow it in memory.
    fn terminator(&mut self, end: &Terminator<'tcx>, next: Option<BasicBlock>) -> Result<()> {
        match &end.kind {
            TerminatorKind::Goto { target, .. } => {
                self.out.home();
                self.goto(*target, next);
            }
            TerminatorKind::Return => {
                self.out.leave(self.frame, self.calls);
            }
            TerminatorKind::Unreachable => self.out.op(format_args!("GOVLNG {PANIC}")),
            TerminatorKind::SwitchInt { discr, targets } => {
                self.int(self.operand_ty(discr))?;
                self.load(Reg::A, discr)?;
                self.out.home();
                for (value, target) in targets.iter() {
                    let skip = self.out.new_label();
                    if value == 0 {
                        self.out.branch_if("?A#0 W", &skip);
                    } else {
                        self.out.const_c(value as u64);
                        self.out.branch_if("?A#C W", &skip);
                    }
                    self.out.op(format_args!("GOLONG {}", label(target)));
                    self.out.label(&skip);
                }
                self.goto(targets.otherwise(), next);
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
                self.load(Reg::A, cond)?;
                self.out.home();
                let ok = self.out.new_label();
                self.out
                    .branch_if(if *expected { "?A#0 W" } else { "?A=0 W" }, &ok);
                self.out.op(format_args!("GOVLNG {PANIC}"));
                self.out.label(&ok);
                self.goto(*target, next);
            }
            TerminatorKind::Call {
                func,
                args,
                destination,
                target,
                ..
            } => {
                self.call(func, args, *destination, end.source_info)?;
                self.out.home();
                if let Some(target) = target {
                    self.goto(*target, next);
                }
            }
            TerminatorKind::TailCall { .. } => return Err("tail calls".into()),
            TerminatorKind::Drop { place, target, .. } => {
                let place = self.place(*place)?;
                self.drop_slot(&place)?;
                self.out.home();
                self.goto(*target, next);
            }
            TerminatorKind::InlineAsm { .. } => return Err("inline assembly".into()),
            other => return Err(format!("the {} terminator", other.name())),
        }
        Ok(())
    }
}
