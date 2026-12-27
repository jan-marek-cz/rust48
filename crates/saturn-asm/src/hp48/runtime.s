* What every program contains, next to its Rust code.
.global __hp48_start
 .call main
 .jump __hp48_exit
*
* Ends the program from anywhere.
.global __hp48_exit
 P= 0
 D0=(5) __hp48_state
 C=DAT0 A
 PC=C
*
* Checks that the compiler inserts jump here. D1 is somewhere in the frame, which
* nobody needs any more, but it has to be aligned for a call.
.global __ferrosat_panic
 P= 0
 AD1EX
 LC(5) #FFFF8
 A=A&C A
 D1=A
 .jump __hp48_panicked
*
* `hp48-rt` has the same as a Rust struct. The loader sets the first three, and
* `hp48.rs` the capacity.
.global __hp48_state
 .align 4
 BSS 8
 BSS 8
 BSS 8
 BSS 8
 BSS 8
