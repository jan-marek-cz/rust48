//! Places in the frame and in memory, and how to access them.

use rustc_middle::ty::layout::TyAndLayout;

use crate::emit::{Emitter, Ptr, Reg, size};

/// Copies of more than this many bytes use a loop.
const UNROLLED_COPY: u64 = 64;

/// D0 is moved from one address to the next over at most this many nibbles.
/// Beyond that, loading the pointer again is shorter.
const NEAR: i64 = 80;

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
    /// The frame range of the local that this is in, if any.
    pub within: (i64, i64),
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
            within: (offset, offset + 2 * layout.size.bytes() as i64),
            indices: vec![],
            meta: None,
            layout,
        }
    }

    /// The target of the pointer in this slot, with type `layout`.
    pub fn deref(&self, layout: TyAndLayout<'tcx>) -> Result<Self, String> {
        // rustc's `Derefer` pass leaves nothing else.
        let slot = self.frame_offset().ok_or("nested dereferences")?;
        Ok(Slot {
            base: Base::Pointer(slot),
            offset: 0,
            within: (0, 0),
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
    pub fn frame_offset(&self) -> Option<i64> {
        (self.base == Base::Frame && self.indices.is_empty()).then_some(self.offset)
    }

    pub fn is_in_frame(&self) -> bool {
        self.frame_offset().is_some()
    }
}

/// Addresses for D0 count nibbles and fit in the A field. Pointers count bytes
/// and are computed with all 32 bits, because not all hold real addresses.
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Nibbles,
    Bytes,
}

/// What to do after every doubling, to multiply by a number other than 0: '+' and '-'
/// are for adding or subtracting once, and ' ' is for nothing. Whichever is shorter:
/// only additions, or both.
fn digits(factor: u64) -> Vec<char> {
    let binary = |bit: u32| if factor >> bit & 1 == 1 { '+' } else { ' ' };
    let binary: Vec<_> = (0..factor.ilog2()).rev().map(binary).collect();
    let mut signed = Vec::new();
    let mut rest = u128::from(factor);
    while rest > 1 {
        // Subtracting at the lowest of several ones replaces all but one of them.
        let (digit, next) = match rest & 3 {
            1 => ('+', rest - 1),
            3 => ('-', rest + 1),
            _ => (' ', rest),
        };
        signed.push(digit);
        rest = next >> 1;
    }
    signed.reverse();
    if steps(&signed) < steps(&binary) {
        signed
    } else {
        binary
    }
}

/// How many instructions `digits` stand for.
fn steps(digits: &[char]) -> usize {
    let mut steps = 0;
    for run in digits.split_inclusive(|digit| *digit != ' ') {
        let adds = run.last().is_some_and(|digit| *digit != ' ');
        steps += run.len() / 4 + run.len() % 4 + usize::from(adds);
    }
    steps
}

/// Whether to multiply by a constant with `times`.
pub fn is_simple_factor(factor: u64) -> bool {
    const LIMIT: usize = 10;
    factor == 0 || steps(&digits(factor)) <= LIMIT
}

impl Emitter {
    /// `A = C * factor`, on the field `field`.
    pub fn times(&mut self, factor: u64, field: &str) {
        if factor == 0 {
            self.op("A=0 W");
            return;
        }
        self.op(format_args!("A=C {field}"));
        let mut shift = 0;
        for digit in digits(factor) {
            shift += 1;
            if digit != ' ' {
                self.shift_left_by(shift, field);
                self.op(format_args!("A=A{digit}C {field}"));
                shift = 0;
            }
        }
        self.shift_left_by(shift, field);
    }

    /// Shifts A left by a constant.
    pub fn shift_left_by(&mut self, count: u32, field: &str) {
        (0..count / 4).for_each(|_| self.op(format_args!("ASL {field}")));
        (0..count % 4).for_each(|_| self.op(format_args!("A=A+A {field}")));
    }

    fn load_index(&mut self, reg: Reg, slot: i64, raw: bool) {
        if raw {
            self.load_raw(reg, slot, 4);
        } else {
            self.load(reg, slot, 4);
        }
    }

    /// Adds a constant to a pointer in A, destroying C.
    fn add(&mut self, value: i64) {
        let sign = if value < 0 { '-' } else { '+' };
        let (times, operand) = match value.unsigned_abs() {
            small @ ..=2 => (small, '1'),
            value => {
                self.const_c(value);
                (1, 'C')
            }
        };
        for _ in 0..times {
            self.compute(&format!("A=A{sign}{operand}"), 4);
        }
    }

    /// Loads the address of a place's base into a register, keeping the other
    /// one. Returns how much of the offset, in nibbles, is left to add.
    fn base_address(&mut self, reg: Reg, place: &Slot, unit: Unit) -> i64 {
        match &place.base {
            Base::Frame => {
                self.expose(place.within);
                if place.offset < crate::emit::VIRTUAL {
                    // Do the addition in D1 if that is shorter.
                    let distance = place.offset - self.cursor();
                    if distance.abs() <= 48 {
                        self.seek(place.offset, Some(reg));
                    }
                }
                let cursor = self.cursor();
                let state = self.state.clone();
                if unit == Unit::Bytes {
                    self.op(format_args!("{reg}=0 W"));
                }
                self.op(format_args!("{reg}D1EX"));
                self.op(format_args!("D1={reg}"));
                if unit == Unit::Bytes {
                    self.op(format_args!("{reg}SRB"));
                }
                self.keep_other(reg, state);
                if unit == Unit::Bytes {
                    self.assume_clean(reg, 3);
                }
                place.offset - cursor
            }
            Base::Pointer(slot) => {
                if unit == Unit::Nibbles {
                    self.load_address(reg, *slot);
                    self.op(format_args!("{reg}={reg}+{reg} A"));
                } else {
                    let raw = !self.clean;
                    self.load_index(reg, *slot, raw);
                }
                place.offset
            }
            Base::Symbol(symbol) => {
                let known = place.offset.max(0);
                if unit == Unit::Nibbles {
                    // Only LC can load a symbol, so C it is.
                    assert!(reg == Reg::C, "symbols are loaded into C");
                    self.op(format_args!("LC(5) {symbol}+{known}"));
                } else {
                    self.symbol_c(symbol, known as u64 / 2);
                }
                place.offset - known
            }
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
        let rest;
        if place.indices.is_empty() {
            if let Base::Symbol(_) = place.base {
                rest = self.base_address(Reg::C, place, unit);
                self.op("A=C W");
                self.assume_clean(Reg::A, if unit == Unit::Bytes { 3 } else { 8 });
            } else {
                rest = self.base_address(Reg::A, place, unit);
            }
        } else {
            for (i, &(slot, stride)) in place.indices.iter().enumerate() {
                if i > 0 {
                    self.ops(&["C=A W", "D=C W"]);
                }
                let factor = stride * scale;
                let raw = unit == Unit::Nibbles || !self.clean;
                if factor.is_power_of_two() {
                    self.load_index(Reg::A, slot, raw);
                    self.shift_left_by(factor.ilog2(), field);
                } else {
                    self.load_index(Reg::C, slot, raw);
                    self.times(factor, field);
                }
                if i > 0 {
                    self.op("C=D W");
                    self.op(format_args!("A=A+C {field}"));
                }
            }
            rest = self.base_address(Reg::C, place, unit);
            match unit {
                Unit::Nibbles => self.op("A=A+C A"),
                Unit::Bytes => self.compute("A=A+C", 4),
            }
        }
        rest * scale as i64 / 2
    }

    /// Sets A to the byte address of `place`, destroying C and D.
    pub fn address(&mut self, place: &Slot) {
        let rest = self.partial_address(place, Unit::Bytes);
        self.add(rest);
    }

    /// Sets R0 to the nibble address of `place`, destroying A, C and D.
    pub fn address_to_r0(&mut self, place: &Slot) {
        let rest = self.partial_address(place, Unit::Nibbles);
        self.add(rest);
        self.op("R0=A");
    }

    /// Fills `place` with the pattern in A, from its lowest byte on. Its size is
    /// `bytes`.
    pub fn fill_place(&mut self, place: &Slot, pattern: u64, bytes: u64) {
        self.point(place);
        self.const_c(bytes);
        self.op("B=C A");
        self.const_c(pattern);
        self.op("A=C W");
        self.call_shared("fill_words", |out| {
            out.each_chunk(|out, field, nibbles| {
                out.op(format_args!("DAT0=A {field}"));
                out.op(format_args!("D0=D0+ {nibbles}"));
            });
        });
    }

    /// Whether `point_with` can handle a place.
    fn is_simple(place: &Slot) -> bool {
        place.indices.is_empty() && place.base != Base::Frame
    }

    /// Whether D0 already points at `place`, or close to it.
    fn is_near(&self, place: &Slot) -> bool {
        match (&place.base, self.state.d0) {
            (Base::Pointer(slot), Some((at, offset))) if place.indices.is_empty() => {
                *slot == at && (place.offset - offset).abs() <= NEAR
            }
            _ => false,
        }
    }

    /// Points D0 at a simple `place`. Of A and C, only `reg` may change.
    fn point_with(&mut self, reg: Reg, place: &Slot) {
        if self.is_near(place) {
            let (_, offset) = self.state.d0.expect("D0 is near");
            self.move_ptr(Ptr::D0, place.offset - offset, None);
            return;
        }
        match &place.base {
            Base::Pointer(slot) => {
                self.base_address(reg, place, Unit::Nibbles);
                self.op(format_args!("D0={reg}"));
                self.state.d0 = Some((*slot, 0));
                self.move_ptr(Ptr::D0, place.offset, Some(reg));
            }
            Base::Symbol(symbol) => {
                let known = place.offset.max(0);
                self.op(format_args!("D0=(5) {symbol}+{known}"));
                self.move_ptr(Ptr::D0, place.offset - known, Some(reg));
            }
            Base::Frame => unreachable!("not a simple place"),
        }
    }

    /// Points D0 at `place`, destroying A, C and D.
    pub fn point(&mut self, place: &Slot) {
        if Self::is_simple(place) {
            self.point_with(Reg::A, place);
            return;
        }
        let rest = self.partial_address(place, Unit::Nibbles);
        self.op("D0=A");
        self.move_ptr(Ptr::D0, rest, Some(Reg::C));
    }

    /// Loads 1 to 8 bytes, zero-extended. If that is into C, A is kept.
    pub fn load_place(&mut self, reg: Reg, place: &Slot, bytes: u64) {
        self.load_any(reg, place, bytes, true);
    }

    /// The same, but what is above these bytes may be garbage.
    pub fn load_place_raw(&mut self, reg: Reg, place: &Slot, bytes: u64) {
        self.load_any(reg, place, bytes, false);
    }

    fn load_any(&mut self, reg: Reg, place: &Slot, bytes: u64, clean: bool) {
        if let Some(offset) = place.frame_offset() {
            if clean {
                self.load(reg, offset, bytes);
            } else {
                self.load_raw(reg, offset, bytes);
            }
        } else if Self::is_simple(place) {
            self.point_with(reg, place);
            self.fetch(reg, "DAT0", bytes, clean);
        } else {
            if reg == Reg::C {
                self.op("R1=A");
            }
            self.point(place);
            self.fetch(reg, "DAT0", bytes, clean);
            if reg == Reg::C {
                self.op("A=R1");
            }
        }
    }

    /// Whether loading this place into A keeps C.
    pub fn loading_keeps_c(place: &Slot) -> bool {
        place.is_in_frame() || Self::is_simple(place)
    }

    /// Stores 1 to 8 bytes, keeping A and C, but not B.
    pub fn store_place(&mut self, reg: Reg, place: &Slot, bytes: u64) {
        if place.is_in_frame() {
            self.put(reg, place, bytes);
            return;
        }
        let kept = self.state.clone();
        self.ops(&["R1=A", "B=C W"]);
        self.point(place);
        self.ops(&["A=R1", "C=B W"]);
        self.keep_values(kept);
        self.write(reg, bytes);
    }

    /// Stores 1 to 8 bytes, keeping only that register.
    pub fn put(&mut self, reg: Reg, place: &Slot, bytes: u64) {
        if let Some(offset) = place.frame_offset() {
            self.store(reg, offset, bytes);
            return;
        }
        let kept = self.state.clone();
        if Self::is_simple(place) {
            self.point_with(reg.other(), place);
        } else {
            self.op(format_args!("R1={reg}"));
            self.point(place);
            self.op(format_args!("{reg}=R1"));
            self.keep_value(reg, kept);
        }
        self.write(reg, bytes);
    }

    fn write(&mut self, reg: Reg, bytes: u64) {
        self.op(format_args!("DAT0={reg} {}", size(bytes)));
    }

    /// Loads the length or vtable of an unsized place into C, keeping A.
    pub fn load_meta(&mut self, meta: Meta) {
        self.load(Reg::C, meta.slot, 4);
        if meta.minus != 0 {
            self.op("R1=A");
            self.op("A=C W");
            self.add(-(meta.minus as i64));
            self.op("C=A W");
            self.op("A=R1");
        }
    }

    /// Loads a 32-bit entry of the vtable that `pointer` points to into C.
    pub fn load_entry(&mut self, pointer: &Slot, entry: u64) {
        self.load_place(Reg::C, pointer, 4);
        self.ops(&["C=C+C A", "D0=C"]);
        self.move_ptr(Ptr::D0, 8 * entry as i64, Some(Reg::C));
        self.fetch(Reg::C, "DAT0", 4, true);
    }

    /// Copies between places that do not overlap, or are the same.
    pub fn copy_place(&mut self, from: &Slot, to: &Slot, bytes: u64) {
        let same = from.is_in_frame() && from.frame_offset() == to.frame_offset();
        if bytes == 0 || same {
            return;
        }
        if bytes <= 8 {
            if let (Some(from), Some(to)) = (from.frame_offset(), to.frame_offset())
                && self.held(from, bytes).is_none()
                && self.store_halves(from, to, bytes)
            {
                return;
            }
            let held = from.frame_offset().and_then(|at| self.held(at, bytes));
            let reg = held.unwrap_or(Reg::A);
            self.load_any(reg, from, bytes, self.clean);
            self.put(reg, to, bytes);
            return;
        }
        if bytes > UNROLLED_COPY || !(from.is_in_frame() || to.is_in_frame()) {
            self.address_to_r0(to);
            self.point(from);
            self.const_c(bytes);
            self.op("B=C A");
            self.copy_forward();
            return;
        }
        if let (Some(from), Some(to)) = (from.frame_offset(), to.frame_offset()) {
            let copy = |at: u64| {
                let offset = 2 * at as i64;
                (from + offset, to + offset, (bytes - at).min(8))
            };
            self.copy_slots((0..bytes).step_by(8).map(copy).collect());
            return;
        }
        if !from.is_in_frame() {
            self.point(from);
        } else if !to.is_in_frame() {
            self.point(to);
        }
        // Two registers at a time, for fewer moves between the places.
        let mut at_d0 = 0;
        let starts: Vec<u64> = (0..bytes).step_by(8).collect();
        for pair in starts.chunks(2) {
            let mut regs = vec![];
            for &at in pair {
                let size = (bytes - at).min(8);
                let slot = from.frame_offset().map(|offset| offset + 2 * at as i64);
                let held = slot.and_then(|slot| self.held(slot, size));
                let reg = match (held, regs.first()) {
                    (Some(reg), None) => reg,
                    (_, Some(&(_, _, first))) => Reg::other(first),
                    (None, None) => Reg::A,
                };
                if let Some(slot) = slot {
                    if self.clean {
                        self.load(reg, slot, size);
                    } else {
                        self.load_raw(reg, slot, size);
                    }
                } else {
                    // Moving D0 may need C, but at most 16 nibbles do not.
                    self.move_ptr(Ptr::D0, 2 * at as i64 - at_d0, None);
                    at_d0 = 2 * at as i64;
                    self.fetch(reg, "DAT0", size, self.clean);
                }
                regs.push((at, size, reg));
            }
            for (at, size, reg) in regs {
                if let Some(slot) = to.frame_offset() {
                    self.store(reg, slot + 2 * at as i64, size);
                } else {
                    self.move_ptr(Ptr::D0, 2 * at as i64 - at_d0, None);
                    at_d0 = 2 * at as i64;
                    self.write(reg, size);
                }
            }
        }
    }

    /// Copies B bytes from D0 to R0, both nibble addresses, from low addresses
    /// to high ones.
    pub fn copy_forward(&mut self) {
        self.call_shared("copy_forward", Self::copy_forward_inline);
    }

    fn copy_forward_inline(&mut self) {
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
        self.call_shared("swap", Self::swap_inline);
    }

    fn swap_inline(&mut self) {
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
        self.call_shared("copy_overlapping", Self::copy_overlapping_inline);
    }

    fn copy_overlapping_inline(&mut self) {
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
        self.copy_forward_inline();
        self.label(&end);
    }

    /// Sets B bytes at D0 to the low byte of A.
    pub fn fill(&mut self) {
        self.call_shared("fill", Self::fill_inline);
    }

    fn fill_inline(&mut self) {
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
        self.call_shared("compare", Self::compare_inline);
    }

    fn compare_inline(&mut self) {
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
