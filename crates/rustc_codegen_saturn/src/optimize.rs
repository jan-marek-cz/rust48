//! Optimizes functions after their generic parameters are known.
//!
//! rustc's own passes run on generic code, where they often cannot tell which
//! function a call is for. Here, that is always known. So this inlines small
//! functions, closures above all, and then removes what that makes unnecessary:
//! copies, references to locals, structs and enums whose fields can be separate
//! locals, and tests with a known result.
//!
//! It only runs with `-Copt-level=2` and more.

use rustc_abi::{ExternAbi, FieldIdx, VariantIdx};
use rustc_attr_ir::InlineAttr;
use rustc_data_structures::fx::{FxHashMap, FxHashSet};
use rustc_index::bit_set::DenseBitSet;
use rustc_index::{Idx, IndexVec};
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags;
use rustc_middle::mir::visit::{MutVisitor, NonUseContext, PlaceContext, Visitor};
use rustc_middle::mir::{
    AggregateKind, BasicBlock, BasicBlockData, BinOp, Body, CastKind, Const, ConstOperand, Local,
    LocalDecl, Location, Operand, Place, PlaceElem, RETURN_PLACE, RawPtrKind, Rvalue, START_BLOCK,
    SourceInfo, SourceScope, SourceScopeData, Statement, StatementKind, Terminator, TerminatorKind,
    UnOp, UnwindAction, UnwindTerminateReason, WithRetag,
};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::layout::TyAndLayout;
use rustc_middle::ty::{self, Instance, InstanceKind, ShimKind, Ty, TyCtxt};
use rustc_mir_dataflow::Analysis;
use rustc_mir_dataflow::impls::{MaybeLiveLocals, always_storage_live_locals, borrowed_locals};
use rustc_session::config::OptLevel;
use rustc_span::Spanned;
use rustc_span::def_id::DefId;

use crate::function::topmost;

/// Functions up to this cost are inlined. See `cost`.
const SMALL: usize = 12;
/// The same for closures, functions that take some, and `#[inline]` functions.
const HINTED: usize = 40;
/// The same for `#[inline(always)]`.
const ALWAYS: usize = 200;
/// Functions do not grow beyond this.
const LARGE: usize = 1500;
/// The most fields of a local that become locals of their own.
const FIELDS: usize = 8;

pub struct Optimizer<'tcx> {
    tcx: TyCtxt<'tcx>,
    /// Whether to do anything.
    enabled: bool,
    done: FxHashMap<Instance<'tcx>, &'tcx Body<'tcx>>,
    active: FxHashSet<Instance<'tcx>>,
    /// The functions that are part of this crate's output. What they call is
    /// available, which is not certain for other functions.
    known: FxHashSet<Instance<'tcx>>,
}

fn env<'tcx>() -> ty::TypingEnv<'tcx> {
    ty::TypingEnv::fully_monomorphized()
}

impl<'tcx> Optimizer<'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>, known: FxHashSet<Instance<'tcx>>) -> Self {
        let level = tcx.sess.opts.optimize;
        Optimizer {
            tcx,
            enabled: !matches!(level, OptLevel::No | OptLevel::Less),
            done: FxHashMap::default(),
            active: FxHashSet::default(),
            known,
        }
    }

    /// The code to generate for a function.
    pub fn body(&mut self, instance: Instance<'tcx>) -> &'tcx Body<'tcx> {
        let original = self.tcx.instance_mir(instance.def);
        if !self.enabled {
            return original;
        }
        if let Some(body) = self.done.get(&instance) {
            return body;
        }
        self.active.insert(instance);
        let body = instance.try_instantiate_mir_and_normalize_erasing_regions(
            self.tcx,
            env(),
            ty::EarlyBinder::bind(self.tcx, original.clone()),
        );
        let body = match body {
            Ok(mut body) => {
                self.prepare(&mut body, instance);
                clean_up(self.tcx, &mut body);
                self.inline(&mut body);
                // Now more functions have a known caller.
                self.shorten_panics(&mut body, instance);
                clean_up(self.tcx, &mut body);
                &*self.tcx.arena.alloc(body)
            }
            // Something in code that is never reached.
            Err(_) => original,
        };
        self.active.remove(&instance);
        self.done.insert(instance, body);
        body
    }

    /// Removes what the backend ignores, and code that these generic arguments
    /// or the compiler's settings rule out.
    fn prepare(&self, body: &mut Body<'tcx>, instance: Instance<'tcx>) {
        body.var_debug_info.clear();
        Settings(self.tcx).visit_body(body);
        for data in body.basic_blocks.as_mut().iter_mut() {
            data.drop_debuginfo();
            data.statements.retain(|s| has_effect(&s.kind));
            // Panics do not unwind.
            if let Some(unwind) = data.terminator.unwind_mut() {
                *unwind = UnwindAction::Unreachable;
            }
            let next: Vec<_> = data.mono_successors(self.tcx, instance).collect();
            if let TerminatorKind::SwitchInt { .. } = data.terminator.kind
                && let [only] = next[..]
            {
                data.terminator.kind = TerminatorKind::goto(only);
            }
        }
        self.shorten_panics(body, instance);
        simplify_blocks(body);
        for data in body.basic_blocks.as_mut().iter_mut() {
            if let TerminatorKind::Call {
                func,
                target: Some(target),
                ..
            } = &data.terminator.kind
                && let ty::FnDef(def_id, _) = func.ty(&body.local_decls, self.tcx).kind()
                && self.tcx.intrinsic(def_id).is_some()
                && self.tcx.item_name(def_id).as_str() == "cold_path"
            {
                data.terminator.kind = TerminatorKind::goto(*target);
            }
            if let TerminatorKind::Drop { place, target, .. } = &data.terminator.kind {
                let ty = place.ty(&body.local_decls, self.tcx).ty;
                let glue = Instance::resolve_drop_glue(self.tcx, ty);
                if let InstanceKind::Shim(ShimKind::DropGlue(_, None)) = glue.def {
                    data.terminator.kind = TerminatorKind::goto(*target);
                }
            }
        }
    }

    /// Drops the messages of panics whose location is inside `core`. They say more
    /// about `core` than about the program, and take a lot of space.
    fn shorten_panics(&self, body: &mut Body<'tcx>, instance: Instance<'tcx>) {
        let tcx = self.tcx;
        let is_core = |krate| tcx.crate_name(krate).as_str() == "core";
        let caller = instance.def.requires_caller_location(tcx).then_some(false);
        let is_ours = |data: &BasicBlockData<'tcx>| {
            let TerminatorKind::Call { func, target, .. } = &data.terminator.kind else {
                return false;
            };
            let ty::FnDef(def_id, _) = func.ty(&body.local_decls, tcx).kind() else {
                return false;
            };
            // Others that do not return may do so because of what the program
            // passes to them. Only a function that is declared like this panics.
            let output = tcx.fn_sig(def_id).skip_binder().output().skip_binder();
            is_core(def_id.krate)
                && (output.is_never() || target.is_none() && is_precondition_check(tcx, def_id))
                && tcx.intrinsic(def_id).is_none()
                && !tcx.is_foreign_item(def_id)
                && body.caller_location_span(data.terminator.source_info, caller, tcx, |span| {
                    let file = tcx.sess.source_map().lookup_source_file(topmost(span).lo());
                    is_core(file.cnum)
                })
        };
        let blocks = body.basic_blocks.iter_enumerated();
        let found: Vec<_> = blocks
            .filter(|(_, data)| is_ours(data))
            .map(|(block, _)| block)
            .collect();
        for block in found {
            body.basic_blocks.as_mut()[block].terminator.kind = panic_in_core();
        }
    }

    /// Replaces calls of small functions by their code.
    fn inline(&mut self, body: &mut Body<'tcx>) {
        // The code of the callees comes behind this, and is done already.
        let count = body.basic_blocks.len();
        let mut size = cost(body);
        for block in (0..count).map(BasicBlock::new) {
            let Some((callee, abi)) = self.callee(body, block) else {
                continue;
            };
            if self.active.contains(&callee) || self.active.len() > 40 {
                continue;
            }
            let limit = self.limit(callee);
            if limit == 0 {
                continue;
            }
            let code = self.body(callee);
            if !reaching_return(code).contains(START_BLOCK) {
                // Nothing after the call matters, and the call not much.
                let first = &code.basic_blocks[START_BLOCK];
                let only_panics = first.statements.is_empty() && is_panic_in_core(first);
                let end = &mut body.basic_blocks.as_mut()[block].terminator.kind;
                if only_panics {
                    *end = panic_in_core();
                } else if let TerminatorKind::Call { target, .. } = end {
                    *target = None;
                }
                continue;
            }
            let mut code = code.clone();
            if is_precondition_check(self.tcx, callee.def_id()) {
                self.panic_elsewhere(&mut code, callee);
            }
            let mut added = cost(&code);
            if added > limit && added < 8 * limit && abi != ExternAbi::RustCall {
                specialize(self.tcx, body, block, &mut code);
                added = cost(&code);
            }
            if added > limit || size + added > LARGE || !can_be_inlined(&code) {
                continue;
            }
            size += added;
            integrate(self.tcx, body, block, callee, abi, code);
        }
    }

    /// What a block ends with a call of, if that can be inlined.
    fn callee(&self, body: &Body<'tcx>, block: BasicBlock) -> Option<(Instance<'tcx>, ExternAbi)> {
        let TerminatorKind::Call {
            func,
            target: Some(_),
            ..
        } = &body.basic_blocks[block].terminator.kind
        else {
            return None;
        };
        let ty = func.ty(&body.local_decls, self.tcx);
        let ty::FnDef(def_id, args) = ty.kind() else {
            return None;
        };
        let args = args.no_bound_vars()?;
        let callee = Instance::try_resolve(self.tcx, env(), def_id, args).ok()??;
        // The backend leaves these to the code in `core`.
        let callee = match callee.def {
            InstanceKind::Intrinsic(id)
                if matches!(
                    self.tcx.item_name(id).as_str(),
                    "integer_min" | "integer_max"
                ) =>
            {
                Instance::new_raw(id, callee.args)
            }
            _ => callee,
        };
        let sound = match callee.def {
            InstanceKind::Item(_) => true,
            InstanceKind::Shim(shim) => matches!(
                shim,
                ShimKind::ClosureOnce { .. } | ShimKind::FnPtr(..) | ShimKind::Clone(..)
            ),
            _ => false,
        };
        let abi = ty.fn_sig(self.tcx).abi();
        (sound && self.known.contains(&callee)).then_some((callee, abi))
    }

    /// The highest cost for which to inline a function.
    fn limit(&self, callee: Instance<'tcx>) -> usize {
        let InstanceKind::Item(def_id) = callee.def else {
            return HINTED;
        };
        let attrs = self.tcx.codegen_fn_attrs(def_id);
        let special = CodegenFnAttrFlags::COLD | CodegenFnAttrFlags::NAKED;
        if attrs.flags.intersects(special) {
            return 0;
        }
        let is_closure = |ty: Ty<'tcx>| matches!(ty.kind(), ty::Closure(..));
        let takes_closure = callee
            .args
            .types()
            .any(|ty| ty.walk().any(|part| part.as_type().is_some_and(is_closure)));
        match attrs.inline {
            InlineAttr::Never => 0,
            InlineAttr::Always | InlineAttr::Force { .. } => ALWAYS,
            InlineAttr::Hint => HINTED,
            InlineAttr::None if self.tcx.is_closure_like(def_id) || takes_closure => HINTED,
            InlineAttr::None => SMALL,
        }
    }

    /// Debug builds check the arguments of unsafe functions in functions that
    /// only panic or return. Only the check is worth inlining: if it fails, call
    /// the function after all.
    fn panic_elsewhere(&self, body: &mut Body<'tcx>, callee: Instance<'tcx>) {
        if body.basic_blocks.iter().any(is_panic_in_core) {
            // This is short already.
            return;
        }
        let returns = reaching_return(body);
        let defs = Defs::new(body);
        if !body.args_iter().all(|arg| defs.is_single(arg)) || !returns.contains(START_BLOCK) {
            return;
        }
        let ty = Ty::new_fn_def(self.tcx, callee.def_id(), ty::Binder::dummy(callee.args));
        let args: Vec<_> = body.args_iter().map(Place::from).collect();
        for block in body.basic_blocks.indices() {
            if returns.contains(block) {
                continue;
            }
            let data = &mut body.basic_blocks.as_mut()[block];
            let info = data.terminator.source_info;
            let args = args.iter().map(|arg| Spanned {
                node: Operand::Copy(*arg),
                span: info.span,
            });
            data.statements.clear();
            data.terminator.kind = TerminatorKind::Call {
                func: Operand::Constant(Box::new(ConstOperand {
                    span: info.span,
                    user_ty: None,
                    const_: Const::zero_sized(ty),
                })),
                args: args.collect(),
                destination: RETURN_PLACE.into(),
                target: None,
                unwind: UnwindAction::Unreachable,
                call_source: rustc_middle::mir::CallSource::Misc,
                fn_span: info.span,
            };
        }
        simplify_blocks(body);
    }
}

