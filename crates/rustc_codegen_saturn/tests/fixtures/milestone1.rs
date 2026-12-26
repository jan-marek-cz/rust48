//! Compiled for Saturn and run in the simulator, and also compiled into the
//! test itself, so that both results can be compared.

#[unsafe(no_mangle)]
pub fn add(a: u32, b: u32) -> u32 {
    a + b
}

#[unsafe(no_mangle)]
pub fn sum_to(n: u32) -> u32 {
    let mut i = 0;
    let mut sum = 0;
    while i < n {
        i += 1;
        sum += i;
    }
    sum
}
