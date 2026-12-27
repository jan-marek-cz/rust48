fn main() {
    // More than a calculator with 128 KB has, but not so much that addresses overflow.
    println!("cargo::rustc-link-arg-bin=nomem=--stack=130000");
    println!("cargo::rerun-if-changed=build.rs");
}
