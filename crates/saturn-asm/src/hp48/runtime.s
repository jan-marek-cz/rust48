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
* fn __hp48_show(pixels: *const u8, skip: u32, count: u32) -> u32
* Copies `count` nibbles to the text display, starting `skip` nibbles after the start of
* both. Returns 0 if the display has not the size it should have.
.global __hp48_show
 D1=D1- 8
 C=DAT1 A
 C=C+C A
 B=C A
 D1=D1- 8
 C=DAT1 A
 R1=C
 A=C A
 A=A+B A
 D0=A
 D1=D1- 8
 C=DAT1 A
 B=C A
 D1=D1+ 16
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
 GOYES wrong
 D1=D1+ 5
 A=DAT1 A
 LC(5) #83
 ?A#C A
 GOYES wrong
 D1=D1+ 5
 CD1EX
 A=R1
 C=C+A A
 D1=C
 GOTO copy
wrong:
 C=R0
 D1=C
 D1=D1- 8
 RTN
copy:
* Words, and in ST how many of them are left after groups of four.
 C=0 W
 C=B A
 CSR A
 ST=C
 CSRB
 CSRB
 D=C A
 GOTO words
four:
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
words:
 D=D-1 A
 GONC four
 ?ST=0 1
 GOYES word
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
word:
 ?ST=0 0
 GOYES nibbles
 A=DAT0 W
 DAT1=A W
 D0=D0+ 16
 D1=D1+ 16
nibbles:
 C=B A
 ?C=0 P
 GOYES copied
 C=C-1 P
 P=C 0
 A=DAT0 WP
 DAT1=A WP
 P= 0
copied:
 C=R0
 D1=C
 C=0 A
 C=C+1 A
 DAT1=C A
 D1=D1- 8
 RTN
*
* fn __hp48_clear(pixels: *mut u8)
* Clears 64 rows of 17 bytes: 136 words, 4 at a time.
.global __hp48_clear
 D1=D1- 8
 C=DAT1 A
 D1=D1+ 8
 C=C+C A
 D0=C
 LC(2) #21
 B=C B
 C=0 W
clear:
 DAT0=C W
 D0=D0+ 16
 DAT0=C W
 D0=D0+ 16
 DAT0=C W
 D0=D0+ 16
 DAT0=C W
 D0=D0+ 16
 B=B-1 B
 GONC clear
 RTN
*
* fn __hp48_fill(at: *mut u8, rows: u32, first: u32, last: u32, how: u32)
* Changes the bits from `first` to `last`, which are less than 64, in the 8 bytes at
* `at`, and also in the rows below, which are 17 bytes long. There is at least one.
* This clears the bits if `how` is 0, sets them if it is 1, and flips them if it is 2.
.global __hp48_fill
 D1=D1- 8
 C=DAT1 A
 C=C+C A
 D0=C
 D1=D1- 8
 C=DAT1 A
 C=C-1 A
 D=C A
* All bits from one to another are twice the highest minus the lowest.
 D1=D1- 8
 C=DAT1 A
 GOSUB bit
 B=A W
 D1=D1- 8
 C=DAT1 A
 GOSUB bit
 A=A+A W
 A=A-B W
 D1=D1- 8
 C=DAT1 A
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 8
 ?C=0 A
 GOYES light
 C=C-1 A
 ?C=0 A
 GOYES dark
 C=A W
* There is no instruction for it, but A ^ C is (A | C) - (A & C).
flip:
 A=DAT0 W
 B=A W
 B=B&C W
 A=A!C W
 A=A-B W
 DAT0=A W
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 D=D-1 A
 GONC flip
 RTN
dark:
 C=A W
set:
 A=DAT0 W
 A=A!C W
 DAT0=A W
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 D=D-1 A
 GONC set
 RTN
light:
 C=A W
 C=-C-1 W
unset:
 A=DAT0 W
 A=A&C W
 DAT0=A W
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 D=D-1 A
 GONC unset
 RTN
* A = 1 << C
bit:
 ST=C
 C=C+C B
 C=C+C B
 P=C 1
 A=0 W
 A=A+1 P
 ?ST=0 0
 GOYES bit2
 A=A+A P
bit2:
 ?ST=0 1
 GOYES bit4
 A=A+A P
 A=A+A P
bit4:
 P= 0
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
* fn __hp48_picture(stretch: *mut Stretch)
* Draws a picture with 16 x 16 pixels, stretched to `size` x `size`. See `Stretch` in
* hp48-rt. The offsets of its fields, in nibbles: at 0, rows 8, size 16, skip_x 24,
* first 32, strips 40, skip_y 48, lines 56, left 64, drawn 72, columns 80. When the
* columns are done, `skip_x` is used for the height of a row, and `first` for what is
* left of a pixel from the rows above, in 1/16.
.global __hp48_picture
 CD1EX
 R0=C
 D1=C
 D1=D1- 8
 C=DAT1 A
 C=C+C A
 R1=C
 D1=C
* Addresses of nibbles.
 C=DAT1 A
 C=C+C A
 DAT1=C A
 D1=D1+ 8
 C=DAT1 A
 C=C+C A
 DAT1=C A
