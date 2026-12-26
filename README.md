# Ferrosat

Experimental Rust compiler backend for the HP Saturn CPU (HP 48G/G+/GX).

The goal is to compile a `no_std` subset of Rust to machine code that runs on a
real HP 48G+. See [docs/PLAN.md](docs/PLAN.md) for the design and current status.

| Crate | Purpose |
| --- | --- |
| `crates/rustc_codegen_saturn` | rustc backend: MIR to Saturn assembly |
| `crates/saturn-asm` | assembler |
| `crates/saturn-sim` | simulator for tests |
| `crates/hp48-rt` | startup code, HP 48 integration |

`rust-toolchain.toml` pins the nightly and its components, so with rustup:

```sh
cargo test --workspace
```

## License

MIT or Apache-2.0, at your option.