/// What the optimizer makes of panics inside `core`. rustc only uses this for
/// panics in functions that must not unwind, and here none does.
fn panic_in_core<'tcx>() -> TerminatorKind<'tcx> {
    TerminatorKind::UnwindTerminate(UnwindTerminateReason::Abi)
}

fn is_panic_in_core(data: &BasicBlockData<'_>) -> bool {
    matches!(data.terminator.kind, TerminatorKind::UnwindTerminate(_))
}

fn is_precondition_check(tcx: TyCtxt<'_>, function: DefId) -> bool {
    let name = tcx.opt_item_name(function);
    name.is_some_and(|name| name.as_str() == "precondition_check")
}

/// Replaces settings of the compiler by their values.
struct Settings<'tcx>(TyCtxt<'tcx>);

impl<'tcx> MutVisitor<'tcx> for Settings<'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.0
    }

    fn visit_operand(&mut self, operand: &mut Operand<'tcx>, _: Location) {
        if let Operand::RuntimeChecks(checks) = operand {
            let value = checks.value(self.0.sess);
            *operand = number(self.0, value.into(), self.0.types.bool);
        }
    }
}

/// Whether a statement does anything that the backend cares about.
fn has_effect(statement: &StatementKind<'_>) -> bool {
    use rustc_middle::mir::NonDivergingIntrinsic::Assume;
    match statement {
        StatementKind::Assign(_)
        | StatementKind::SetDiscriminant { .. }
        | StatementKind::StorageLive(_)
        | StatementKind::StorageDead(_) => true,
        StatementKind::Intrinsic(intrinsic) => !matches!(**intrinsic, Assume(_)),
        _ => false,
    }
}

/// A constant integer, `bool` or `char`.
fn number<'tcx>(tcx: TyCtxt<'tcx>, value: u128, ty: Ty<'tcx>) -> Operand<'tcx> {
    Operand::Constant(Box::new(ConstOperand {
        span: rustc_span::DUMMY_SP,
        user_ty: None,
        const_: Const::from_bits(tcx, value, env(), ty),
    }))
}

/// The value of such a constant.
fn known_number<'tcx>(tcx: TyCtxt<'tcx>, operand: &Operand<'tcx>) -> Option<u128> {
    let constant = operand.constant()?;
    let ty = constant.const_.ty();
    if !(ty.is_integral() || ty.is_bool() || ty.is_char()) {
        return None;
    }
    constant.const_.try_eval_bits(tcx, env())
}

/// About how much code there is.
fn cost(body: &Body<'_>) -> usize {
    let mut total = 0;
    for data in body.basic_blocks.iter() {
        for statement in &data.statements {
            total += match &statement.kind {
                StatementKind::Assign(assign) => match &assign.1 {
                    Rvalue::Aggregate(_, fields) => fields.len(),
                    _ => 1,
                },
                StatementKind::StorageLive(_) | StatementKind::StorageDead(_) => 0,
                _ => 1,
            };
        }
        total += match &data.terminator.kind {
            TerminatorKind::Call { args, .. } => 3 + args.len(),
            TerminatorKind::Drop { .. } => 4,
            TerminatorKind::SwitchInt { targets, .. } => targets.all_targets().len(),
            TerminatorKind::Assert { .. } => 1,
            _ => 0,
        };
    }
    total
}

fn can_be_inlined(body: &Body<'_>) -> bool {
    body.basic_blocks.iter().all(|data| {
        !matches!(
            data.terminator.kind,
            TerminatorKind::TailCall { .. }
                | TerminatorKind::InlineAsm { .. }
                | TerminatorKind::Yield { .. }
                | TerminatorKind::CoroutineDrop
        )
    })
}

/// The blocks from which the function can return.
fn reaching_return(body: &Body<'_>) -> DenseBitSet<BasicBlock> {
    let mut found = DenseBitSet::new_empty(body.basic_blocks.len());
    loop {
        let mut changed = false;
        for (block, data) in body.basic_blocks.iter_enumerated() {
            let returns = matches!(data.terminator.kind, TerminatorKind::Return)
                || data
                    .terminator
                    .successors()
                    .any(|next| found.contains(next));
            changed |= returns && found.insert(block);
        }
        if !changed {
            return found;
        }
    }
}

fn assign<'tcx>(info: SourceInfo, place: Place<'tcx>, value: Rvalue<'tcx>) -> Statement<'tcx> {
    Statement::new(info, StatementKind::Assign(Box::new((place, value))))
}

fn copy_of<'tcx>(local: Local) -> Operand<'tcx> {
    Operand::Copy(local.into())
}

/// Puts the constant arguments of a call into the callee's code.
fn specialize<'tcx>(
    tcx: TyCtxt<'tcx>,
    body: &Body<'tcx>,
    block: BasicBlock,
    code: &mut Body<'tcx>,
) {
    let TerminatorKind::Call { args, .. } = &body.basic_blocks[block].terminator.kind else {
        unreachable!("not a call");
    };
    let defs = Defs::new(code);
    let mut values = Values::new(tcx);
    for (param, arg) in code.args_iter().zip(args) {
        if let Operand::Constant(_) = arg.node
            && defs.is_single(param)
        {
            values.same.insert(param, arg.node.clone());
        }
    }
    if values.same.is_empty() {
        return;
    }
    for (block, data) in code
        .basic_blocks
        .as_mut_preserves_cfg()
        .iter_enumerated_mut()
    {
        values.visit_basic_block_data(block, data);
    }
    clean_up(tcx, code);
}

