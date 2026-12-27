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
* The same for panics inside `core`.
.global __ferrosat_panic_in_core
 P= 0
 AD1EX
 LC(5) #FFFF8
 A=A&C A
 D1=A
 .jump __hp48_panicked_in_core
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
 BSS 8
*
* The same for programs that use the calculator's stack. The loader sets the first
* two.
.global __hp48_stack
 .align 4
 BSS 8
 BSS 8
 BSS 8
 BSS 8
 BSS 8
*
* The functions below are for `hp48-rt`. At a call D1 points at the return address,
* the result goes above that, and the arguments are below. Names in braces are
* ROM addresses, see `hp48.rs`. ROM has pointers to its variables there, because
* these are elsewhere on an HP 48S.
*
* fn __hp48_show(pixels: *const u8) -> u32
* Copies 64 rows of 17 bytes to the text display. Returns 0 if that has not the
* size it should have.
.global __hp48_show
 D1=D1- 8
 C=DAT1 A
 C=C+C A
 D0=C
 D1=D1+ 16
 C=0 W
 DAT1=C 8
 CD1EX
 R0=C
 D1=(5) #{ADISP}
 C=DAT1 A
 D1=C
 C=DAT1 A
 D1=C
* After the prolog and the length: height and width.
 D1=D1+ 10
 A=DAT1 A
 LC(5) #40
 ?A<C A
 GOYES shown
 D1=D1+ 5
 A=DAT1 A
 LC(5) #83
 ?A#C A
 GOYES shown
 D1=D1+ 5
 LC(5) #87
 B=C A
row:
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
 B=B-1 A
 GONC row
 C=R0
 D1=C
 C=0 A
 C=C+1 A
 DAT1=C A
 D1=D1- 8
 RTN
shown:
 C=R0
 D1=C
 D1=D1- 8
 RTN
*
* fn __hp48_key() -> u32
* Takes a key from the system's queue, or returns 0. The queue starts with two
* nibbles, which are the indices of the next key to get and to put. Interrupts
* only change the second one.
.global __hp48_key
 D1=D1+ 8
 C=0 W
 DAT1=C 8
 CD1EX
 R0=C
 D1=(5) #{KEYBUFFER}
 C=DAT1 A
 D1=C
 A=0 A
 A=DAT1 1
 D1=D1+ 1
 C=0 A
 C=DAT1 1
 ?A=C A
 GOYES nokey
 B=A A
 A=A+A A
 CD1EX
 D=C A
 C=C+A A
 C=C+1 A
 D1=C
 A=0 A
 A=DAT1 B
* Now that the key is read, free its place. The index has one nibble, so it wraps.
 C=D A
 C=C-1 A
 D1=C
 C=B A
 C=C+1 P
 DAT1=C 1
 C=R0
 D1=C
 DAT1=A A
nokey:
 C=R0
 D1=C
 D1=D1- 8
 RTN
*
* fn __hp48_sleep()
* Stops the processor until an interrupt, for example because of a key. If one comes
* just before this, that is no problem: while a key is down, there are 16 per second.
* Without a voltage on the rows of the keyboard, nothing could wake the processor.
.global __hp48_sleep
 LC(3) #1FF
 OUT=C
 SHUTDN
 RTN
*
* fn __hp48_sleep_for(time: u32)
* Like `__hp48_sleep`, but at most for this time, from 1 to 7, in 1/16 s. It can also
* take up to 1/16 s less or more. Without interrupts in the meantime, the system cannot
* change the timer or miss that a key was pressed: it finds out at the end.
.global __hp48_sleep_for
 D1=D1- 8
 A=DAT1 A
 D1=D1+ 8
 GOSBVL #{DisableIntr}
 D0=(5) #{TIMERCTRL.1}
 C=DAT0 1
 B=C P
* Bit 1: whether the system uses it, as it does while a key is down.
 C=C+C P
 C=C+C P
 C=C+C P
 GOC shared
* The timer always runs, so the highest bit means nothing here. Bit 2: that it wakes
* the processor.
 LC(1) #7
 B=B&C P
 LC(1) #4
 C=C!B P
 DAT0=C 1
 D0=(5) #{TIMER1}
 DAT0=A 1
 LC(3) #1FF
 OUT=C
 SHUTDN
* Otherwise the timer would also wake the processor when the program is over.
 D0=(5) #{TIMERCTRL.1}
 C=B P
 DAT0=C 1
awake:
 GOSBVL #{AllowIntr}
 RTN
* Never delay what the system waits for, or sleep if that is already here.
shared:
 C=B P
 C=C+C P
 GOC awake
 LC(1) #4
 C=C!B P
 DAT0=C 1
 D0=(5) #{TIMER1}
 C=DAT0 1
 ?C<=A P
 GOYES sooner
 DAT0=A 1
