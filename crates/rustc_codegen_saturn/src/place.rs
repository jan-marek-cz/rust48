//! Places in the frame and in memory, and how to access them.

use rustc_middle::ty::layout::TyAndLayout;

use crate::emit::{Emitter, Reg};

/// Copies of more than this many bytes use a loop.
const UNROLLED_COPY: u64 = 64;

/// What a place's offset is relative to.
#[derive(Clone, PartialEq)]
pub enum Base {
    Frame,
    /// The pointer stored at this frame offset.
    Pointer(i64),
    Symbol(String),
}

/// The length or vtable that belongs to an unsized place.
#[derive(Clone, Copy)]
pub struct Meta {
    /// Frame offset of the value.
    slot: i64,
    /// Subtracted from it, for subslices.
    minus: u64,
}

#[derive(Clone)]
pub struct Slot<'tcx> {
    pub base: Base,
    /// In nibbles.
    pub offset: i64,
    /// Array indices: the frame offset of a `usize`, and its unit in bytes.
    pub indices: Vec<(i64, u64)>,
    pub meta: Option<Meta>,
    pub layout: TyAndLayout<'tcx>,
}

impl<'tcx> Slot<'tcx> {
    pub fn frame(offset: i64, layout: TyAndLayout<'tcx>) -> Self {
        Slot {
            base: Base::Frame,
            offset,
            indices: vec![],
            meta: None,
            layout,
        }
    }

    /// The target of the pointer in this slot, with type `layout`.
    pub fn deref(&self, layout: TyAndLayout<'tcx>) -> Result<Self, String> {
        // rustc's `Derefer` pass leaves nothing else.
        let slot = self.in_frame().ok_or("nested dereferences")?;
        Ok(Slot {
            base: Base::Pointer(slot),
            offset: 0,
            indices: vec![],
            meta: layout.is_unsized().then_some(Meta {
                slot: slot + 8,
                minus: 0,
            }),
            layout,
        })
    }

    /// A part of this place.
    pub fn part(&self, bytes: u64, layout: TyAndLayout<'tcx>) -> Self {
        Slot {
            offset: self.offset + 2 * bytes as i64,
            layout,
            ..self.clone()
        }
    }

    /// Moves the start to `count` elements before the end of this slice.
    pub fn index_from_end(&mut self, count: u64, stride: u64) {
        let meta = self.meta.expect("slices have a length");
        self.indices.push((meta.slot, stride));
        self.offset -= 2 * ((meta.minus + count) * stride) as i64;
    }

    /// Drops `count` elements from this slice's length.
    pub fn shorten(&mut self, count: u64) {
        self.meta.as_mut().expect("slices have a length").minus += count;
    }

    /// The frame offset, if that is all there is to it.
    fn in_frame(&self) -> Option<i64> {
        (self.base == Base::Frame && self.indices.is_empty()).then_some(self.offset)
    }

    pub fn is_in_frame(&self) -> bool {
        self.in_frame().is_some()
    }
}

/// Addresses for D0 count nibbles and fit in the A field. Pointers count bytes
/// and are computed with all 32 bits, because not all hold real addresses.
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Nibbles,
    Bytes,
}

impl Emitter {
    /// `A = C * factor`, on the field `field`.
    pub fn times(&mut self, factor: u64, field: &str) {
        if factor == 0 {
            self.op("A=0 W");
            return;
        }
        self.op(format_args!("A=C {field}"));
        for bit in (0..factor.ilog2()).rev() {
            self.op(format_args!("A=A+A {field}"));
            if factor >> bit & 1 != 0 {
                self.op(format_args!("A=A+C {field}"));
            }
        }
    }

    /// Adds a constant to A, destroying C.
    fn add(&mut self, value: i64, field: &str) {
        if value != 0 {
            self.const_c(value.unsigned_abs());
            let sign = if value < 0 { '-' } else { '+' };
            self.op(format_args!("A=A{sign}C {field}"));
        }
    }

    /// Computes the address of `place` in A, destroying C and D. Returns what is
    /// left to add to it.
    fn partial_address(&mut self, place: &Slot, unit: Unit) -> i64 {
        let (field, scale) = match unit {
            Unit::Nibbles => ("A", 2),
            Unit::Bytes => ("W", 1),
        };
        // In nibbles.
        let mut offset = place.offset;
        match &place.base {
            Base::Frame => {
                self.ops(&["A=0 W", "AD1EX", "D1=A"]);
                offset -= self.cursor();
            }
            Base::Pointer(slot) => {
                self.load(Reg::A, *slot, 4);
                if unit == Unit::Nibbles {
                    self.op("A=A+A A");
                }
            }
            Base::Symbol(symbol) => {
                let known = offset.max(0);
                self.op("C=0 W");
                self.op(format_args!("LC(5) {symbol}+{known}"));
                self.op("A=C W");
                offset -= known;
            }
        }
        if unit == Unit::Bytes && !matches!(place.base, Base::Pointer(_)) {
            self.op("ASRB");
        }
        for &(slot, stride) in &place.indices {
            self.ops(&["C=A W", "D=C W"]);
            self.load(Reg::C, slot, 4);
            self.times(stride * scale, field);
            self.op("C=D W");
            self.op(format_args!("A=A+C {field}"));
        }
        offset * scale as i64 / 2
    }