/// Replaces the call at the end of a block by the callee's code.
fn integrate<'tcx>(
    tcx: TyCtxt<'tcx>,
    body: &mut Body<'tcx>,
    block: BasicBlock,
    callee: Instance<'tcx>,
    abi: ExternAbi,
    mut code: Body<'tcx>,
) {
    let terminator = body.basic_blocks[block].terminator.clone();
    let info = terminator.source_info;
    let TerminatorKind::Call {
        args,
        destination,
        target: Some(target),
        ..
    } = terminator.kind
    else {
        unreachable!("not a call that returns");
    };
    let mut before = vec![];
    let mut after = vec![];

    // The callee gets locals of its own for the result and the arguments.
    let first = body.local_decls.next_index().index();
    for decl in code.local_decls.iter() {
        body.local_decls
            .push(LocalDecl::new(decl.ty, decl.source_info.span));
    }
    let map = |local: Local| Local::new(first + local.index());
    let always = always_storage_live_locals(&code);
    for local in code.local_decls.indices().filter(|l| always.contains(*l)) {
        before.push(Statement::new(info, StatementKind::StorageLive(map(local))));
    }
    let mut dest = destination;
    if dest
        .projection
        .iter()
        .any(|elem| matches!(elem, PlaceElem::Deref | PlaceElem::Index(_)))
    {
        // The callee may change what this address depends on.
        let address = Rvalue::RawPtr(RawPtrKind::Mut, dest);
        let ty = address.ty(&body.local_decls, tcx);
        let pointer = body.local_decls.push(LocalDecl::new(ty, info.span));
        before.push(assign(info, pointer.into(), address));
        dest = tcx.mk_place_deref(pointer.into());
    }
    let mut params = code.args_iter().map(map);
    let mut pass = |value| {
        let param = params.next().expect("as many arguments as parameters");
        let value = Rvalue::Use(value, WithRetag::Yes);
        before.push(assign(info, param.into(), value));
    };
    // Calls of closures pass the arguments in a tuple.
    let spread = abi == ExternAbi::RustCall && code.spread_arg.is_none();
    for (i, arg) in args.iter().enumerate() {
        if !spread || i + 1 < args.len() {
            pass(arg.node.clone());
            continue;
        }
        let ty = arg.node.ty(&body.local_decls, tcx);
        let tuple = match arg.node.place() {
            Some(place) => place,
            None if ty.tuple_fields().is_empty() => continue,
            None => {
                let tuple = body.local_decls.push(LocalDecl::new(ty, info.span));
                let value = Rvalue::Use(arg.node.clone(), WithRetag::Yes);
                body.basic_blocks.as_mut()[block].statements.push(assign(
                    info,
                    tuple.into(),
                    value,
                ));
                tuple.into()
            }
        };
        for (i, ty) in ty.tuple_fields().iter().enumerate() {
            pass(Operand::Copy(tcx.mk_place_field(
                tuple,
                FieldIdx::new(i),
                ty,
            )));
        }
    }
    assert!(params.next().is_none(), "as many arguments as parameters");
    let result = Rvalue::Use(Operand::Copy(map(RETURN_PLACE).into()), WithRetag::Yes);
    after.push(assign(info, dest, result));
    for local in code.local_decls.indices().filter(|l| always.contains(*l)) {
        after.push(Statement::new(info, StatementKind::StorageDead(map(local))));
    }

    let first_block = body.basic_blocks.next_index().index();
    let count = code.basic_blocks.len();
    let mut renumber = Renumber {
        tcx,
        first_local: first,
        first_scope: body.source_scopes.next_index().index(),
        first_block,
        returns_to: BasicBlock::new(first_block + count),
        callee,
        call: info,
        scope: body.source_scopes[info.scope].clone(),
    };
    renumber.visit_body(&mut code);
    body.source_scopes.append(&mut code.source_scopes);
    let blocks = body.basic_blocks.as_mut();
    blocks.append(code.basic_blocks.as_mut());
    let mut end = BasicBlockData::new(
        Terminator {
            source_info: info,
            kind: TerminatorKind::goto(target),
        },
        false,
    );
    end.statements.extend(after);
    blocks.push(end);
    blocks[block].statements.extend(before);
    blocks[block].terminator.kind = TerminatorKind::goto(BasicBlock::new(first_block));
}

/// Gives everything in a function the numbers that it has in the caller.
struct Renumber<'tcx> {
    tcx: TyCtxt<'tcx>,
    first_local: usize,
    first_scope: usize,
    first_block: usize,
    /// What follows after the callee returns.
    returns_to: BasicBlock,
    callee: Instance<'tcx>,
    /// Where the call is.
    call: SourceInfo,
    scope: SourceScopeData<'tcx>,
}

impl<'tcx> MutVisitor<'tcx> for Renumber<'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.tcx
    }

    fn visit_local(&mut self, local: &mut Local, _: PlaceContext, _: Location) {
        *local = Local::new(self.first_local + local.index());
    }

    fn visit_source_scope(&mut self, scope: &mut SourceScope) {
        *scope = SourceScope::new(self.first_scope + scope.index());
    }

    /// `Location::caller()` and panic messages depend on this.
    fn visit_source_scope_data(&mut self, data: &mut SourceScopeData<'tcx>) {
        self.super_source_scope_data(data);
        if data.parent_scope.is_none() {
            // The callee's outermost scope, which goes into that of the call.
            data.parent_scope = Some(self.call.scope);
            data.inlined = Some((self.callee, self.call.span));
            data.inlined_parent_scope = if self.scope.inlined.is_some() {
                Some(self.call.scope)
            } else {
                self.scope.inlined_parent_scope
            };
        } else if data.inlined_parent_scope.is_none() {
            data.inlined_parent_scope = Some(SourceScope::new(self.first_scope));
        }
    }

    fn visit_terminator(&mut self, terminator: &mut Terminator<'tcx>, location: Location) {
        if let TerminatorKind::Return = terminator.kind {
            terminator.kind = TerminatorKind::goto(self.returns_to);
            self.visit_source_info(&mut terminator.source_info);
        } else {
            self.super_terminator(terminator, location);
            let first = self.first_block;
            terminator.successors_mut(|block| *block = BasicBlock::new(first + block.index()));
        }
    }
}

/// Removes what is not needed, until there is nothing more to find.
fn clean_up<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) {
    simplify_blocks(body);
    let mut threads = 100;
    for _ in 0..12 {
        let mut changed = propagate(tcx, body);
        changed |= split_locals(tcx, body);
        changed |= propagate_in_blocks(tcx, body);
        changed |= compute(tcx, body);
        changed |= use_facts(tcx, body);
        changed |= thread_jumps(tcx, body, &mut threads);
        changed |= simplify_blocks(body);
        changed |= merge_copies(body);
        changed |= remove_unused(tcx, body);
        if !changed {
            break;
        }
    }
    remove_locals(tcx, body);
}

/// Joins blocks, skips empty ones, and removes those that cannot be reached.
fn simplify_blocks(body: &mut Body<'_>) -> bool {
    let mut changed = false;
    // Where jumps to an empty block end up.
    let count = body.basic_blocks.len();
    let mut goal: IndexVec<BasicBlock, BasicBlock> = body.basic_blocks.indices().collect();
    for block in body.basic_blocks.indices() {
        let mut at = block;
        for _ in 0..count {
            let data = &body.basic_blocks[at];
            match data.terminator.kind {
                TerminatorKind::Goto { target, .. } if data.statements.is_empty() => at = target,
                _ => break,
            }
        }
        goal[block] = at;
    }
    let blocks = body.basic_blocks.as_mut();
    for data in blocks.iter_mut() {
        data.terminator.successors_mut(|next| {
            changed |= goal[*next] != *next;
            *next = goal[*next];
        });
        if let TerminatorKind::SwitchInt { targets, .. } = &data.terminator.kind
            && let Some(first) = targets.all_targets().first()
            && targets.all_targets().iter().all(|target| target == first)
        {
            data.terminator.kind = TerminatorKind::goto(*first);
            changed = true;
        }
    }

    let mut jumps = IndexVec::from_elem(0, blocks);
    let mut reached = DenseBitSet::new_empty(count);
    let mut todo = vec![START_BLOCK];
    jumps[START_BLOCK] = 1;
    while let Some(block) = todo.pop() {
        if reached.insert(block) {
            for next in blocks[block].terminator.successors() {
                jumps[next] += 1;
                todo.push(next);
            }
        }
    }
    for block in reached.clone().iter() {
        if !reached.contains(block) {
            continue;
        }
        while let TerminatorKind::Goto { target, .. } = blocks[block].terminator.kind
            && target != block
            && jumps[target] == 1
        {
            let statements = std::mem::take(&mut blocks[target].statements);
            let terminator = blocks[target].terminator.clone();
            blocks[block].statements.extend(statements);
            blocks[block].terminator = terminator;
            reached.remove(target);
            changed = true;
        }
    }

    if reached.count() < count {
        changed = true;
        let mut numbers = IndexVec::from_elem(START_BLOCK, blocks);
        for (number, block) in reached.iter().enumerate() {
            numbers[block] = BasicBlock::new(number);
        }
        let mut index = 0;
        blocks.raw.retain(|_| {
            index += 1;
            reached.contains(BasicBlock::new(index - 1))
        });
        for data in blocks.iter_mut() {
            data.terminator
                .successors_mut(|next| *next = numbers[*next]);
        }
    }
    changed
}

/// How often and where locals get a value.
struct Defs {
    /// More than one also stands for anything complicated.
    count: IndexVec<Local, usize>,
    borrowed: DenseBitSet<Local>,
}

impl Defs {
    fn new(body: &Body<'_>) -> Self {
        let borrowed = borrowed_locals(body);
        let mut count = IndexVec::from_elem(0, &body.local_decls);
        for local in body.args_iter() {
            count[local] = 1;
        }
        for local in borrowed.iter() {
            count[local] = 2;
        }
        let mut write = |place: &Place<'_>| {
            if place.projection.is_empty() {
                count[place.local] += 1;
            } else if !place.is_indirect() {
                count[place.local] += 2;
            }
        };
        for data in body.basic_blocks.iter() {
            for statement in &data.statements {
                match &statement.kind {
                    StatementKind::Assign(assign) => write(&assign.0),
                    StatementKind::SetDiscriminant { place, .. } => write(place),
                    _ => {}
                }
            }
            if let TerminatorKind::Call { destination, .. } = &data.terminator.kind {
                write(destination);
            }
        }
        Defs { count, borrowed }
    }

    /// Whether this local always has the same value where it is used.
    fn is_single(&self, local: Local) -> bool {
        self.count[local] == 1
    }

    fn is_borrowed(&self, local: Local) -> bool {
        self.borrowed.contains(local)
    }
}