* One nibble for each strip that is visible.
 D1=D1+ 16
 D1=D1+ 16
 A=0 W
 A=A-1 S
 A=DAT1 A
 C=0 W
 LC(1) #F
 B=C A
 C=0 A
 P= 3
strip:
 CSL W
 A=A+A WP
 GONC hidden
 C=C!B A
hidden:
 A=A-1 S
 GONC strip
 P= 0
 R4=C
* A: the size, in 1/16 of the nibble 3, B: so many pixels are due, and the highest nibble
* counts the columns, C: the current pixel, D: the column, D0: pixels until the first one
 D1=D1- 8
 A=DAT1 A
 D1=D1- 8
 C=DAT1 A
 C=C-1 A
 D0=C
 C=0 W
 GONC started
 C=C+1 A
start:
 A=A-1 A
 GOC started
 C=C+C W
 GONC start
started:
 D1=D1- 8
 A=0 W
 A=DAT1 A
 ASL W
 ASL W
 B=0 W
 B=B-1 S
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 16
 P= 14
stretch:
 D=0 W
 B=B+A WP
due:
 B=B-1 M
 GOC stretched
 D=D!C W
 C=C+C W
 D0=D0- 1
 GONC due
 C=0 W
 C=C+1 A
 GONC due
stretched:
 B=B+1 M
 CDEX W
 DAT1=C W
 CDEX W
 D1=D1+ 16
 B=B-1 S
 GONC stretch
 P= 0
 C=R1
 D1=C
 D1=D1+ 16
 D1=D1+ 16
 C=0 W
 DAT1=C 8
row:
* How high it is.
 C=R1
 D1=C
 D1=D1+ 16
 A=DAT1 A
 D1=D1+ 16
 C=DAT1 A
 C=C+A A
 DAT1=C 1
 CSR A
* Without what is above the view
 D1=D1+ 16
 A=DAT1 A
 ?C>=A A
 GOYES reaches
 A=A-C A
 C=0 A
 GONC skipped
reaches:
 C=C-A A
 A=0 A
skipped:
 DAT1=A A
* and below it.
 D1=D1+ 8
 A=DAT1 A
 ?C<=A A
 GOYES fits
 C=A A
fits:
 A=A-C A
 DAT1=A A
 D1=D1- 16
 D1=D1- 16
 DAT1=C A
 D=C A
 D1=D1- 16
 C=DAT1 A
 D0=C
 D0=D0+ 8
 CD0EX
 DAT1=C A
 ?D#0 A
 GOYES compose
 GOTO done
compose:
 A=0 W
* The highest nibble counts the columns.
 A=A-1 S
 A=DAT0 8
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 8
* What it covers, and what is dark
 B=0 W
 C=0 W
 D=C W
 P= 7
column:
 A=A+A WP
 GONC through
 C=DAT1 W
 B=B!C W
 A=A+A WP
 GONC next
 D=D!C W
 GOC next
through:
 A=A+A WP
next:
 D1=D1+ 16
 A=A-1 S
 GONC column
 P= 0
 C=R1
 D1=C
 C=R4
 B=B&C W
 D=D&C W
 C=DAT1 A
 D0=C
 D1=D1+ 16
 D1=D1+ 8
 ?B=0 W
 GOYES nothing
 C=0 A
 C=C+1 A
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 16
 DAT1=C A
 D1=D1- 16
 D1=D1- 16
 D1=D1- 16
nothing:
* C: what to keep, B: what is dark, D: the height
 C=B W
 C=-C-1 W
 CDEX W
 B=C W
 C=DAT1 A
 C=C-1 A
 CDEX W
pixels:
 A=DAT0 W
 A=A&C W
 A=A!B W
 DAT0=A W
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 D=D-1 A
 GONC pixels
 C=R1
 D1=C
 CD0EX
 DAT1=C A
done:
 C=R1
 D1=C
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 8
 A=DAT1 A
 ?A=0 A
 GOYES complete
 D1=D1+ 8
 A=DAT1 A
 A=A-1 A
 DAT1=A A
 ?A=0 A
 GOYES complete
 GOTO row
complete:
 C=R0
 D1=C
 RTN
*
* fn __hp48_bars(at: *mut u8, bars: *const u8, count: u32)
* Draws at least one bar, each 4 pixels wide and one nibble after the other. A bar has 4
* bytes: how many rows are light above it and also below it, how many pairs of rows are
* inside, the pixels of the first row of each pair in the low nibble and of the second
* one in the high nibble, and an unused byte. The rows at both ends of it are dark. The
* rows of the picture are 17 bytes long.
.global __hp48_bars
 CD1EX
 R0=C
 D1=C
 D1=D1- 8
 A=DAT1 A
 A=A+A A
 R1=A
 D1=D1- 16
 C=DAT1 A
 C=C-1 A
 D=C A
 D1=D1+ 8
 C=DAT1 A
 C=C+C A
 D1=C
bar:
 C=R1
 D0=C
 C=C+1 A
 R1=C
 A=DAT1 B
 B=A B
 C=0 A
 B=B-1 B
 GOC top