sooner:
 LC(3) #1FF
 OUT=C
 SHUTDN
 GOTO awake
*
* fn __hp48_peek(address: u32) -> u64
* Reads 16 nibbles. This is the address of a nibble, not of a byte: objects can start
* anywhere.
.global __hp48_peek
 D1=D1- 8
 A=DAT1 A
 D1=D1+ 16
 D0=A
 A=DAT0 W
 DAT1=A W
 D1=D1- 8
 RTN
*
* fn __hp48_poke(address: u32, value: u64, count: u32)
* Writes the lowest nibbles of the value, from 1 to 16.
.global __hp48_poke
 D1=D1- 8
 C=DAT1 A
 D0=C
 D1=D1- 16
 A=DAT1 W
 D1=D1- 8
 C=DAT1 A
 D1=D1+ 16
 D1=D1+ 16
 C=C-1 A
 P=C 0
 DAT0=A WP
 P= 0
 RTN
*
* fn __hp48_skip(object: u32) -> u32
* The address after an object. The ROM routine needs three levels of the return stack.
.global __hp48_skip
 C=RSTK
 DAT1=C A
 D1=D1- 8
 A=DAT1 A
 D0=A
 D1=D1+ 8
 GOSBVL #{SKIPOB}
 A=0 W
 AD0EX
 D1=D1+ 8
 DAT1=A 8
 D1=D1- 8
 C=DAT1 A
 RSTK=C
 RTN
*
* fn __hp48_held() -> u64
* A bit for every key that is down, as the system last saw it.
.global __hp48_held
 D1=D1+ 8
 CD1EX
 R0=C
* ROM only has the low four nibbles of the address. The fifth is where RAM is.
 D1=(5) #{KEYSTATE}
 A=DAT1 A
 D1=(5) #{IRAM@}
 C=DAT1 A
 D1=C
 D1=AS
 A=0 W
 A=DAT1 13
 C=R0
 D1=C
 DAT1=A W
 D1=D1- 8
 RTN
*
* fn __hp48_cancelled() -> u32
* How often ON was pressed since the last call.
.global __hp48_cancelled
 D1=D1+ 8
 CD1EX
 R0=C
 D1=(5) #{ATTNFLG}
 C=DAT1 A
 D1=C
 A=0 W
 A=DAT1 A
 C=0 A
 DAT1=C A
 C=R0
 D1=C
 DAT1=A 8
 D1=D1- 8
 RTN
*
* fn __hp48_blend(at: *mut u8, rows: *const u8, count: u32, mask: u32, shift: u32)
* Changes two bytes in each of `count` rows of a picture, but at least in one. The
* rows are 17 bytes long and `at` is in the first one. Every byte in `rows` is
* shifted by 0 to 7 bits. The mask says which of its bits count, or if it is 0,
* that is the ones that are set.
.global __hp48_blend
 CD1EX
 R0=C
 D1=C
 D1=D1- 8
 A=DAT1 A
 A=A+A A
 D0=A
 D1=D1- 16
 C=DAT1 A
 R1=C
 D1=D1- 8
 C=DAT1 A
 D=C A
 D1=D1- 8
 C=DAT1 A
 ST=C
 C=R0
 D1=C
 D1=D1- 16
 C=DAT1 A
 C=C+C A
 D1=C
blend:
 A=0 A
 A=DAT1 B
 D1=D1+ 2
 C=D A
 ?C#0 B
 GOYES masked
 C=A A
masked:
 ?ST=0 0
 GOYES shift2
 A=A+A A
 C=C+C A
shift2:
 ?ST=0 1
 GOYES shift4
 A=A+A A
 A=A+A A
 C=C+C A
 C=C+C A
shift4:
 ?ST=0 2
 GOYES shifted
 ASL A
 CSL A
shifted:
 B=A A
 C=-C-1 A
 A=DAT0 4
 A=A&C A
 A=A!B A
 DAT0=A 4
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 C=R1
 C=C-1 A
 R1=C
 ?C#0 A
 GOYES blend
 C=R0
 D1=C
 RTN
*
* fn __hp48_ticks() -> u64
* The system's clock, 13 nibbles. The ROM routine needs four levels of the return
* stack, so this must not use any.
.global __hp48_ticks
 C=RSTK
 DAT1=C A
 CD1EX
 R0=C
 GOSBVL #{GetTime++}
 A=0 W
 P= 12
 A=C WP
 P= 0
 C=R0
 D1=C
 D1=D1+ 8
 DAT1=A W
 D1=D1- 8
 C=DAT1 A
 RSTK=C
 RTN