/// What is known about the values of locals.
struct Values<'tcx> {
    tcx: TyCtxt<'tcx>,
    /// Those that are equal to another local or a constant.
    same: FxHashMap<Local, Operand<'tcx>>,
    /// Those that point to a place.
    target: FxHashMap<Local, Place<'tcx>>,
    /// Those that are the same bits as another local, with a different type.
    cast: FxHashMap<Local, Local>,
    /// Pointers to slices that were pointers to arrays, with the array's length.
    arrays: FxHashMap<Local, (Local, u64)>,
    changed: bool,
}

impl<'tcx> Values<'tcx> {
    fn new(tcx: TyCtxt<'tcx>) -> Self {
        Values {
            tcx,
            same: FxHashMap::default(),
            target: FxHashMap::default(),
            cast: FxHashMap::default(),
            arrays: FxHashMap::default(),
            changed: false,
        }
    }

    fn local(&self, mut local: Local) -> Local {
        while let Some(Operand::Copy(place)) = self.same.get(&local) {
            local = place.local;
        }
        local
    }
}

impl<'tcx> MutVisitor<'tcx> for Values<'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.tcx
    }

    fn visit_place(&mut self, place: &mut Place<'tcx>, context: PlaceContext, _: Location) {
        let writes = context.is_mutating_use() && !place.is_indirect();
        if writes || matches!(context, PlaceContext::NonUse(_)) {
            return;
        }
        for _ in 0..100 {
            let local = self.local(place.local);
            if local != place.local {
                place.local = local;
                self.changed = true;
            }
            let Some((PlaceElem::Deref, rest)) = place.projection.split_first() else {
                break;
            };
            if let Some(target) = self.target.get(&local) {
                *place = target.project_deeper(rest, self.tcx);
                self.changed = true;
            } else if let Some((array, _)) = self.arrays.get(&local)
                && let Some(PlaceElem::Index(_)) = rest.first()
            {
                place.local = *array;
                self.changed = true;
            } else {
                break;
            }
        }
        let find = |elem: &PlaceElem<'tcx>| match elem {
            PlaceElem::Index(index) => Some(self.local(*index)).filter(|new| new != index),
            _ => None,
        };
        if place.projection.iter().any(|elem| find(&elem).is_some()) {
            let elems = place.projection.iter();
            let elems = elems.map(|elem| find(&elem).map_or(elem, PlaceElem::Index));
            place.projection = self.tcx.mk_place_elems_from_iter(elems);
            self.changed = true;
        }
    }

    fn visit_operand(&mut self, operand: &mut Operand<'tcx>, location: Location) {
        if let Operand::Move(place) = operand {
            *operand = Operand::Copy(*place);
        }
        self.super_operand(operand, location);
        if let Operand::Copy(place) = operand
            && let Some(local) = place.as_local()
            && let Some(constant @ Operand::Constant(_)) = self.same.get(&local)
        {
            *operand = constant.clone();
            self.changed = true;
        }
    }

    fn visit_rvalue(&mut self, value: &mut Rvalue<'tcx>, location: Location) {
        if let Rvalue::CopyForDeref(place) = value {
            *value = Rvalue::Use(Operand::Copy(*place), WithRetag::No);
        }
        self.super_rvalue(value, location);
        if let Rvalue::Cast(CastKind::PtrToPtr | CastKind::Transmute, Operand::Copy(place), _) =
            value
        {
            while let Some(local) = place.as_local()
                && let Some(from) = self.cast.get(&local)
            {
                *place = (*from).into();
                self.changed = true;
            }
        }
        if let Rvalue::UnaryOp(UnOp::PtrMetadata, Operand::Copy(place)) = value
            && let Some(local) = place.as_local()
            && let Some((_, len)) = self.arrays.get(&local)
        {
            let len = number(self.tcx, (*len).into(), self.tcx.types.usize);
            *value = Rvalue::Use(len, WithRetag::No);
            self.changed = true;
        }
    }
}

/// Uses the values of locals that are only set once directly.
fn propagate<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) -> bool {
    let defs = Defs::new(body);
    let mut values = Values::new(tcx);
    let decls = &body.local_decls;
    let ty = |local: Local| decls[local].ty;
    for data in body.basic_blocks.iter() {
        for statement in &data.statements {
            let StatementKind::Assign(assign) = &statement.kind else {
                continue;
            };
            let Some(dest) = assign.0.as_local() else {
                continue;
            };
            if !defs.is_single(dest) || dest == RETURN_PLACE {
                continue;
            }
            // A place whose address cannot change.
            let is_fixed = |place: &Place<'tcx>| {
                !place
                    .projection
                    .iter()
                    .any(|elem| matches!(elem, PlaceElem::Index(_)))
                    && (!place.is_indirect() || defs.is_single(place.local))
            };
            let single = |operand: &Operand<'tcx>| {
                let local = operand.place()?.as_local()?;
                defs.is_single(local).then_some(local)
            };
            match &assign.1 {
                Rvalue::Use(constant @ Operand::Constant(_), _) => {
                    values.same.insert(dest, constant.clone());
                }
                Rvalue::Use(operand, _) => {
                    if let Some(from) = single(operand)
                        && ty(from) == ty(dest)
                    {
                        values.same.insert(dest, Operand::Copy(from.into()));
                    }
                }
                Rvalue::Ref(_, _, place) | Rvalue::RawPtr(_, place) if is_fixed(place) => {
                    values.target.insert(dest, *place);
                }
                Rvalue::Cast(CastKind::PtrToPtr | CastKind::Transmute, operand, to) => {
                    if let Some(from) = single(operand)
                        && to
                            .builtin_deref(true)
                            .is_some_and(|ty| layout_is_sized(tcx, ty))
                        && let Some(old) = ty(from).builtin_deref(true)
                        && layout_is_sized(tcx, old)
                    {
                        values.cast.insert(dest, from);
                    }
                    // Between references and pointers to the same type.
                    if let Some(from) = single(operand)
                        && let Some(pointee) = to.builtin_deref(true)
                        && ty(from).builtin_deref(true) == Some(pointee)
                        && !ty(from).is_box()
                    {
                        values.target.insert(dest, tcx.mk_place_deref(from.into()));
                    }
                }
                Rvalue::Cast(
                    CastKind::PointerCoercion(PointerCoercion::Unsize, _),
                    operand,
                    to,
                ) => {
                    if let Some(from) = single(operand)
                        && let Some(array) = ty(from).builtin_deref(true)
                        && let ty::Array(_, len) = array.kind()
                        && let Some(slice) = to.builtin_deref(true)
                        && slice.is_slice()
                        && let Some(len) = len.try_to_target_usize(tcx)
                    {
                        values.arrays.insert(dest, (from, len));
                    }
                }
                _ => {}
            }
        }
    }
    for (block, data) in body
        .basic_blocks
        .as_mut_preserves_cfg()
        .iter_enumerated_mut()
    {
        values.visit_basic_block_data(block, data);
    }
    values.changed
}

/// The locals that a statement or terminator sets, at least in part.
fn written(statement: &StatementKind<'_>) -> Option<Local> {
    let place = match statement {
        StatementKind::Assign(assign) => assign.0,
        StatementKind::SetDiscriminant { place, .. } => **place,
        StatementKind::StorageLive(local) | StatementKind::StorageDead(local) => {
            return Some(*local);
        }
        _ => return None,
    };
    (!place.is_indirect()).then_some(place.local)
}

/// Uses values of all locals that are not borrowed directly, but only until the
/// end of the block that sets them.
fn propagate_in_blocks<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) -> bool {
    let defs = Defs::new(body);
    let mut values = Values::new(tcx);
    let decls = &body.local_decls;
    for (block, data) in body
        .basic_blocks
        .as_mut_preserves_cfg()
        .iter_enumerated_mut()
    {
        values.same.clear();
        let end = data.statements.len();
        for (statement_index, statement) in data.statements.iter_mut().enumerate() {
            let location = Location {
                block,
                statement_index,
            };
            values.visit_statement(statement, location);
            if let Some(local) = written(&statement.kind) {
                values.same.retain(|to, from| {
                    *to != local && from.place().is_none_or(|from| from.local != local)
                });
            }
            if let StatementKind::Assign(assign) = &statement.kind
                && let (dest, Rvalue::Use(value, _)) = &**assign
                && let Some(dest) = dest.as_local()
                && !defs.is_borrowed(dest)
            {
                let from = value.place().map(|place| place.as_local());
                let usable = match from {
                    None => true,
                    Some(Some(from)) => {
                        from != dest && !defs.is_borrowed(from) && decls[from].ty == decls[dest].ty
                    }
                    Some(None) => false,
                };
                if usable && !matches!(value, Operand::RuntimeChecks(_)) {
                    values.same.insert(dest, value.clone());
                }
            }
        }
        let location = Location {
            block,
            statement_index: end,
        };
        values.visit_terminator(&mut data.terminator, location);
    }
    values.changed
}

