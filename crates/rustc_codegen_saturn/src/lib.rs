//! rustc codegen backend for the HP Saturn CPU.
//!
//! "Object files" are Saturn assembly text; `saturn-asm` assembles and links.
#![feature(rustc_private)]

extern crate rustc_abi;
extern crate rustc_attr_ir;
extern crate rustc_codegen_ssa;
extern crate rustc_data_structures;
extern crate rustc_hir;
extern crate rustc_index;
extern crate rustc_interface;
extern crate rustc_metadata;
extern crate rustc_middle;
extern crate rustc_mir_dataflow;
extern crate rustc_session;
extern crate rustc_span;
extern crate rustc_structures;
// Links against the compiler's own copy of the rustc crates.
extern crate rustc_driver as _;

mod abi;
mod codegen;
mod data;
mod emit;
mod frame;
mod function;
mod intrinsic;
mod link;
mod optimize;
mod place;

use std::any::Any;

use rustc_codegen_ssa::back::archive::ArArchiveBuilderBuilder;
use rustc_codegen_ssa::back::link::link_binary;
use rustc_codegen_ssa::traits::CodegenBackend;
use rustc_codegen_ssa::{CompiledModules, CrateInfo, TargetConfig};
use rustc_metadata::EncodedMetadata;
use rustc_middle::dep_graph::IncrCompSession;
use rustc_middle::ty::TyCtxt;
use rustc_middle::util::Providers;
use rustc_session::config::OutputFilenames;
use rustc_session::{CodegenBackendInit, EarlySession, Session};
use rustc_structures::CrateType;

struct SaturnBackend;

impl CodegenBackend for SaturnBackend {
    fn name(&self) -> &'static str {
        "saturn"
    }

    fn init(&mut self, sess: &EarlySession) -> (CodegenBackendInit, TargetConfig) {
        if sess.target.arch.desc() != "saturn" {
            sess.dcx()
                .fatal("rustc_codegen_saturn only supports the `saturn` architecture");
        }
        let config = TargetConfig {
            rust_target_features: Default::default(),
            has_reliable_f16: false,
            has_reliable_f16_math: false,
            has_reliable_f16b: false,
            has_reliable_f128: false,
            has_reliable_f128_math: false,
        };
        (CodegenBackendInit::default(), config)
    }

    fn provide(&self, providers: &mut Providers) {
        abi::provide(providers);
    }

    fn supported_crate_types(&self, _sess: &Session) -> Vec<CrateType> {
        vec![CrateType::Rlib, CrateType::Executable]
    }

    fn target_cpu(&self, sess: &Session) -> String {
        sess.target.cpu.to_string()
    }

    fn codegen_crate(&self, tcx: TyCtxt<'_>) -> Box<dyn Any> {
        Box::new(codegen::codegen_crate(tcx))
    }

    // Code generation is synchronous, so the later stages just pass it along.
    fn join_codegen(
        &self,
        ongoing: Box<dyn Any>,
        _sess: &Session,
        _incr: Option<&mut IncrCompSession>,
    ) -> Box<dyn Any> {
        ongoing
    }

    fn perform_lto(
        &self,
        modules: Box<dyn Any>,
        _sess: &Session,
        _incr: Option<&mut IncrCompSession>,
        _crate_info: &CrateInfo,
    ) -> CompiledModules {
        *modules
            .downcast()
            .expect("codegen_crate returns CompiledModules")
    }

    fn link(
        &self,
        sess: &Session,
        modules: CompiledModules,
        mut crate_info: CrateInfo,
        metadata: EncodedMetadata,
        outputs: &OutputFilenames,
    ) {
        let types = &mut crate_info.crate_types;
        if let Some(index) = types.iter().position(|t| *t == CrateType::Executable) {
            types.remove(index);
            if let Err(e) = link::executable(sess, &modules, &crate_info, outputs) {
                sess.dcx().fatal(e);
            }
        }
        // This also removes the temporary files.
        let builder = &ArArchiveBuilderBuilder;
        link_binary(
            sess,
            builder,
            modules,
            crate_info,
            metadata,
            outputs,
            self.name(),
        );
    }
}

#[unsafe(no_mangle)]
pub fn __rustc_codegen_backend() -> Box<dyn CodegenBackend> {
    Box::new(SaturnBackend)
}
