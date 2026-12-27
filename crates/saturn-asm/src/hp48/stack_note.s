* Where the stack is and how deep. See `__hp48_stack` in `runtime.s`.
 GOSBVL #{GETPTR}
 CD1EX
 B=C A
 A=R1
 LC(5) #{stack_state}
 A=A+C A
 D1=A
 C=B A
 DAT1=C A
 D1=D1+ 8
 A=R3
 DAT1=A A