/// Computes what only depends on constants.
fn compute<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) -> bool {
    let mut changed = false;
    let decls = &body.local_decls;
    for data in body.basic_blocks.as_mut().iter_mut() {
        for statement in &mut data.statements {
            if let StatementKind::Assign(assign) = &mut statement.kind
                && let Some(value) = evaluate(tcx, &assign.1)
            {
                let ty = assign.1.ty(decls, tcx);
                assign.1 = Rvalue::Use(number(tcx, value, ty), WithRetag::No);
                changed = true;
            }
            if let StatementKind::Assign(assign) = &mut statement.kind
                && let Some((value, overflow)) = evaluate_checked(tcx, &assign.1)
            {
                let ty = assign.1.ty(decls, tcx).tuple_fields()[0];
                let fields = [(value, ty), (overflow.into(), tcx.types.bool)];
                let fields = fields.map(|(value, ty)| number(tcx, value, ty));
                let fields = IndexVec::from_raw(fields.to_vec());
                assign.1 = Rvalue::Aggregate(Box::new(AggregateKind::Tuple), fields);
                changed = true;
            }
        }
        if let TerminatorKind::Call {
            func,
            args,
            destination,
            target: Some(target),
            ..
        } = &data.terminator.kind
            && let ty::FnDef(def_id, _) = func.ty(decls, tcx).kind()
            && tcx.intrinsic(def_id).is_some()
            && tcx.item_name(def_id).as_str() == "ctpop"
            && let Some(value) = known_number(tcx, &args[0].node)
        {
            let ones = number(tcx, value.count_ones().into(), tcx.types.u32);
            let info = data.terminator.source_info;
            let set = assign(info, *destination, Rvalue::Use(ones, WithRetag::No));
            data.statements.push(set);
            data.terminator.kind = TerminatorKind::goto(*target);
            changed = true;
        }
        let target = match &data.terminator.kind {
            TerminatorKind::SwitchInt { discr, targets } => {
                known_number(tcx, discr).map(|value| targets.target_for_value(value))
            }
            TerminatorKind::Assert {
                cond,
                expected,
                target,
                ..
            } => (known_number(tcx, cond) == Some((*expected).into())).then_some(*target),
            _ => None,
        };
        if let Some(target) = target {
            data.terminator.kind = TerminatorKind::goto(target);
            changed = true;
        }
    }
    changed
}

/// The value of unsigned arithmetic with an overflow flag.
fn evaluate_checked<'tcx>(tcx: TyCtxt<'tcx>, value: &Rvalue<'tcx>) -> Option<(u128, bool)> {
    let Rvalue::BinaryOp(op, operands) = value else {
        return None;
    };
    let (left, right) = &**operands;
    let ty = left.constant()?.const_.ty();
    let bits = layout(tcx, ty)?.size.bits();
    if is_signed(ty) || bits > 64 {
        return None;
    }
    let (a, b) = (known_number(tcx, left)?, known_number(tcx, right)?);
    let result = match op {
        BinOp::AddWithOverflow => a + b,
        BinOp::SubWithOverflow => a.wrapping_sub(b),
        BinOp::MulWithOverflow => a * b,
        _ => return None,
    };
    let kept = result & (u128::MAX >> (128 - bits));
    Some((kept, kept != result))
}

/// The value of an expression with constant integers.
fn evaluate<'tcx>(tcx: TyCtxt<'tcx>, value: &Rvalue<'tcx>) -> Option<u128> {
    match value {
        Rvalue::BinaryOp(op, operands) => {
            let (left, right) = &**operands;
            let ty = left.constant()?.const_.ty();
            let (a, b) = (known_number(tcx, left)?, known_number(tcx, right)?);
            let order = match ty.kind() {
                ty::Int(int) => {
                    let shift = 128 - int.bit_width().unwrap_or(32);
                    let extend = |value: u128| ((value << shift) as i128) >> shift;
                    extend(a).cmp(&extend(b))
                }
                _ => a.cmp(&b),
            };
            let result = match op {
                BinOp::Eq => order.is_eq(),
                BinOp::Ne => order.is_ne(),
                BinOp::Lt => order.is_lt(),
                BinOp::Le => order.is_le(),
                BinOp::Gt => order.is_gt(),
                BinOp::Ge => order.is_ge(),
                _ => {
                    let bits = layout(tcx, ty)?.size.bits();
                    let result = match op {
                        BinOp::Add => a.wrapping_add(b),
                        BinOp::Sub => a.wrapping_sub(b),
                        BinOp::Mul => a.wrapping_mul(b),
                        BinOp::BitAnd => a & b,
                        BinOp::BitOr => a | b,
                        BinOp::BitXor => a ^ b,
                        _ => return None,
                    };
                    return Some(result & (u128::MAX >> (128 - bits)));
                }
            };
            Some(result.into())
        }
        Rvalue::Cast(CastKind::IntToInt, operand, to) => {
            let from = operand.constant()?.const_.ty();
            let value = known_number(tcx, operand)?;
            if is_signed(from) || !to.is_integral() {
                return None;
            }
            Some(value & (u128::MAX >> (128 - layout(tcx, *to)?.size.bits())))
        }
        Rvalue::UnaryOp(UnOp::Not, operand) if operand.constant()?.const_.ty().is_bool() => {
            Some(known_number(tcx, operand)? ^ 1)
        }
        _ => None,
    }
}

/// A comparison that is known to be true. The operator is one of `Lt`, `Le`, `Eq`
/// and `Ne`, and the operands are locals or numbers.
#[derive(Clone, PartialEq)]
struct Fact<'tcx> {
    op: BinOp,
    left: Term<'tcx>,
    right: Term<'tcx>,
}

