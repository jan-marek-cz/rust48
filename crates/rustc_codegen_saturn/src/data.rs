//! Constants and statics, which become data objects next to the code.

use std::collections::BTreeMap;
use std::fmt::Write;

use rustc_abi::{HasDataLayout, Size};
use rustc_data_structures::fx::FxHashMap;
use rustc_hir::def_id::DefId;
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags;
use rustc_middle::mir::interpret::{AllocId, Allocation, GlobalAlloc, read_target_uint};
use rustc_middle::ty::{Instance, TyCtxt};

/// Runs of zeros longer than this many bytes are written as `BSS`.
const LONG_ZEROS: usize = 16;

/// What a constant pointer holds.
pub enum Address {
    /// A plain number, for pointers to nothing.
    Number(u64),
    /// A symbol, and an offset in bytes.
    Symbol(String, u64),
}

/// The anonymous constants of one codegen unit.
pub struct Data<'tcx> {
    tcx: TyCtxt<'tcx>,
    names: FxHashMap<AllocId, String>,
    /// Named, but not yet written.
    todo: Vec<AllocId>,
    /// Routines that the code calls, by name.
    pub shared: BTreeMap<String, String>,
}

impl<'tcx> Data<'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>) -> Self {
        Data {
            tcx,
            names: FxHashMap::default(),
            todo: vec![],
            shared: BTreeMap::new(),
        }
    }

    /// Where a constant pointer points.
    pub fn address(&mut self, id: AllocId, offset: Size) -> Result<Address, String> {
        let offset = offset.bytes();
        let symbol = match self.tcx.global_alloc(id) {
            GlobalAlloc::Memory(alloc) if alloc.inner().len() == 0 => {
                return Ok(Address::Number(alloc.inner().align.bytes() + offset));
            }
            GlobalAlloc::Memory(_) => {
                let next = self.names.len();
                let name = self.names.entry(id).or_insert_with(|| {
                    self.todo.push(id);
                    format!("_data{next}")
                });
                name.clone()
            }
            GlobalAlloc::Function { instance } => self.tcx.symbol_name(instance).name.to_owned(),
            GlobalAlloc::Static(def_id) => {
                let flags = self.tcx.codegen_fn_attrs(def_id).flags;
                if flags.contains(CodegenFnAttrFlags::THREAD_LOCAL) {
                    return Err("thread locals".into());
                }
                let instance = Instance::mono(self.tcx, def_id);
                self.tcx.symbol_name(instance).name.to_owned()
            }
            // The bytes of a type id are already in the offset.
            GlobalAlloc::TypeId { .. } => return Ok(Address::Number(offset)),
            GlobalAlloc::VTable(ty, traits) => {
                let principal = traits
                    .principal()
                    .map(|p| self.tcx.instantiate_bound_regions_with_erased(p));
                let id = self.tcx.vtable_allocation((ty, principal));
                return self.address(id, Size::from_bytes(offset));
            }
        };
        // The address space has 2^19 bytes; only wrapping arithmetic on a
        // constant pointer gets further.
        if offset >> 19 != 0 {
            return Err("a constant pointer far out of bounds".into());
        }
        Ok(Address::Symbol(symbol, offset))
    }

    /// The body of a static.
    pub fn static_item(&mut self, def_id: DefId) -> Result<String, String> {
        let alloc = self.tcx.eval_static_initializer(def_id);
        let alloc = alloc.map_err(|_| "an erroneous static")?;
        self.object(alloc.inner())
    }

    /// Writes the constants that code and statics referred to, and those that
    /// these refer to in turn.
    pub fn finish(mut self, asm: &mut String) {
        for (name, body) in &self.shared {
            write!(asm, ".shared {name}\n.foldable\n{body}").unwrap();
        }
        while let Some(id) = self.todo.pop() {
            let alloc = self.tcx.global_alloc(id).unwrap_memory();
            writeln!(asm, ".local {}", self.names[&id]).unwrap();
            match self.object(alloc.inner()) {
                Ok(body) => {
                    if alloc.inner().mutability.is_not() {
                        asm.push_str(".foldable\n");
                    }
                    asm.push_str(&body);
                }
                Err(what) => writeln!(asm, ".unsupported {what}").unwrap(),
            }
        }
    }

    fn object(&mut self, alloc: &Allocation) -> Result<String, String> {
        let bytes = alloc.inspect_with_uninit_and_ptr_outside_interpreter(0..alloc.len());
        let mut text = format!(".align {}\n", alloc.align.bytes());
        let mut done = 0;
        for &(at, provenance) in alloc.provenance().ptrs().iter() {
            let at = at.bytes_usize();
            write_bytes(&mut text, &bytes[done..at]);
            done = at + self.tcx.data_layout().pointer_size().bytes_usize();
            let endian = self.tcx.data_layout().endian;
            let offset = read_target_uint(endian, &bytes[at..done]).unwrap() as u64;
            match self.address(provenance.alloc_id(), Size::from_bytes(offset))? {
                Address::Number(n) => write_bytes(&mut text, &(n as u32).to_le_bytes()),
                Address::Symbol(symbol, offset) => {
                    writeln!(text, " .pointer {symbol}+{offset}").unwrap();
                }
            }
        }
        write_bytes(&mut text, &bytes[done..]);
        Ok(text)
    }
}

fn write_bytes(text: &mut String, bytes: &[u8]) {
    for run in bytes.chunk_by(|a, b| (*a == 0) == (*b == 0)) {
        if run[0] == 0 && run.len() > LONG_ZEROS {
            writeln!(text, " BSS {}", 2 * run.len()).unwrap();
            continue;
        }
        for line in run.chunks(32) {
            text.push_str(" NIBHEX ");
            for byte in line {
                write!(text, "{:X}{:X}", byte & 0xF, byte >> 4).unwrap();
            }
            text.push('\n');
        }
    }
}
