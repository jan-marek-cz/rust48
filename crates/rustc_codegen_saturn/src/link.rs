//! Links programs into files for the HP 48. There is no separate linker.

use std::fs;

use rustc_codegen_ssa::{CompiledModules, CrateInfo};
use rustc_session::Session;
use rustc_session::config::OutputFilenames;
use rustc_session::output::out_filename;
use rustc_structures::CrateType;
use saturn_asm::hp48::{self, Memory};

pub fn executable(
    sess: &Session,
    modules: &CompiledModules,
    crate_info: &CrateInfo,
    outputs: &OutputFilenames,
) -> Result<(), String> {
    let mut texts = Vec::new();
    for path in modules.modules.iter().filter_map(|m| m.object.as_ref()) {
        texts.push(read(path)?);
    }
    let mut libs = Vec::new();
    for krate in &crate_info.used_crates {
        // Crates that only have metadata cannot be used at run time.
        if let Some(path) = &crate_info.used_crate_source[krate].rlib {
            libs.push(read(path)?);
        }
    }
    let mut sources = Vec::new();
    for text in &texts {
        sources.push(str::from_utf8(text).map_err(|e| e.to_string())?);
    }
    for lib in &libs {
        sources.extend(saturn_asm::objects(lib)?);
    }

    let object = hp48::object(&sources, memory(sess)?).map_err(|e| format!("linking: {e}"))?;
    let path = out_filename(
        sess,
        CrateType::Executable,
        outputs,
        crate_info.local_crate_name,
    );
    let path = path.as_path();
    fs::write(path, hp48::file(&object))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// The linker arguments `--stack=BYTES` and `--output=BYTES`.
fn memory(sess: &Session) -> Result<Memory, String> {
    let mut memory = Memory::default();
    for arg in &sess.opts.cg.link_args {
        let size = |text: &str| {
            let error = |e| format!("linker argument `{arg}`: {e}");
            text.parse().map_err(error)
        };
        if let Some(text) = arg.strip_prefix("--stack=") {
            memory.stack = size(text)?;
        } else if let Some(text) = arg.strip_prefix("--output=") {
            memory.output = size(text)?;
        } else {
            return Err(format!("unknown linker argument `{arg}`"));
        }
    }
    Ok(memory)
}

fn read(path: &std::path::Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}