above:
 DAT0=C 1
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 B=B-1 B
 GONC above
top:
 LC(1) #F
 DAT0=C 1
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 D1=D1+ 2
 A=DAT1 B
 B=A B
 D1=D1+ 2
 A=0 A
 A=DAT1 B
 C=A A
 CSR A
 B=B-1 B
 GOC bottom
pair:
 DAT0=A 1
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 DAT0=C 1
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 B=B-1 B
 GONC pair
bottom:
 LC(1) #F
 DAT0=C 1
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 D1=D1- 4
 A=DAT1 B
 D1=D1+ 8
 B=A B
 C=0 A
 B=B-1 B
 GOC below
under:
 DAT0=C 1
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 B=B-1 B
 GONC under
below:
 D=D-1 A
 GOC barred
 GOTO bar
barred:
 C=R0
 D1=C
 RTN
*
* fn __hp48_draw(at: *mut u8, rows: *const u8, count: u32, shift: u32)
* Sets bits in `count` rows of a picture, but at least in one. The rows are 17 bytes
* long, `at` is in the first one, and in each, this changes two bytes. Every byte in
* `rows` is shifted by 0 to 7 bits.
.global __hp48_draw
 CD1EX
 R0=C
 D1=C
 D1=D1- 8
 C=DAT1 A
 C=C+C A
 D0=C
 D1=D1- 16
 C=DAT1 A
 C=C-1 A
 D=C A
 D1=D1- 8
 C=DAT1 A
 ST=C
 D1=D1+ 16
 C=DAT1 A
 C=C+C A
 D1=C
draw:
 A=0 A
 A=DAT1 B
 D1=D1+ 2
 ?ST=0 0
 GOYES draw2
 A=A+A A
draw2:
 ?ST=0 1
 GOYES draw4
 A=A+A A
 A=A+A A
draw4:
 ?ST=0 2
 GOYES drawn
 ASL A
drawn:
 C=DAT0 4
 C=C!A A
 DAT0=C 4
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 D=D-1 A
 GONC draw
 C=R0
 D1=C
 RTN
*
* fn __hp48_text(at: *mut u8, shift: u32, font: *const u16, text: *const u8, count: u32) -> u32
* Draws up to `count` characters, at least one, next to each other, but stops at one
* that is not from #20 to #7F. Returns how many it drew. A character has 6 rows of 4
* pixels, of which the last row and column are light. The font has 3 bits for each other
* row, the lowest for the leftmost pixel of the first one. The rows of the picture are
* 17 bytes long, and the first pixel is `shift` bits after the lowest one at `at`.
.global __hp48_text
 CD1EX
 R0=C
 D1=C
 D1=D1- 8
 A=DAT1 A
 A=A+A A
 D1=D1- 8
 C=DAT1 A
 ST=C
 ?ST=0 2
 GOYES left
 A=A+1 A
left:
 R1=A
 D1=D1- 8
 C=DAT1 A
 C=C+C A
 RSTK=C
 D1=D1- 16
 C=0 W
 C=DAT1 A
 C=C-1 A
* The parts of D: the lowest two nibbles are the bits to keep in every row, then after
* another one the number of characters, and the highest is the number of rows.
 CSL W
 CSL W
 CSL W
 LC(2) #0F
 ?ST=0 0
 GOYES keep2
 C=C+C B
keep2:
 ?ST=0 1
 GOYES keep4
 C=C+C B
 C=C+C B
keep4:
 C=-C-1 B
 D=C W
 D1=D1+ 8
 C=DAT1 A
 C=C+C A
 D1=C
 GOTO character
stop:
 C=RSTK
 CD1EX
 A=C A
 C=R0
 D1=C
 D1=D1- 16
 D1=D1- 16
 C=DAT1 A
 C=C+C A
 A=A-C A
 C=0 W
 C=A A
 CSRB
 D1=D1+ 16
 D1=D1+ 16
 D1=D1+ 8
 DAT1=C 8
 D1=D1- 8
 RTN
character:
 A=0 A
 A=DAT1 B
 LC(2) #7F
 ?A>C B
 GOYES stop
 LC(2) #20
 ?A<C B
 GOYES stop
 A=A-C B
 A=A+A A
 A=A+A A
 C=RSTK
 RSTK=C
 C=C+A A
 D0=C
 A=0 W
 A=DAT0 4
 C=R1
 D0=C
 C=C+1 A
 R1=C
 D1=D1+ 2
 P= 15
 LC(1) #5
 P= 0
 D=C S
line:
 LC(2) #07
 C=C&A B
 ?ST=0 0
 GOYES line2
 C=C+C B
line2:
 ?ST=0 1
 GOYES line4
 C=C+C B
 C=C+C B
line4:
 B=C B
 C=DAT0 B
 C=C&D B
 C=C!B B
 DAT0=C B
 D0=D0+ 16
 D0=D0+ 16
 D0=D0+ 2
 ASRB
 ASRB
 ASRB
 D=D-1 S
 GONC line
 D=D-1 M
 GOC all
 GOTO character
all:
 GOTO stop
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