#[derive(Clone, Copy, PartialEq)]
enum Term<'tcx> {
    Local(Local, Ty<'tcx>),
    Number(u128, Ty<'tcx>),
}

impl<'tcx> Fact<'tcx> {
    fn new(op: BinOp, left: Term<'tcx>, right: Term<'tcx>) -> Option<Self> {
        let (op, left, right) = match op {
            BinOp::Lt | BinOp::Le | BinOp::Eq | BinOp::Ne => (op, left, right),
            BinOp::Gt => (BinOp::Lt, right, left),
            BinOp::Ge => (BinOp::Le, right, left),
            _ => return None,
        };
        Some(Fact { op, left, right })
    }

    fn opposite(&self) -> Self {
        let (op, swap) = match self.op {
            BinOp::Lt => (BinOp::Le, true),
            BinOp::Le => (BinOp::Lt, true),
            BinOp::Eq => (BinOp::Ne, false),
            _ => (BinOp::Eq, false),
        };
        let (left, right) = if swap {
            (self.right, self.left)
        } else {
            (self.left, self.right)
        };
        Fact { op, left, right }
    }

    fn mentions(&self, local: Local) -> bool {
        let is = |term| matches!(term, Term::Local(other, _) if other == local);
        is(self.left) || is(self.right)
    }

    /// Whether this says that `term`, which is unsigned, is not less than a number.
    fn is_at_least(&self, term: Term<'tcx>, number: u128) -> bool {
        match (self.op, self.left) {
            (BinOp::Le, Term::Number(least, _)) => self.right == term && least >= number,
            (BinOp::Lt, Term::Number(below, _)) => self.right == term && below + 1 >= number,
            _ => false,
        }
    }

    /// Whether the other one is true if this one is.
    fn implies(&self, other: &Self) -> bool {
        let same = self.left == other.left && self.right == other.right;
        let swapped = self.left == other.right && self.right == other.left;
        match (self.op, other.op) {
            (a, b) if a == b && same => true,
            (BinOp::Eq | BinOp::Ne, op) if op == self.op => swapped,
            (BinOp::Lt, BinOp::Le) => same,
            (BinOp::Lt, BinOp::Ne) => same || swapped,
            (BinOp::Eq, BinOp::Le) => same || swapped,
            // Less than a number, and so than larger ones.
            (BinOp::Lt, BinOp::Lt) => match (self.right, other.right) {
                (Term::Number(a, ty), Term::Number(b, _)) => {
                    self.left == other.left && !is_signed(ty) && a <= b
                }
                _ => false,
            },
            _ => false,
        }
    }
}

/// Removes tests whose result follows from an earlier one, and checks for
/// overflow where there cannot be any.
fn use_facts<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) -> bool {
    let borrowed = borrowed_locals(body);
    let term = |operand: &Operand<'tcx>| {
        if let Some(value) = known_number(tcx, operand) {
            return Some(Term::Number(value, operand.constant()?.const_.ty()));
        }
        let local = operand.place()?.as_local()?;
        let ty = body.local_decls[local].ty;
        let usable = !borrowed.contains(local) && (ty.is_integral() || ty.is_char());
        usable.then_some(Term::Local(local, ty))
    };
    let order: Vec<_> = rustc_middle::mir::traversal::reverse_postorder(body)
        .map(|(block, _)| block)
        .collect();
    let mut at_start: IndexVec<BasicBlock, Vec<Fact<'tcx>>> =
        IndexVec::from_elem(vec![], &body.basic_blocks);
    let mut edits = vec![];
    for block in order {
        let data = &body.basic_blocks[block];
        let mut facts = at_start[block].clone();
        // Locals that say whether something is true.
        let mut flags: Vec<(Local, Fact<'tcx>)> = vec![];
        for (statement_index, statement) in data.statements.iter().enumerate() {
            let mut flag = None;
            if let StatementKind::Assign(assign) = &statement.kind
                && let Rvalue::BinaryOp(op, operands) = &assign.1
                && let Some(left) = term(&operands.0)
                && let Some(right) = term(&operands.1)
            {
                let location = Location {
                    block,
                    statement_index,
                };
                let known = |fact: &Fact<'tcx>| facts.iter().any(|known| known.implies(fact));
                let is_one = matches!(right, Term::Number(1, _));
                if let Some(fact) = Fact::new(*op, left, right) {
                    if known(&fact) {
                        edits.push((location, Edit::Known(true)));
                    } else if known(&fact.opposite()) {
                        edits.push((location, Edit::Known(false)));
                    } else {
                        flag = assign.0.as_local().map(|local| (local, fact));
                    }
                } else if *op == BinOp::AddWithOverflow && is_one {
                    let is_less = |fact: &Fact<'tcx>| fact.op == BinOp::Lt && fact.left == left;
                    if facts.iter().any(is_less) {
                        edits.push((location, Edit::CannotOverflow));
                    }
                } else if *op == BinOp::SubWithOverflow
                    && let Term::Number(count, _) = right
                    && let Term::Local(_, ty) = left
                    && !is_signed(ty)
                    && facts.iter().any(|fact| fact.is_at_least(left, count))
                {
                    edits.push((location, Edit::CannotOverflow));
                } else if *op == BinOp::SubWithOverflow
                    && is_one
                    && let Term::Local(_, ty) = left
                    && !is_signed(ty)
                {
                    let not_zero = Fact {
                        op: BinOp::Ne,
                        left,
                        right: Term::Number(0, ty),
                    };
                    let is_more = |fact: &Fact<'tcx>| fact.op == BinOp::Lt && fact.right == left;
                    if known(&not_zero) || facts.iter().any(is_more) {
                        edits.push((location, Edit::CannotOverflow));
                    }
                }
            }
            if let Some(local) = written(&statement.kind) {
                facts.retain(|fact| !fact.mentions(local));
                flags.retain(|(flag, fact)| *flag != local && !fact.mentions(local));
            }
            // A local that is compared with itself is rare, but possible.
            flags.extend(flag.filter(|(local, fact)| !fact.mentions(*local)));
        }

        // What holds after the block ends in one way or another.
        let find = |operand: &Operand<'tcx>| {
            let local = operand.place()?.as_local()?;
            let flag = flags.iter().rev().find(|(flag, _)| *flag == local);
            flag.map(|(_, fact)| fact.clone())
        };
        let mut ways: Vec<(BasicBlock, Option<Fact<'tcx>>)> = vec![];
        match &data.terminator.kind {
            TerminatorKind::SwitchInt { discr, targets } => {
                let flag = find(discr);
                let value = term(discr);
                for (number, target) in targets.iter() {
                    let fact = match (&flag, value) {
                        (Some(fact), _) if number == 0 => Some(fact.opposite()),
                        (Some(fact), _) => Some(fact.clone()),
                        (None, Some(local @ Term::Local(_, ty))) => {
                            Fact::new(BinOp::Eq, local, Term::Number(number, ty))
                        }
                        _ => None,
                    };
                    ways.push((target, fact));
                }
                // Only two-way switches say anything about the other values.
                let fact = match targets.iter().collect::<Vec<_>>()[..] {
                    [(0, _)] if flag.is_some() => flag,
                    [(1, _)] if flag.is_some() => flag.map(|fact| fact.opposite()),
                    [(number, _)] => match value {
                        Some(local @ Term::Local(_, ty)) => {
                            Fact::new(BinOp::Ne, local, Term::Number(number, ty))
                        }
                        _ => None,
                    },
                    _ => None,
                };
                ways.push((targets.otherwise(), fact));
            }
            TerminatorKind::Assert {
                cond,
                expected,
                target,
                ..
            } => {
                let fact = find(cond);
                let fact = fact.map(|fact| if *expected { fact } else { fact.opposite() });
                ways.push((*target, fact));
            }
            TerminatorKind::Goto { target, .. } => ways.push((*target, None)),
            TerminatorKind::Call {
                destination,
                target: Some(target),
                ..
            } => {
                facts.retain(|fact| !fact.mentions(destination.local));
                ways.push((*target, None));
            }
            _ => {}
        }
        for (target, fact) in ways {
            if target != START_BLOCK && body.basic_blocks.predecessors()[target].len() == 1 {
                at_start[target] = facts.iter().cloned().chain(fact).collect();
            }
        }
    }

    let changed = !edits.is_empty();
    // From the end, so that insertions do not move the others.
    edits.sort_by_key(|(location, _)| std::cmp::Reverse(*location));
    for (location, edit) in edits {
        let blocks = body.basic_blocks.as_mut_preserves_cfg();
        let statement = &mut blocks[location.block].statements[location.statement_index];
        let info = statement.source_info;
        let StatementKind::Assign(assignment) = &mut statement.kind else {
            unreachable!("it was one");
        };
        if let Edit::Known(value) = edit {
            let value = number(tcx, value.into(), tcx.types.bool);
            assignment.1 = Rvalue::Use(value, WithRetag::No);
            continue;
        }
        let ty = assignment.1.ty(&body.local_decls, tcx);
        let Rvalue::BinaryOp(op, operands) = &assignment.1 else {
            unreachable!("it was one");
        };
        let op = if *op == BinOp::AddWithOverflow {
            BinOp::Add
        } else {
            BinOp::Sub
        };
        let result = LocalDecl::new(ty.tuple_fields()[0], info.span);
        let result = body.local_decls.push(result);
        let set = assign(info, result.into(), Rvalue::BinaryOp(op, operands.clone()));
        let no_overflow = number(tcx, 0, tcx.types.bool);
        let fields = IndexVec::from_raw(vec![copy_of(result), no_overflow]);
        assignment.1 = Rvalue::Aggregate(Box::new(AggregateKind::Tuple), fields);
        blocks[location.block]
            .statements
            .insert(location.statement_index, set);
    }
    changed
}

fn is_signed(ty: Ty<'_>) -> bool {
    matches!(ty.kind(), ty::Int(_))
}

enum Edit {
    /// The comparison has this result.
    Known(bool),
    CannotOverflow,
}

/// Lets jumps to a block that only tests something go directly to where that test
/// leads, if its result is known for the jump.
fn thread_jumps<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>, budget: &mut usize) -> bool {
    let borrowed = borrowed_locals(body);
    let mut changed = false;
    for block in body.basic_blocks.indices() {
        if *budget == 0 {
            break;
        }
        let successors: Vec<_> = body.basic_blocks[block].terminator.successors().collect();
        if !matches!(
            body.basic_blocks[block].terminator.kind,
            TerminatorKind::Goto { .. } | TerminatorKind::SwitchInt { .. }
        ) {
            continue;
        }
        for (index, next) in successors.into_iter().enumerate() {
            let data = &body.basic_blocks[next];
            let TerminatorKind::SwitchInt { discr, targets } = &data.terminator.kind else {
                continue;
            };
            let Some(tested) = discr.place().and_then(|place| place.as_local()) else {
                continue;
            };
            if next == block || data.statements.len() > 4 || borrowed.contains(tested) {
                continue;
            }
            // What the block's statements do to the known values.
            let mut known = Known::default();
            known.before(tcx, body, block, 8);
            known.after(tcx, body, block, index);
            for statement in &data.statements {
                known.statement(tcx, &statement.kind);
            }
            let Some(value) = known
                .0
                .get(&tested)
                .and_then(|value| known_number(tcx, value))
            else {
                continue;
            };
            let target = targets.target_for_value(value);
            let mut copy = data.clone();
            copy.terminator.kind = TerminatorKind::goto(target);
            let copy = body.basic_blocks.as_mut().push(copy);
            let mut at = 0;
            body.basic_blocks.as_mut()[block]
                .terminator
                .successors_mut(|next| {
                    if at == index {
                        *next = copy;
                    }
                    at += 1;
                });
            changed = true;
            *budget -= 1;
            if *budget == 0 {
                break;
            }
        }
    }
    changed
}

/// Locals that are known to be constant. Borrowed ones may be wrong.
#[derive(Default)]
struct Known<'tcx>(FxHashMap<Local, Operand<'tcx>>);

impl<'tcx> Known<'tcx> {
    /// Adds what is known at the start of a block, if there is only one way to
    /// get there.
    fn before(&mut self, tcx: TyCtxt<'tcx>, body: &Body<'tcx>, block: BasicBlock, depth: usize) {
        let predecessors = &body.basic_blocks.predecessors()[block];
        let &[only] = &predecessors[..] else {
            return;
        };
        if depth == 0 || block == START_BLOCK {
            return;
        }
        self.before(tcx, body, only, depth - 1);
        let mut next = body.basic_blocks[only].terminator.successors();
        let index = next.position(|next| next == block).expect("a successor");
        self.after(tcx, body, only, index);
    }

    /// Continues with what is known after a block, when it leaves through the
    /// successor with this index.
    fn after(&mut self, tcx: TyCtxt<'tcx>, body: &Body<'tcx>, block: BasicBlock, index: usize) {
        let data = &body.basic_blocks[block];
        for statement in &data.statements {
            self.statement(tcx, &statement.kind);
        }
        match &data.terminator.kind {
            TerminatorKind::SwitchInt { discr, targets } => {
                if let Some(local) = discr.place().and_then(|place| place.as_local())
                    && let Some((value, target)) = targets.iter().nth(index)
                    && targets
                        .all_targets()
                        .iter()
                        .filter(|t| **t == target)
                        .count()
                        == 1
                {
                    let ty = body.local_decls[local].ty;
                    self.0.insert(local, number(tcx, value, ty));
                }
            }
            TerminatorKind::Call { destination, .. } => {
                self.0.remove(&destination.local);
            }
            _ => {}
        }
    }

