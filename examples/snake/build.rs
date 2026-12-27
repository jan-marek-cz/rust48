//! The picture and the snake need more than the usual 4096 bytes.
fn main() {
    println!("cargo::rustc-link-arg-bins=--stack=6144");
}