    /// Sets A to the byte address of `place`, destroying C and D.
    pub fn address(&mut self, place: &Slot) {
        let rest = self.partial_address(place, Unit::Bytes);
        self.add(rest, "W");
    }

    /// Points D0 at `place`, destroying A, C and D.
    fn point(&mut self, place: &Slot) {
        let rest = self.partial_address(place, Unit::Nibbles);
        if rest.abs() <= 48 {
            self.op("D0=A");
            self.move_d0(rest);
        } else {
            self.add(rest, "A");
            self.op("D0=A");
        }
    }

    fn move_d0(&mut self, mut delta: i64) {
        let sign = if delta < 0 { '-' } else { '+' };
        while delta != 0 {
            let step = delta.abs().min(16);
            self.op(format_args!("D0=D0{sign} {step}"));
            delta -= step * delta.signum();
        }
    }

    /// Loads 1 to 8 bytes, zero-extended. If that is into C, A is kept.
    pub fn load_place(&mut self, reg: Reg, place: &Slot, bytes: u64) {
        if let Some(offset) = place.in_frame() {
            self.load(reg, offset, bytes);
            return;
        }
        if reg == Reg::C {
            self.op("R1=A");
        }
        self.point(place);
        if bytes < 8 {
            self.op(format_args!("{reg}=0 W"));
        }
        self.op(format_args!("{reg}=DAT0 {}", 2 * bytes));
        if reg == Reg::C {
            self.op("A=R1");
        }
    }

    /// Stores 1 to 8 bytes, keeping A and C.
    pub fn store_place(&mut self, reg: Reg, place: &Slot, bytes: u64) {
        if let Some(offset) = place.in_frame() {
            self.store(reg, offset, bytes);
            return;
        }
        self.ops(&["R1=A", "R2=C"]);
        self.point(place);
        self.ops(&["A=R1", "C=R2"]);
        self.op(format_args!("DAT0={reg} {}", 2 * bytes));
    }

    /// Loads the length or vtable of an unsized place into C, keeping A.
    pub fn load_meta(&mut self, meta: Meta) {
        self.load(Reg::C, meta.slot, 4);
        if meta.minus != 0 {
            self.ops(&["R1=A", "A=C W"]);
            self.add(-(meta.minus as i64), "W");
            self.ops(&["C=A W", "A=R1"]);
        }
    }

    /// Loads a 32-bit entry of the vtable that `pointer` points to into C.
    pub fn load_entry(&mut self, pointer: &Slot, entry: u64) {
        self.load_place(Reg::C, pointer, 4);
        self.ops(&["C=C+C A", "D0=C", "C=0 W"]);
        self.move_d0(8 * entry as i64);
        self.op("C=DAT0 8");
    }

    /// Copies between places that do not overlap, or are the same.
    pub fn copy_place(&mut self, from: &Slot, to: &Slot, bytes: u64) {
        let chunks = (0..bytes)
            .step_by(8)
            .map(|at| (2 * at as i64, (bytes - at).min(8)));
        match (from.in_frame(), to.in_frame()) {
            _ if bytes == 0 => {}
            (Some(from), Some(to)) if bytes <= UNROLLED_COPY => {
                for (at, size) in chunks {
                    self.load(Reg::A, from + at, size);
                    self.store(Reg::A, to + at, size);
                }
            }
            (None, Some(to)) if bytes <= UNROLLED_COPY => {
                self.point(from);
                for (at, size) in chunks {
                    self.move_d0(at.min(16));
                    self.op(format_args!("A=DAT0 {}", 2 * size));
                    self.store(Reg::A, to + at, size);
                }
            }
            (Some(from), None) if bytes <= UNROLLED_COPY => {
                self.point(to);
                for (at, size) in chunks {
                    self.load(Reg::A, from + at, size);
                    self.move_d0(at.min(16));
                    self.op(format_args!("DAT0=A {}", 2 * size));
                }
            }
            _ if bytes <= 8 => {
                self.load_place(Reg::A, from, bytes);
                self.store_place(Reg::A, to, bytes);
            }
            _ => {
                self.address(to);
                self.ops(&["A=A+A A", "R0=A"]);
                self.point(from);
                self.const_c(bytes);
                self.op("B=C A");
                self.copy_forward();
            }
        }
    }

