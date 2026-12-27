//! The picture and the level need more than the usual 4096 bytes.
fn main() {
    println!("cargo::rustc-link-arg-bins=--stack=8192");
}
