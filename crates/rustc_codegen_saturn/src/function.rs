//! Lowers the MIR of one function.
//!
//! Every local lives in the frame, in its rustc layout. The frame grows down:
//! the return value is right below the caller's stack pointer, followed by the
//! arguments and the other locals, so that a caller can find the first two
//! without knowing anything else about the function.
//!
//! `#[track_caller]` functions do not get the hidden location argument. Only the
//! `caller_location` intrinsic would read it, and that is not supported.

use rustc_abi::ExternAbi;
use rustc_index::IndexVec;
use rustc_middle::mir::{
    AssertKind, BasicBlock, BinOp, Body, CastKind, Local, NonDivergingIntrinsic, Operand, Place,
    PlaceElem, Rvalue, Statement, StatementKind, Terminator, TerminatorKind, UnOp,
};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::layout::TyAndLayout;
use rustc_middle::ty::{self, Instance, InstanceKind, Ty, TyCtxt};
use rustc_span::{Span, Spanned};

use crate::emit::{Emitter, Reg};

/// Defined by the runtime. Never returns.
const PANIC: &str = "__ferrosat_panic";

/// Frame slots start on this boundary, in bytes.
const SLOT_ALIGN: u64 = 4;

/// Room for a return address at the bottom of the frame, in nibbles.
const RETURN_SLOT: i64 = 2 * SLOT_ALIGN as i64;

/// Why something cannot be compiled yet.
type Result<T> = std::result::Result<T, String>;

struct Lowering<'tcx> {
    tcx: TyCtxt<'tcx>,
    instance: Instance<'tcx>,
    body: &'tcx Body<'tcx>,
    /// Nibble offsets from the frame base.
    slots: IndexVec<Local, i64>,
    frame: i64,
    /// Whether the function calls others, and so has a return address slot.
    calls: bool,
    out: Emitter,
}

/// A place in the frame.
struct Slot<'tcx> {
    offset: i64,
    layout: TyAndLayout<'tcx>,
}

/// An integer-like type: `bytes` is 1, 2, 4 or 8.
#[derive(Clone, Copy)]
struct Int {
    bytes: u64,
    signed: bool,
}

impl Int {
    fn sign_bit(self) -> u64 {
        1 << (8 * self.bytes - 1)
    }
}