    /// Copies B bytes from D0 to R0, both nibble addresses, from low addresses
    /// to high ones.
    pub fn copy_forward(&mut self) {
        self.each_chunk(|out, field, nibbles| {
            out.op(format_args!("A=DAT0 {field}"));
            out.op(format_args!("D0=D0+ {nibbles}"));
            out.ops(&["C=R0", "CD0EX"]);
            out.op(format_args!("DAT0=A {field}"));
            out.op(format_args!("D0=D0+ {nibbles}"));
            out.ops(&["CD0EX", "R0=C"]);
        });
    }

    /// Exchanges B bytes at D0 with those at R0.
    pub fn swap(&mut self) {
        self.each_chunk(|out, field, nibbles| {
            out.op(format_args!("A=DAT0 {field}"));
            out.ops(&["C=R0", "CD0EX", "R1=C"]);
            out.op(format_args!("C=DAT0 {field}"));
            out.op(format_args!("DAT0=A {field}"));
            out.op(format_args!("D0=D0+ {nibbles}"));
            out.ops(&["A=C W", "C=R1", "CD0EX", "R0=C"]);
            out.op(format_args!("DAT0=A {field}"));
            out.op(format_args!("D0=D0+ {nibbles}"));
        });
    }

    /// Runs `step` for B bytes: 8 at a time, then single ones. It gets the field
    /// to access, and its size in nibbles.
    fn each_chunk(&mut self, step: impl Fn(&mut Self, &str, u32)) {
        let (words, bytes, end) = (self.new_label(), self.new_label(), self.new_label());
        self.label(&words);
        self.op("LC(5) 8");
        self.branch_if("?B<C A", &bytes);
        self.op("B=B-C A");
        step(self, "W", 16);
        self.op(format_args!("GOTO {words}"));
        self.label(&bytes);
        self.op("B=B-1 A");
        self.op(format_args!("GOC {end}"));
        step(self, "B", 2);
        self.op(format_args!("GOTO {bytes}"));
        self.label(&end);
    }

    /// Like `copy_forward`, but also right if the ranges overlap.
    pub fn copy_overlapping(&mut self) {
        let (forward, again, end) = (self.new_label(), self.new_label(), self.new_label());
        self.ops(&["AD0EX", "D0=A", "C=R0"]);
        self.branch_if("?A>=C A", &forward);
        // Start at the ends and go down.
        self.ops(&["A=A+B A", "A=A+B A", "D0=A"]);
        self.ops(&["C=C+B A", "C=C+B A", "R0=C"]);
        self.label(&again);
        self.op("B=B-1 A");
        self.op(format_args!("GOC {end}"));
        self.ops(&["D0=D0- 2", "A=DAT0 B", "C=R0", "CD0EX"]);
        self.ops(&["D0=D0- 2", "DAT0=A B", "CD0EX", "R0=C"]);
        self.op(format_args!("GOTO {again}"));
        self.label(&forward);
        self.copy_forward();
        self.label(&end);
    }

    /// Sets B bytes at D0 to the low byte of A.
    pub fn fill(&mut self) {
        let (again, end) = (self.new_label(), self.new_label());
        self.label(&again);
        self.op("B=B-1 A");
        self.op(format_args!("GOC {end}"));
        self.ops(&["DAT0=A B", "D0=D0+ 2"]);
        self.op(format_args!("GOTO {again}"));
        self.label(&end);
    }

    /// Compares B bytes at D0 and R0 as `memcmp` does: C becomes 0, 1 or -1.
    pub fn compare(&mut self) {
        let (again, differ, less, end) = (
            self.new_label(),
            self.new_label(),
            self.new_label(),
            self.new_label(),
        );
        self.label(&again);
        self.ops(&["C=0 W", "B=B-1 A"]);
        self.op(format_args!("GOC {end}"));
        self.ops(&["A=DAT0 B", "D0=D0+ 2", "C=R0", "CD0EX", "R1=C"]);
        self.op("C=DAT0 B");
        self.branch_if("?A#C B", &differ);
        self.ops(&["D0=D0+ 2", "C=R1", "CD0EX", "R0=C"]);
        self.op(format_args!("GOTO {again}"));
        self.label(&differ);
        self.branch_if("?A<C B", &less);
        self.const_c(1);
        self.op(format_args!("GOTO {end}"));
        self.label(&less);
        self.ops(&["C=0 W", "C=C-1 W"]);
        self.label(&end);
    }
}
