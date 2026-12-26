//! One function per operation and type; `operations!` also lists them for the
//! test. See milestone1.rs for how fixtures are used.

macro_rules! operations {
    ($($ty:ident)*) => {$(
        pub mod $ty {
            operations!(@fns $ty
                add(a, b) = a + b;
                sub(a, b) = a - b;
                neg(a, _b) = (!a) + 1;
                bits(a, b) = (a & b) ^ (a | !b);
                multiply(a, b) = a.wrapping_mul(b);
                divide(a, b) = a / b;
                remainder(a, b) = a % b;
                divide_small(a, b) = a / (b >> (<$ty>::BITS - 4)) ^ a % 16 ^ a / 4;
                count_bits(a, _b) = (a.count_ones() | a.leading_zeros() << 7
                    | a.trailing_zeros() << 14) as $ty;
                leading(a, b) = (a >> (b & (<$ty>::BITS as $ty - 1))).leading_zeros() as $ty;
                trailing(a, b) = (a << (b & (<$ty>::BITS as $ty - 1))).trailing_zeros() as $ty;
                three_way(a, b) = a.cmp(&b) as i8 as $ty;
                shl(a, b) = a << (b & (<$ty>::BITS as $ty - 1));
                shr(a, b) = a >> (b & (<$ty>::BITS as $ty - 1));
                compare(a, b) = (a == b) as $ty
                    | ((a != b) as $ty) << 1
                    | ((a < b) as $ty) << 2
                    | ((a <= b) as $ty) << 3
                    | ((a > b) as $ty) << 4
                    | ((a >= b) as $ty) << 5;
                through_i8(a, _b) = a as i8 as $ty;
                through_u16(a, _b) = a as u16 as $ty;
                through_i32(a, _b) = a as i32 as $ty;
                through_i64(a, _b) = a as i64 as $ty;
                not_bool(a, b) = !(a < b) as $ty;
                choose(a, b) = match a { 0 => b, 1 => 77, 100 => a, _ => 3 };
            );
        }
    )*};
    (@fns $ty:ident $($name:ident($a:ident, $b:ident) = $body:expr;)*) => {
        $(
            #[unsafe(export_name = concat!(stringify!($name), "_", stringify!($ty)))]
            pub fn $name($a: $ty, $b: $ty) -> $ty {
                $body
            }
        )*
        #[allow(dead_code)]
        pub const ALL: &[(&str, fn($ty, $ty) -> $ty)] =
            &[$((concat!(stringify!($name), "_", stringify!($ty)), $name)),*];
    };
}

operations!(u8 i8 u16 i16 u32 i32 u64 i64);

/// What does not support 64 bits yet.
pub mod narrow {
    macro_rules! narrow {
        ($($ty:ident)*) => {$(
            pub mod $ty {
                operations!(@fns $ty
                    checked_multiply(a, b) = a * b;
                    checked_multiply_small(a, b) = (a >> 3) * (b >> (<$ty>::BITS - 5));
                );
            }
        )*};
    }
    narrow!(u8 i8 u16 i16 u32 i32);
}

/// Its frame is too large to be crossed in single steps.
#[unsafe(no_mangle)]
pub fn large_frame(a: u32, b: u32) -> u32 {
    let v0 = a ^ b;
    let (v1, v2, v3, v4) = (v0 & 0xFFFF, v0 >> 3, a & 0xFF, b & 0xFF);
    let (v5, v6, v7, v8) = (v1 ^ v2, v3 ^ v4, v1 | v4, v2 & v3);
    let (v9, v10, v11, v12) = (v5 ^ v8, v6 | v7, v5 & v7, v6 ^ v8);
    let (v13, v14, v15, v16) = (v9 ^ v12, v10 ^ v11, v9 | v11, v10 & v12);
    (v13 ^ v14) | (v15 ^ v16) | (v1 & v16) ^ a
}