    fn statement(&mut self, tcx: TyCtxt<'tcx>, statement: &StatementKind<'tcx>) {
        let value = match statement {
            StatementKind::Assign(assign) if assign.0.as_local().is_some() => match &assign.1 {
                Rvalue::Use(Operand::Copy(from) | Operand::Move(from), _) => {
                    from.as_local().and_then(|from| self.0.get(&from)).cloned()
                }
                Rvalue::Use(constant, _) => known_number(tcx, constant).map(|_| constant.clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(local) = written(statement) {
            match value {
                Some(value) => self.0.insert(local, value),
                None => self.0.remove(&local),
            };
        }
    }
}

/// Counts how often locals are mentioned, other than for their storage.
struct Uses(IndexVec<Local, usize>);

impl<'tcx> Visitor<'tcx> for Uses {
    fn visit_local(&mut self, local: Local, context: PlaceContext, _: Location) {
        if !matches!(
            context,
            PlaceContext::NonUse(NonUseContext::StorageLive | NonUseContext::StorageDead)
        ) {
            self.0[local] += 1;
        }
    }
}

/// Whether a local is mentioned at all.
struct Mentions(Local, bool);

impl<'tcx> Visitor<'tcx> for Mentions {
    fn visit_local(&mut self, local: Local, _: PlaceContext, _: Location) {
        self.1 |= local == self.0;
    }
}

/// Computes values directly in the local that they are copied to later in the
/// same block.
fn merge_copies(body: &mut Body<'_>) -> bool {
    let defs = Defs::new(body);
    let mut uses = Uses(IndexVec::from_elem(0, &body.local_decls));
    uses.visit_body(body);
    let decls = &body.local_decls;
    let mut changed = false;
    for (block, data) in body
        .basic_blocks
        .as_mut_preserves_cfg()
        .iter_enumerated_mut()
    {
        let location = Location {
            block,
            statement_index: 0,
        };
        let mut i = 0;
        while i < data.statements.len() {
            let index = i;
            i += 1;
            let StatementKind::Assign(assign) = &data.statements[index].kind else {
                continue;
            };
            let (dest, Rvalue::Use(Operand::Copy(from) | Operand::Move(from), _)) = &**assign
            else {
                continue;
            };
            let (Some(dest), Some(from)) = (dest.as_local(), from.as_local()) else {
                continue;
            };
            // Set once and used once, here.
            if dest == from
                || !defs.is_single(from)
                || uses.0[from] != 2
                || defs.is_borrowed(dest)
                || decls[dest].ty != decls[from].ty
            {
                continue;
            }
            let is_def = |statement: &Statement<'_>| match &statement.kind {
                StatementKind::Assign(assign) => assign.0.as_local() == Some(from),
                _ => false,
            };
            let Some(def) = data.statements[..index].iter().rposition(is_def) else {
                continue;
            };
            let mut mentions = Mentions(dest, false);
            for statement in &data.statements[def + 1..index] {
                mentions.visit_statement(statement, location);
            }
            if mentions.1 {
                continue;
            }
            let StatementKind::Assign(assign) = &mut data.statements[def].kind else {
                unreachable!("it was one");
            };
            assign.0 = dest.into();
            data.statements[index].kind = StatementKind::Nop;
            changed = true;
        }
        data.statements.retain(|s| s.kind != StatementKind::Nop);
    }
    changed
}

/// Removes statements that set what is not used any more.
fn remove_unused<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) -> bool {
    let borrowed = borrowed_locals(body);
    let mut unused = vec![];
    let mut live = MaybeLiveLocals
        .iterate_to_fixpoint(tcx, body, None)
        .into_results_cursor(body);
    for (block, data) in body.basic_blocks.iter_enumerated() {
        for (statement_index, statement) in data.statements.iter().enumerate().rev() {
            let place = match &statement.kind {
                StatementKind::Assign(assign) => assign.0,
                StatementKind::SetDiscriminant { place, .. } => **place,
                _ => continue,
            };
            if place.is_indirect() || borrowed.contains(place.local) {
                continue;
            }
            let location = Location {
                block,
                statement_index,
            };
            // This analysis runs backwards.
            live.seek_before_primary_effect(location);
            if !live.get().contains(place.local) {
                unused.push(location);
            }
        }
    }
    drop(live);
    let changed = !unused.is_empty();
    let blocks = body.basic_blocks.as_mut_preserves_cfg();
    // Later ones in a block come first.
    for location in unused {
        blocks[location.block]
            .statements
            .remove(location.statement_index);
    }
    changed
}

/// Removes locals that are not used, and storage markers that do not matter.
fn remove_locals<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) {
    let borrowed = borrowed_locals(body);
    for data in body.basic_blocks.as_mut_preserves_cfg().iter_mut() {
        data.statements.retain(|statement| match &statement.kind {
            StatementKind::StorageLive(local) | StatementKind::StorageDead(local) => {
                borrowed.contains(*local)
            }
            _ => true,
        });
    }
    let mut uses = Uses(IndexVec::from_elem(0, &body.local_decls));
    uses.visit_body(body);
    let mut numbers = IndexVec::from_elem(RETURN_PLACE, &body.local_decls);
    let mut next = 0;
    let fixed = body.arg_count;
    for local in body.local_decls.indices() {
        if local.index() <= fixed || uses.0[local] > 0 {
            numbers[local] = Local::new(next);
            next += 1;
        }
    }
    let mut index = 0;
    body.local_decls.raw.retain(|_| {
        index += 1;
        index - 1 <= fixed || uses.0[Local::new(index - 1)] > 0
    });
    struct Rename<'tcx>(TyCtxt<'tcx>, IndexVec<Local, Local>);
    impl<'tcx> MutVisitor<'tcx> for Rename<'tcx> {
        fn tcx(&self) -> TyCtxt<'tcx> {
            self.0
        }
        fn visit_local(&mut self, local: &mut Local, _: PlaceContext, _: Location) {
            *local = self.1[*local];
        }
    }
    let mut rename = Rename(tcx, numbers);
    for (block, data) in body
        .basic_blocks
        .as_mut_preserves_cfg()
        .iter_enumerated_mut()
    {
        rename.visit_basic_block_data(block, data);
    }
}

/// The locals that replace one with fields.
struct Parts {
    /// For enums, which variant it is.
    tag: Option<Local>,
    fields: Vec<Vec<Local>>,
}

/// Replaces structs, tuples and enums by a local for each of their fields, if
/// nothing needs them as a whole.
fn split_locals<'tcx>(tcx: TyCtxt<'tcx>, body: &mut Body<'tcx>) -> bool {
    let borrowed = borrowed_locals(body);
    let mut candidates = DenseBitSet::new_empty(body.local_decls.len());
    for local in body.vars_and_temps_iter() {
        let ty = body.local_decls[local].ty;
        if !borrowed.contains(local) && field_types(tcx, ty).is_some() {
            candidates.insert(local);
        }
    }
    loop {
        let mut whole = Whole {
            tcx,
            body,
            candidates: &candidates,
            found: DenseBitSet::new_empty(body.local_decls.len()),
        };
        whole.visit_body(body);
        let before = candidates.count();
        candidates.subtract(&whole.found);
        if candidates.count() == before {
            break;
        }
    }
    if candidates.is_empty() {
        return false;
    }

    let mut parts: FxHashMap<Local, Parts> = FxHashMap::default();
    for local in candidates.iter() {
        let decl = &body.local_decls[local];
        let (ty, span) = (decl.ty, decl.source_info.span);
        let mut add = |ty| body.local_decls.push(LocalDecl::new(ty, span));
        let tag = ty.is_enum().then(|| add(ty.discriminant_ty(tcx)));
        let types = field_types(tcx, ty).expect("checked before");
        let fields = types.into_iter();
        let fields = fields.map(|types| types.into_iter().map(&mut add).collect());
        parts.insert(
            local,
            Parts {
                tag,
                fields: fields.collect(),
            },
        );
    }

    let mut fields = Fields { tcx, parts: &parts };
    let blocks = body.basic_blocks.as_mut_preserves_cfg();
    for (block, data) in blocks.iter_enumerated_mut() {
        let mut out = Vec::with_capacity(data.statements.len());
        for mut statement in std::mem::take(&mut data.statements) {
            let location = Location {
                block,
                statement_index: 0,
            };
            fields.visit_statement(&mut statement, location);
            split_statement(tcx, &mut body.local_decls, &parts, statement, &mut out);
        }
        data.statements.extend(out);
        let location = Location {
            block,
            statement_index: 0,
        };
        fields.visit_terminator(&mut data.terminator, location);
    }
    true
}

/// The types of the fields of every variant, if this type can be split.
fn field_types<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<Vec<Vec<Ty<'tcx>>>> {
    let normalize = |ty| tcx.try_normalize_erasing_regions(env(), ty).ok();
    let types: Vec<Vec<_>> = match ty.kind() {
        ty::Tuple(fields) => vec![fields.to_vec()],
        ty::Closure(_, args) => vec![args.as_closure().upvar_tys().to_vec()],
        ty::Adt(def, args) if (def.is_struct() || def.is_enum()) && !def.repr().simd() => {
            let variants = def.variants().iter();
            let variants = variants.map(|variant| {
                let fields = variant.fields.iter();
                fields
                    .map(|field| normalize(field.ty(tcx, args)))
                    .collect::<Option<Vec<_>>>()
            });
            variants.collect::<Option<_>>()?
        }
        _ => return None,
    };
    let count: usize = types.iter().map(|fields| fields.len()).sum();
    if count > FIELDS || types.is_empty() {
        return None;
    }
    let layout = layout(tcx, ty)?;
    let sized = types.iter().flatten().all(|ty| layout_is_sized(tcx, *ty));
    (layout.is_sized() && layout.align.bytes() <= 4 && !layout.is_uninhabited() && sized)
        .then_some(types)
}

