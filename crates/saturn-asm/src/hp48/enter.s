* What functions call first, to notice when the stack is full. D1 points at the
* return address's slot. These can change all registers.
*
* `hp48.rs` replaces the addresses in `__hp48_stack_limit` and `__hp48_stack_full`:
* where the stack ends, except for a reserve, and where it starts.
*
* For functions that call others: also moves the return address to the stack. This
* does not say how much the function needs, so that has to fit the reserve.
.global __ferrosat_enter
 C=RSTK
 B=C A
 C=RSTK
 DAT1=C A
 CD1EX
 D1=C
 A=C A
 .jump __hp48_stack_limit
*
* A: the lowest address that is needed. B: where to continue.
.global __hp48_stack_limit
 LC(5) __hp48_state
 ?A<C A
 GOYES full
 C=B A
 PC=C
full:
 .jump __hp48_stack_full
*
* The same as the first one. C says how many nibbles below D1 the function needs.
.global __ferrosat_enter_large
 D=C A
 C=RSTK
 B=C A
 C=RSTK
 DAT1=C A
 .jump __hp48_stack_lower
*
* The same, but the return address stays where it is.
.global __ferrosat_check
 D=C A
 C=RSTK
 B=C A
 .jump __hp48_stack_lower
*
.global __hp48_stack_lower
 CD1EX
 D1=C
 C=C-D A
 GOC full
 A=C A
 .jump __hp48_stack_limit
full:
 .jump __hp48_stack_full
*
* Nobody returns from here, so the message can use the stack from its start.
.global __hp48_stack_full
 D1=(5) __hp48_state
 .jump __hp48_overflowed
