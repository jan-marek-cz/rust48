//! Intrinsics without a body to fall back to, and some that are better without.

use rustc_middle::mir::{Operand, SourceInfo};
use rustc_middle::ty::layout::ValidityRequirement;
use rustc_middle::ty::{self, Instance};
use rustc_span::Spanned;

use crate::emit::Reg;
use crate::function::{Lowering, Result, Value};
use crate::place::Slot;

impl<'tcx> Lowering<'_, 'tcx> {
    /// Returns whether it knows the intrinsic.
    pub fn intrinsic(
        &mut self,
        instance: Instance<'tcx>,
        args: &[Spanned<Operand<'tcx>>],
        dest: &Slot<'tcx>,
        source: SourceInfo,
    ) -> Result<bool> {
        let name = self.tcx.item_name(instance.def_id());
        if let Some(requirement) = ValidityRequirement::from_rustc_intrinsic(name) {
            let input = self.typing_env().as_query_input(instance.args.type_at(0));
            let valid = self.tcx.check_validity_requirement((requirement, input));
            if !valid.map_err(|_| "an unknown layout")? {
                self.panic();
            }
            return Ok(true);
        }
        let arg = |i: usize| &args[i].node;
        let bytes = dest.layout.size.bytes();
        match name.as_str() {
            "abort" | "abort_immediate" => {
                self.panic();
            }
            "caller_location" => self.store_location(dest, source)?,
            "black_box" => self.copy(dest, arg(0))?,
            // Up to 8 bytes, these are a single access.
            "volatile_load" | "unaligned_volatile_load" => {
                let from = self.target(arg(0))?;
                self.out.copy_place(&from, dest, bytes);
            }
            "volatile_store" | "unaligned_volatile_store" => {
                let to = self.target(arg(0))?;
                self.copy(&to, arg(1))?;
            }
            "copy" => self.memory_copy(arg(0), arg(1), arg(2), true)?,
            "volatile_copy_nonoverlapping_memory" | "volatile_copy_memory" => {
                self.memory_copy(arg(1), arg(0), arg(2), true)?;
            }
            // `core`'s version needs its formatting code, for an assertion.
            "typed_swap_nonoverlapping" => {
                let size = self.layout(instance.args.type_at(0))?.size.bytes();
                self.out.const_c(size);
                self.out.op("B=C A");
                self.set_pointers(arg(0), arg(1))?;
                self.out.swap();
            }
            "write_bytes" | "volatile_set_memory" => {
                let size = self.layout(instance.args.type_at(0))?.size.bytes();
                self.count(arg(2), size)?;
                self.load(Reg::A, arg(1))?;
                self.out.op("R0=A");
                self.load(Reg::A, arg(0))?;
                self.out.ops(&["A=A+A A", "D0=A", "A=R0"]);
                self.out.fill();
            }
            "compare_bytes" => {
                self.count(arg(2), 1)?;
                self.set_pointers(arg(0), arg(1))?;
                self.out.compare();
                self.out.put(Reg::C, dest, bytes);
            }
            "raw_eq" => {
                let size = self.layout(instance.args.type_at(0))?.size.bytes();
                self.out.const_c(size);
                self.out.op("B=C A");
                self.set_pointers(arg(0), arg(1))?;
                self.out.compare();
                self.out.test_to_c("?C=0 W");
                self.out.put(Reg::C, dest, bytes);
            }
            "arith_offset" => {
                self.offset(arg(0), arg(1), instance.args.type_at(0))?;
                self.out.put(Reg::A, dest, bytes);
            }
            "ptr_offset_from" | "ptr_offset_from_unsigned" => {
                let size = self.layout(instance.args.type_at(0))?.size.bytes();
                self.load(Reg::A, arg(0))?;
                self.load(Reg::C, arg(1))?;
                self.out.op("A=A-C W");
                // The division is exact, so shift out the power of two, and
                // multiply by the odd factor's inverse.
                let shift = size.trailing_zeros();
                for _ in 0..shift {
                    self.out.op("ASRB");
                }
                let odd = (size >> shift) as u32;
                if odd != 1 {
                    self.out.op("C=A W");
                    self.out.times(inverse(odd).into(), "W");
                }
                self.out.put(Reg::A, dest, bytes);
            }
            "ctpop" | "ctlz" | "ctlz_nonzero" | "cttz" | "cttz_nonzero" => {
                let size = self.layout(self.operand_ty(arg(0)))?.size.bytes();
                if size > 8 {
                    return Err(format!("the {name} intrinsic on 128 bits"));
                }
                self.load(Reg::A, arg(0))?;
                if name.as_str().starts_with("ctlz") {
                    self.out.leading_zeros(size);
                } else {
                    if name.as_str().starts_with("cttz") {
                        // `!x & (x - 1)` has a bit for every trailing zero.
                        self.out.ops(&["C=A W", "C=-C-1 W", "A=A-1 W", "A=A&C W"]);
                        self.out.const_c(u64::MAX >> (64 - 8 * size));
                        self.out.op("A=A&C W");
                    }
                    self.out.count_ones();
                }
                self.out.put(Reg::C, dest, bytes);
            }
            "saturating_add" | "saturating_sub" => {
                let int = self.int(dest.layout.ty)?;
                let op = if name.as_str() == "saturating_add" {
                    '+'
                } else {
                    '-'
                };
                self.load_both(arg(0), arg(1))?;
                if int.signed {
                    self.checked(op, int);
                    self.out.saturate_signed(int.bytes);
                } else {
                    self.out.saturating(op, int.bytes);
                }
                self.out.put(Reg::A, dest, bytes);
            }
            "bswap" | "bitreverse" => {
                if bytes > 8 {
                    return Err(format!("the {name} intrinsic on 128 bits"));
                }
                self.load(Reg::A, arg(0))?;
                if name.as_str() == "bswap" {
                    self.out.swap_bytes(bytes);
                } else {
                    self.out.reverse_bits(bytes);
                }
                self.out.put(Reg::C, dest, bytes);
            }
            "exact_div" => {
                let int = self.int(dest.layout.ty)?;
                let result = self.divide(false, int, arg(0), arg(1))?;
                self.out.put(result, dest, bytes);
            }
            "size_of_val" | "align_of_val" => {
                let ty = instance.args.type_at(0);
                let layout = self.layout(ty)?;
                if name.as_str() == "align_of_val" && !self.is_dyn(ty) {
                    self.out.const_c(layout.align.bytes());
                } else if layout.is_sized() {
                    self.out.const_c(layout.size.bytes());
                } else if let ty::Slice(_) | ty::Str = ty.kind() {
                    let pointer = self.pointer_in_frame(arg(0))?;
                    let len = pointer.part(4, dest.layout);
                    self.out.load_place(Reg::C, &len, 4);
                    self.out.times(self.field(layout, 0).size.bytes(), "W");
                    self.out.op("C=A W");
                } else if let ty::Dynamic(..) = ty.kind() {
                    let pointer = self.pointer_in_frame(arg(0))?;
                    // After the drop function: the size, then the alignment.
                    let entry = if name.as_str() == "size_of_val" { 1 } else { 2 };
                    let vtable = pointer.part(4, dest.layout);
                    self.out.load_entry(&vtable, entry);
                } else {
                    return Err(format!("the size of {ty}"));
                }
                self.out.put(Reg::C, dest, bytes);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn pointer_in_frame(&self, operand: &Operand<'tcx>) -> Result<Slot<'tcx>> {
        match operand.place() {
            Some(place) => self.place(place),
            None => Err("an intrinsic on a constant pointer".into()),
        }
    }

    /// What a pointer operand points to.
    fn target(&self, operand: &Operand<'tcx>) -> Result<Slot<'tcx>> {
        let pointer = self.pointer_in_frame(operand)?;
        let target = pointer.layout.ty.builtin_deref(true);
        pointer.deref(self.layout(target.expect("the operand is a pointer"))?)
    }

    /// Sets B to `count * size`. Loading operands keeps B.
    fn count(&mut self, count: &Operand<'tcx>, size: u64) -> Result<()> {
        self.load(Reg::C, count)?;
        self.out.times(size, "A");
        self.out.op("B=A A");
        Ok(())
    }

    /// Points D0 at `first`, and sets R0 to where `second` points.
    fn set_pointers(&mut self, first: &Operand<'tcx>, second: &Operand<'tcx>) -> Result<()> {
        self.load(Reg::A, second)?;
        self.out.ops(&["A=A+A A", "R0=A"]);
        self.load(Reg::A, first)?;
        self.out.ops(&["A=A+A A", "D0=A"]);
        Ok(())
    }

    pub fn memory_copy(
        &mut self,
        src: &Operand<'tcx>,
        dst: &Operand<'tcx>,
        count: &Operand<'tcx>,
        may_overlap: bool,
    ) -> Result<()> {
        let target = self.operand_ty(src).builtin_deref(true);
        let layout = self.layout(target.expect("copies are between pointers"))?;
        if let Value::Number(count, _) = self.value(count)?
            && let bytes = (count as u64).saturating_mul(layout.size.bytes())
            && bytes <= 8
            && let (Ok(from), Ok(to)) = (self.target(src), self.target(dst))
        {
            self.out.copy_place(&from, &to, bytes);
            return Ok(());
        }
        self.count(count, layout.size.bytes())?;
        self.set_pointers(src, dst)?;
        if may_overlap {
            self.out.copy_overlapping();
        } else {
            self.out.copy_forward();
        }
        Ok(())
    }
}

/// The inverse of an odd number modulo 2^32.
fn inverse(odd: u32) -> u32 {
    // Every step doubles the number of correct low bits, of which there are 3.
    (0..4).fold(odd, |x, _| {
        x.wrapping_mul(2u32.wrapping_sub(odd.wrapping_mul(x)))
    })
}