fn layout<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<TyAndLayout<'tcx>> {
    tcx.layout_of(env().as_query_input(ty)).ok()
}

fn layout_is_sized<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> bool {
    layout(tcx, ty).is_some_and(|layout| layout.is_sized())
}

/// Finds candidates that are used as a whole, in ways that `split_statement`
/// cannot replace.
struct Whole<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    body: &'a Body<'tcx>,
    candidates: &'a DenseBitSet<Local>,
    found: DenseBitSet<Local>,
}

impl<'tcx> Visitor<'tcx> for Whole<'_, 'tcx> {
    fn visit_statement(&mut self, statement: &Statement<'tcx>, location: Location) {
        let is_candidate = |place: &Place<'tcx>| {
            place
                .as_local()
                .is_some_and(|local| self.candidates.contains(local))
        };
        match &statement.kind {
            StatementKind::StorageLive(_) | StatementKind::StorageDead(_) => return,
            StatementKind::SetDiscriminant { place, .. } if is_candidate(place) => return,
            StatementKind::Assign(assign) => {
                let (dest, value) = &**assign;
                match value {
                    Rvalue::Aggregate(kind, _) if is_candidate(dest) => {
                        if let AggregateKind::Adt(_, _, _, _, Some(_)) = **kind {
                            unreachable!("a union");
                        }
                        self.visit_rvalue(value, location);
                        return;
                    }
                    Rvalue::Discriminant(place) if is_candidate(place) => {
                        self.visit_place(
                            dest,
                            PlaceContext::MutatingUse(
                                rustc_middle::mir::visit::MutatingUseContext::Store,
                            ),
                            location,
                        );
                        return;
                    }
                    Rvalue::Use(Operand::Copy(from) | Operand::Move(from), _) => {
                        let ty = dest.ty(self.body, self.tcx).ty;
                        // Enums cannot be written in parts, because which part
                        // there is depends on the variant.
                        match (is_candidate(dest), is_candidate(from)) {
                            (true, true) => return,
                            (true, false) if from.projection.len() < 4 => {
                                let context = PlaceContext::NonMutatingUse(
                                    rustc_middle::mir::visit::NonMutatingUseContext::Copy,
                                );
                                self.visit_place(from, context, location);
                                return;
                            }
                            (false, true) if !ty.is_enum() => {
                                let context = PlaceContext::MutatingUse(
                                    rustc_middle::mir::visit::MutatingUseContext::Store,
                                );
                                self.visit_place(dest, context, location);
                                return;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        self.super_statement(statement, location);
    }

    fn visit_place(&mut self, place: &Place<'tcx>, context: PlaceContext, location: Location) {
        let fields = match place.projection.first() {
            Some(PlaceElem::Field(..)) => true,
            Some(PlaceElem::Downcast(..)) => {
                matches!(place.projection.get(1), Some(PlaceElem::Field(..)))
            }
            _ => false,
        };
        if !fields {
            self.found.insert(place.local);
        }
        self.visit_projection(place.as_ref(), context, location);
    }

    fn visit_local(&mut self, local: Local, _: PlaceContext, _: Location) {
        // Indices and the like, which have no fields.
        self.found.insert(local);
    }
}

/// Replaces fields of split locals.
struct Fields<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    parts: &'a FxHashMap<Local, Parts>,
}

impl<'tcx> MutVisitor<'tcx> for Fields<'_, 'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.tcx
    }

    fn visit_place(&mut self, place: &mut Place<'tcx>, _: PlaceContext, _: Location) {
        let Some(parts) = self.parts.get(&place.local) else {
            return;
        };
        let (variant, rest) = match place.projection.split_first() {
            Some((PlaceElem::Downcast(_, variant), rest)) => (*variant, rest),
            _ => (VariantIdx::ZERO, &place.projection[..]),
        };
        if let Some((PlaceElem::Field(field, _), rest)) = rest.split_first() {
            let local = parts.fields[variant.index()][field.index()];
            *place = Place::from(local).project_deeper(rest, self.tcx);
        }
    }
}

/// Replaces a statement that is about a split local as a whole.
fn split_statement<'tcx>(
    tcx: TyCtxt<'tcx>,
    decls: &mut IndexVec<Local, LocalDecl<'tcx>>,
    parts: &FxHashMap<Local, Parts>,
    statement: Statement<'tcx>,
    out: &mut Vec<Statement<'tcx>>,
) {
    let info = statement.source_info;
    let find = |place: &Place<'tcx>| {
        let local = place.as_local()?;
        Some((local, parts.get(&local)?))
    };
    let set_tag = |local: Local, tag: Local, variant: VariantIdx, ty: Ty<'tcx>| {
        let value = ty.discriminant_for_variant(tcx, variant);
        let value = number(tcx, value.expect("an enum").val, ty.discriminant_ty(tcx));
        let _ = local;
        assign(info, tag.into(), Rvalue::Use(value, WithRetag::No))
    };
    match &statement.kind {
        StatementKind::StorageLive(local) | StatementKind::StorageDead(local) => {
            if parts.contains_key(local) {
                return;
            }
        }
        StatementKind::SetDiscriminant {
            place,
            variant_index,
        } => {
            if let Some((local, whole)) = find(place) {
                let tag = whole.tag.expect("an enum");
                out.push(set_tag(local, tag, *variant_index, decls[local].ty));
                return;
            }
        }
        StatementKind::Assign(parts) => {
            let (dest, value) = &**parts;
            match (find(dest), value) {
                (Some((local, whole)), Rvalue::Aggregate(kind, values)) => {
                    let variant = match **kind {
                        AggregateKind::Adt(_, variant, ..) => variant,
                        _ => VariantIdx::ZERO,
                    };
                    let fields = &whole.fields[variant.index()];
                    // The values may refer to the old fields.
                    let old = whole.fields.iter().flatten().chain(&whole.tag);
                    let old: Vec<_> = old.copied().collect();
                    let clash = values.iter().any(|value| {
                        old.iter().any(|old| {
                            let mut mentions = Mentions(*old, false);
                            mentions.visit_operand(value, Location::START);
                            mentions.1
                        })
                    });
                    let mut late = vec![];
                    for (field, value) in fields.iter().zip(values.iter()) {
                        let mut value = value.clone();
                        if clash {
                            let ty = decls[*field].ty;
                            let copy = decls.push(LocalDecl::new(ty, info.span));
                            let set = Rvalue::Use(value, WithRetag::No);
                            out.push(assign(info, copy.into(), set));
                            value = copy_of(copy);
                        }
                        let set = Rvalue::Use(value, WithRetag::No);
                        late.push(assign(info, (*field).into(), set));
                    }
                    out.extend(late);
                    if let Some(tag) = whole.tag {
                        out.push(set_tag(local, tag, variant, decls[local].ty));
                    }
                    return;
                }
                (_, Rvalue::Discriminant(place)) => {
                    if let Some((_, whole)) = find(place) {
                        // Structs have a discriminant as well: 0.
                        let value = match whole.tag {
                            Some(tag) => copy_of(tag),
                            None => number(tcx, 0, dest.ty(decls, tcx).ty),
                        };
                        out.push(assign(info, *dest, Rvalue::Use(value, WithRetag::No)));
                        return;
                    }
                }
                (to, Rvalue::Use(Operand::Copy(from) | Operand::Move(from), _)) => {
                    let source = find(from);
                    let Some(local) = to.as_ref().or(source.as_ref()).map(|found| found.0) else {
                        out.push(statement);
                        return;
                    };
                    let ty = decls[local].ty;
                    let whole = layout(tcx, ty).expect("it has one");
                    let field = |place: &Place<'tcx>, variant: usize, index: usize, field_ty| {
                        let mut place = *place;
                        if ty.is_enum() {
                            let elem = PlaceElem::Downcast(None, VariantIdx::new(variant));
                            place = tcx.mk_place_elem(place, elem);
                        }
                        tcx.mk_place_field(place, FieldIdx::new(index), field_ty)
                    };
                    let types = field_types(tcx, ty).expect("it was split");
                    for (variant, types) in types.iter().enumerate() {
                        if ty.is_enum() && !exists(tcx, whole, variant) {
                            continue;
                        }
                        for (index, field_ty) in types.iter().enumerate() {
                            let part = |found: &Option<(Local, &Parts)>, place| match found {
                                Some((_, parts)) => parts.fields[variant][index].into(),
                                None => field(place, variant, index, *field_ty),
                            };
                            let value = Operand::Copy(part(&source, from));
                            let set = Rvalue::Use(value, WithRetag::No);
                            out.push(assign(info, part(&to, dest), set));
                        }
                    }
                    if let Some((_, to)) = to
                        && let Some(tag) = to.tag
                    {
                        let value = match source {
                            Some((_, from)) => {
                                let tag = from.tag.expect("the same type");
                                Rvalue::Use(copy_of(tag), WithRetag::No)
                            }
                            None => Rvalue::Discriminant(*from),
                        };
                        out.push(assign(info, tag.into(), value));
                    }
                    return;
                }
                _ => {}
            }
        }
        _ => {}
    }
    out.push(statement);
}

/// Whether an enum can be this variant.
fn exists<'tcx>(tcx: TyCtxt<'tcx>, layout: TyAndLayout<'tcx>, variant: usize) -> bool {
    let cx = ty::layout::LayoutCx::new(tcx, env());
    let variant = layout.for_variant(&cx, VariantIdx::new(variant));
    !variant.is_uninhabited()
}
