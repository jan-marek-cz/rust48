//! Drives code generation: one assembly file per codegen unit.

use std::fmt::Write;
use std::fs;

use rustc_codegen_ssa::{CompiledModule, CompiledModules, ModuleKind};
use rustc_middle::mono::MonoItem;
use rustc_middle::ty::print::with_no_trimmed_paths;
use rustc_middle::ty::{Instance, TyCtxt};
use rustc_session::config::{OutFileName, OutputFilenames};
use rustc_session::output::OutputType;

pub fn codegen_crate(tcx: TyCtxt<'_>) -> CompiledModules {
    let outputs = tcx.output_filenames(());
    let units = tcx.collect_and_partition_mono_items(()).codegen_units;
    let mut combined = String::new();
    let modules = units
        .iter()
        .map(|unit| {
            let mut asm = String::new();
            for (item, _) in unit.items_in_deterministic_order(tcx) {
                let symbol = item.symbol_name(tcx).name;
                let result = match item {
                    MonoItem::Fn(instance) => codegen_fn(tcx, instance),
                    MonoItem::Static(_) => Err("statics".to_owned()),
                    MonoItem::GlobalAsm(_) => Err("global_asm!".to_owned()),
                };
                with_no_trimmed_paths!(writeln!(asm, "* {item}")).unwrap();
                match result {
                    Ok(body) => write!(asm, ".global {symbol}\n{body}").unwrap(),
                    // Not an error yet: `core` is full of code no program
                    // reaches. The linker rejects it only if it is referenced.
                    Err(what) => writeln!(asm, ".unsupported {symbol} {what}").unwrap(),
                }
            }
            combined.push_str(&asm);
            let name = unit.name().to_string();
            let path = outputs.temp_path_for_cgu(OutputType::Object, &name);
            if let Err(e) = fs::write(&path, asm) {
                tcx.dcx()
                    .fatal(format!("cannot write {}: {e}", path.display()));
            }
            CompiledModule {
                name,
                kind: ModuleKind::Regular,
                object: Some(path),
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

fn codegen_fn<'tcx>(_tcx: TyCtxt<'tcx>, _instance: Instance<'tcx>) -> Result<String, String> {
    Err("function bodies".to_owned())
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
