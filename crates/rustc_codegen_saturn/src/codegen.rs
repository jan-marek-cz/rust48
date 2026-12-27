//! Drives code generation: one assembly file per codegen unit.

use std::fmt::Write;
use std::fs;

use crate::data::Data;
use crate::function;
use crate::optimize::Optimizer;
use rustc_attr_ir::Linkage;
use rustc_codegen_ssa::{CompiledModule, CompiledModules, ModuleKind};
use rustc_middle::mono::MonoItem;
use rustc_middle::ty::TyCtxt;
use rustc_middle::ty::print::with_no_trimmed_paths;
use rustc_session::config::{OutFileName, OutputFilenames};
use rustc_session::output::OutputType;

pub fn codegen_crate(tcx: TyCtxt<'_>) -> CompiledModules {
    // Names go into comments and `.unsupported` reasons. rustc insists that
    // trimmed ones are only for diagnostics.
    with_no_trimmed_paths!(codegen_units(tcx))
}

fn codegen_units(tcx: TyCtxt<'_>) -> CompiledModules {
    let outputs = tcx.output_filenames(());
    let units = tcx.collect_and_partition_mono_items(()).codegen_units;
    let linking = tcx.sess.opts.output_types.should_link();
    let mut combined = String::new();
    let items = units.iter().flat_map(|unit| unit.items().keys());
    let functions = items.filter_map(|item| match item {
        MonoItem::Fn(instance) => Some(*instance),
        _ => None,
    });
    let mut optimizer = Optimizer::new(tcx, functions.collect());
    let modules = units
        .iter()
        .map(|unit| {
            let mut asm = String::from(".unit\n");
            let mut data = Data::new(tcx);
            for (item, info) in unit.items_in_deterministic_order(tcx) {
                let symbol = item.symbol_name(tcx).name;
                let result = match item {
                    MonoItem::Fn(instance) => {
                        let body = optimizer.body(instance);
                        function::lower(tcx, instance, body, &mut data)
                    }
                    MonoItem::Static(def_id) => data.static_item(def_id),
                    MonoItem::GlobalAsm(_) => Err("global_asm!".to_owned()),
                };
                writeln!(asm, "* {item}").unwrap();
                // Functions like `#[inline]` ones repeat in every unit that uses
                // them. Because the optimizer inlines others, more units may.
                let repeats = info.linkage == Linkage::Internal;
                let is_function = matches!(item, MonoItem::Fn(_));
                let scope = if repeats && is_function {
                    ".shared"
                } else {
                    ".global"
                };
                writeln!(asm, "{scope} {symbol}").unwrap();
                if let MonoItem::Fn(_) = item {
                    // Rust does not promise that functions have different
                    // addresses. It does for statics.
                    asm.push_str(".foldable\n");
                }
                match result {
                    Ok(body) => asm.push_str(&body),
                    // Not an error yet: `core` is full of code no program
                    // reaches. The linker rejects it only if it is referenced.
                    Err(what) => writeln!(asm, ".unsupported {what}").unwrap(),
                }
            }
            data.finish(&mut asm);
            combined.push_str(&asm);
            let name = unit.name().to_string();
            let path = outputs.temp_path_for_cgu(OutputType::Object, &name);
            // Linking deletes these files, so only write them if it happens.
            if linking && let Err(e) = fs::write(&path, asm) {
                tcx.dcx()
                    .fatal(format!("cannot write {}: {e}", path.display()));
            }
            CompiledModule {
                name,
                kind: ModuleKind::Regular,
                object: linking.then_some(path),
                global_asm_object: None,
                dwarf_object: None,
                bytecode: None,
                assembly: None,
                llvm_ir: None,
            }
        })
        .collect();
    write_requested_outputs(tcx, outputs, &combined);
    CompiledModules {
        modules,
        allocator_module: None,
    }
}

/// Implements `--emit=obj` and `--emit=asm`, which are the same text here.
/// This cannot wait for `link`: rustc skips it when there is nothing to link.
fn write_requested_outputs(tcx: TyCtxt<'_>, outputs: &OutputFilenames, asm: &str) {
    for kind in [OutputType::Object, OutputType::Assembly] {
        if !tcx.sess.opts.output_types.contains_key(&kind) {
            continue;
        }
        match outputs.path(kind) {
            OutFileName::Real(path) => {
                if let Err(e) = fs::write(&path, asm) {
                    tcx.dcx()
                        .fatal(format!("cannot write {}: {e}", path.display()));
                }
            }
            OutFileName::Stdout => print!("{asm}"),
        }
    }
}