pub fn lower<'tcx>(tcx: TyCtxt<'tcx>, instance: Instance<'tcx>) -> Result<String> {
    let body = tcx.instance_mir(instance.def);
    if body.spread_arg.is_some() {
        return Err("closure call arguments".into());
    }
    let mut fx = Lowering {
        tcx,
        instance,
        body,
        slots: IndexVec::new(),
        frame: 0,
        calls: body.basic_blocks.iter().any(|block| {
            let end = &block.terminator.kind;
            !block.is_cleanup && matches!(end, TerminatorKind::Call { .. })
        }),
        out: Emitter::default(),
    };

    let mut depths = IndexVec::<Local, i64>::new();
    let mut depth = 0;
    for decl in &body.local_decls {
        depth += fx.slot_size(fx.mono(decl.ty))?;
        depths.push(depth);
    }
    fx.frame = depth + if fx.calls { RETURN_SLOT } else { 0 };
    fx.slots = depths.iter().map(|depth| fx.frame - depth).collect();

    fx.out.enter(fx.frame, fx.calls);
    // Panics abort, so cleanup blocks are never reached.
    let mut blocks = body
        .basic_blocks
        .iter_enumerated()
        .filter(|(_, b)| !b.is_cleanup)
        .peekable();
    while let Some((block, data)) = blocks.next() {
        fx.out.label(label(block));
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

impl<'tcx> Lowering<'tcx> {
    fn typing_env(&self) -> ty::TypingEnv<'tcx> {
        ty::TypingEnv::fully_monomorphized()
    }

    fn mono<T: ty::TypeFoldable<TyCtxt<'tcx>>>(&self, value: T) -> T {
        self.instance.instantiate_mir_and_normalize_erasing_regions(
            self.tcx,
            self.typing_env(),
            ty::EarlyBinder::bind(self.tcx, value),
        )
    }

    fn layout(&self, ty: Ty<'tcx>) -> Result<TyAndLayout<'tcx>> {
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

    fn int(&self, ty: Ty<'tcx>) -> Result<Int> {
        if !(ty.is_integral() || ty.is_bool() || ty.is_char()) {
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

    fn operand_ty(&self, operand: &Operand<'tcx>) -> Ty<'tcx> {
        self.mono(operand.ty(self.body, self.tcx))
    }

    fn place(&self, place: Place<'tcx>) -> Result<Slot<'tcx>> {
        let mut layout = self.layout(self.mono(self.body.local_decls[place.local].ty))?;
        let mut offset = self.slots[place.local];
        for elem in place.projection {
            match elem {
                PlaceElem::Field(field, ty)
                    if layout.ty.is_adt() || matches!(layout.ty.kind(), ty::Tuple(_)) =>
                {
                    offset += 2 * layout.fields.offset(field.as_usize()).bytes() as i64;
                    layout = self.layout(self.mono(ty))?;
                }
                _ => return Err(format!("place projection {elem:?}")),
            }
        }
        Ok(Slot { offset, layout })
    }

    /// Loads an integer-like operand of at most 8 bytes. Keeps the other
    /// register if this one is C.
    fn load(&mut self, reg: Reg, operand: &Operand<'tcx>) -> Result<()> {
        let constant = match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                let slot = self.place(*place)?;
                self.out.load(reg, slot.offset, slot.layout.size.bytes());
                return Ok(());
            }
            Operand::Constant(constant) => {
                let value = self
                    .mono(constant.const_)
                    .eval(self.tcx, self.typing_env(), constant.span)
                    .map_err(|_| "an erroneous constant")?;
                let scalar = value.try_to_scalar_int().ok_or("a non-integer constant")?;
                scalar.to_bits(scalar.size()) as u64
            }
            Operand::RuntimeChecks(checks) => checks.value(self.tcx.sess).into(),
        };
        self.out.const_c(constant);
        if reg == Reg::A {
            self.out.op("A=C W");
        }
        Ok(())
    }

    fn statement(&mut self, statement: &Statement<'tcx>) -> Result<()> {
        match &statement.kind {
            StatementKind::Assign(assign) => self.assign(assign.0, &assign.1),
            StatementKind::Intrinsic(intrinsic) => match **intrinsic {
                NonDivergingIntrinsic::Assume(_) => Ok(()),
                NonDivergingIntrinsic::CopyNonOverlapping(_) => Err("memory copies".into()),
            },
            StatementKind::SetDiscriminant { .. } => Err("enums".into()),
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
                let int = self.int(self.operand_ty(left))?;
                let checked = match op {
                    BinOp::AddWithOverflow => Some('+'),
                    BinOp::SubWithOverflow => Some('-'),
                    _ => None,
                };
                if let Some(op) = checked {
                    self.load(Reg::A, left)?;
                    self.load(Reg::C, right)?;
                    self.checked(op, int);
                    let field = |i| dest.offset + 2 * dest.layout.fields.offset(i).bytes() as i64;
                    self.out.store(Reg::A, field(0), int.bytes);
                    self.out.store(Reg::C, field(1), 1);
                    return Ok(());
                }
                self.binary(*op, int, left, right)?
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
                    UnOp::PtrMetadata => return Err("pointer metadata".into()),
                }
            }
            Rvalue::Cast(CastKind::IntToInt, operand, _) => {
                let from = self.int(self.operand_ty(operand))?;
                self.int(dest.layout.ty)?;
                self.load(Reg::A, operand)?;
                if from.signed && bytes > from.bytes {
                    // Flipping the sign bit and subtracting it extends it.
                    self.out.const_c(from.sign_bit());
                    self.out.narrow('+', from.bytes);
                    self.out.op("A=A-C W");
                }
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
                self.out.op("C=0 W");
                self.out.op(format_args!(
                    "LC(5) {}",
                    self.tcx.symbol_name(function).name
                ));
                // Pointers hold byte addresses.
                self.out.op("CSRB");
                Reg::C
            }
            Rvalue::Cast(
                CastKind::PointerCoercion(PointerCoercion::UnsafeFnPointer, _),
                operand,
                _,
            ) => return self.copy(&dest, operand),
            Rvalue::Cast(kind, ..) => return Err(format!("{kind:?} casts")),
            Rvalue::Ref(..) | Rvalue::RawPtr(..) => return Err("references".into()),
            Rvalue::Aggregate(..) | Rvalue::Repeat(..) => return Err("aggregates".into()),
            Rvalue::Discriminant(_) => return Err("enums".into()),
            _ => return Err("this kind of expression".into()),
        };
        self.out.store(result, dest.offset, bytes);
        Ok(())
    }

    fn copy(&mut self, dest: &Slot<'tcx>, operand: &Operand<'tcx>) -> Result<()> {
        let bytes = dest.layout.size.bytes();
        if bytes == 0 {
            return Ok(());
        }
        let (Operand::Copy(place) | Operand::Move(place)) = operand else {
            let ty = dest.layout.ty;
            self.int(ty)
                .map_err(|_| format!("a constant of type {ty}"))?;
            self.load(Reg::C, operand)?;
            self.out.store(Reg::C, dest.offset, bytes);
            return Ok(());
        };
        let from = self.place(*place)?.offset;
        self.out.copy(from, dest.offset, bytes);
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
        // A and C can be compared in either direction.
        let comparison = match op {
            BinOp::Eq => Some("?A=C W"),
            BinOp::Ne => Some("?A#C W"),
            BinOp::Lt => Some("?A<C W"),
            BinOp::Le => Some("?A<=C W"),
            BinOp::Gt => Some("?A>C W"),
            BinOp::Ge => Some("?A>=C W"),
            _ => None,
        };
        if let Some(test) = comparison {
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
            self.out.test_to_c(test);
            return Ok(Reg::C);
        }

        if matches!(
            op,
            BinOp::Shl | BinOp::ShlUnchecked | BinOp::Shr | BinOp::ShrUnchecked
        ) {
            let left_shift = matches!(op, BinOp::Shl | BinOp::ShlUnchecked);
            return self.shift(left_shift, int, left, right);
        }

        self.load(Reg::A, left)?;
        self.load(Reg::C, right)?;
        match op {
            BinOp::Add | BinOp::AddUnchecked => self.out.op("A=A+C W"),
            BinOp::Sub | BinOp::SubUnchecked => self.out.op("A=A-C W"),
            BinOp::BitAnd => self.out.op("A=A&C W"),
            BinOp::BitOr => self.out.op("A=A!C W"),
            BinOp::BitXor => self.out.xor(),
            _ => return Err(format!("the {op:?} operator")),
        }
        Ok(Reg::A)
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
        span: Span,
    ) -> Result<()> {
        let ty = self.operand_ty(func);
        let sig = ty.fn_sig(self.tcx);
        if sig.abi() == ExternAbi::RustCall {
            return Err("closure calls".into());
        }
        if sig.c_variadic() {
            return Err("variadic calls".into());
        }
        // `None` means an indirect call.
        let callee = match ty.kind() {
            ty::FnDef(def_id, args) => {
                let args = args.no_bound_vars().ok_or("higher-ranked generics")?;
                let env = self.typing_env();
                let instance = Instance::expect_resolve(self.tcx, env, def_id, args, span);
                match instance.def {
                    InstanceKind::Virtual(..) => return Err("dynamic dispatch".into()),
                    InstanceKind::LlvmIntrinsic(_) => return Err("LLVM intrinsics".into()),
                    InstanceKind::Intrinsic(def_id) => {
                        if self.tcx.is_intrinsic_that_must_be_overridden(def_id) {
                            let name = self.tcx.item_name(def_id);
                            return Err(format!("the {name} intrinsic"));
                        }
                        // The others have a body to fall back to.
                        Some(Instance::new_raw(def_id, instance.args))
                    }
                    InstanceKind::Item(_) | InstanceKind::Shim(_) => Some(instance),
                }
            }
            _ => None,
        };

        // Fill the callee's first slots, which are right below our own frame.
        let dest = self.place(dest)?;
        let mut offset = -self.slot_size(dest.layout.ty)?;
        let result = offset;
        for arg in args {
            let ty = self.operand_ty(&arg.node);
            offset -= self.slot_size(ty)?;
            self.copy(
                &Slot {
                    offset,
                    layout: self.layout(ty)?,
                },
                &arg.node,
            )?;
        }
        if let Some(callee) = callee {
            self.out.home();
            self.out
                .op(format_args!("GOSUBL {}", self.tcx.symbol_name(callee).name));
        } else {
            self.load(Reg::C, func)?;
            self.out.home();
            self.out.call_c();
        }
        self.out.copy(result, dest.offset, dest.layout.size.bytes());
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
            TerminatorKind::Unreachable => self.out.op(format_args!("GOLONG {PANIC}")),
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
                self.out.op(format_args!("GOLONG {PANIC}"));
                self.out.label(&ok);
                self.goto(*target, next);
            }
            TerminatorKind::Call {
                func,
                args,
                destination,
                target,
                fn_span,
                ..
            } => {
                self.call(func, args, *destination, *fn_span)?;
                self.out.home();
                if let Some(target) = target {
                    self.goto(*target, next);
                }
            }
            TerminatorKind::TailCall { .. } => return Err("tail calls".into()),
            TerminatorKind::Drop { .. } => return Err("drops".into()),
            TerminatorKind::InlineAsm { .. } => return Err("inline assembly".into()),
            other => return Err(format!("the {} terminator", other.name())),
        }
        Ok(())
    }
}
