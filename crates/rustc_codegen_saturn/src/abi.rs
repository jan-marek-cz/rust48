//! Calling convention queries.
//!
//! rustc has no C ABI for `saturn` and panics when asked for one. The HP 48 has
//! no platform C ABI either, so every non-Rust ABI uses the Rust convention.

use rustc_abi::ExternAbi;
use rustc_interface::DEFAULT_QUERY_PROVIDERS;
use rustc_middle::ty;
use rustc_middle::util::Providers;

pub fn provide(providers: &mut Providers) {
    providers.queries.fn_abi_of_fn_ptr = |tcx, key| {
        let ty::PseudoCanonicalInput {
            typing_env,
            value: (sig, extra),
        } = key;
        let sig = sig.map_bound(|mut sig| {
            if !sig.abi().is_rustic_abi() {
                sig.fn_sig_kind = sig.fn_sig_kind.set_abi(ExternAbi::Rust);
            }
            sig
        });
        let key = typing_env.as_query_input((sig, extra));
        (DEFAULT_QUERY_PROVIDERS.queries.fn_abi_of_fn_ptr)(tcx, key)
    };
    providers.queries.fn_abi_of_instance_no_deduced_attrs = |tcx, key| {
        let ty::PseudoCanonicalInput {
            typing_env,
            value: (instance, extra),
        } = key;
        if let ty::InstanceKind::Item(_) = instance.def {
            let ty = instance.ty(tcx, typing_env);
            if ty.is_fn() && !ty.fn_sig(tcx).abi().is_rustic_abi() {
                return tcx.fn_abi_of_fn_ptr(typing_env.as_query_input((ty.fn_sig(tcx), extra)));
            }
        }
        (DEFAULT_QUERY_PROVIDERS
            .queries
            .fn_abi_of_instance_no_deduced_attrs)(tcx, key)
    };
}
