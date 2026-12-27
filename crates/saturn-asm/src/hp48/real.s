* Arithmetic for the calculator's real numbers, in the CPU's decimal mode. All these
* functions take and return the 16 nibbles of a number: from the lowest, three digits
* of the exponent (modulo 1000), twelve digits that start at nibble 14, and the sign, 0
* or 9. If a result is too large, all bits are 1. They call nothing.
*
* While they compute, a mantissa has three more digits below and one above, and the
* exponent has 500 added, so that it is never negative for a valid number.
*
* fn __hp48_real_add(a: u64, b: u64) -> u64
.global __hp48_real_add
 D1=D1- 16
 A=DAT1 W
 D1=D1- 16
 C=DAT1 W
 D1=D1+ 16
 D1=D1+ 16
 ?C=0 M
 GOYES done
 ?A#0 M
 GOYES both
 A=C W
done:
 D1=D1+ 8
 DAT1=A W
 D1=D1- 8
 RTN
both:
 SETDEC
 D=C W
 B=A W
 LC(3) #500
 B=B+C X
 D=D+C X
 C=D W
 A=B W
* The larger one goes to A.
 ?A>C X
 GOYES ordered
 ?A<C X
 GOYES swap
 ?A>=C M
 GOYES ordered
swap:
 ACEX W
ordered:
 ST=0 0
 ?A=C S
 GOYES same
 ST=1 0
same:
 R0=A
 B=A X
 B=B-C X
 R1=C
 C=0 A
 C=A X
 D=C A
 C=R1
 A=0 S
 A=0 X
 C=0 S
 C=0 X
* Move the digits of the smaller one to their places. SB notes if any get lost.
 SB=0
align:
 ?B=0 X
 GOYES aligned
 CSR W
 B=B-1 X
 ?C#0 W
 GOYES align
aligned:
 ?ST=1 0
 GOYES subtract
 A=A+C W
finish:
 .jump __hp48_real_finish
subtract:
 A=A-C W
* With lost digits the difference is a little smaller. That can only matter for
* rounding.
 ?SB=0
 GOYES exact
 A=A-1 W
exact:
 ?A#0 W
 GOYES finish
 SETHEX
 GOTO done
*
* fn __hp48_real_multiply(a: u64, b: u64) -> u64
.global __hp48_real_multiply
 D1=D1- 16
 A=DAT1 W
 D1=D1- 16
 C=DAT1 W
 D1=D1+ 16
 D1=D1+ 16
 ?A=0 M
 GOYES zero
 ?C#0 M
 GOYES both
zero:
 A=0 W
 D1=D1+ 8
 DAT1=A W
 D1=D1- 8
 RTN
both:
 SETDEC
 ?A=C S
 GOYES positive
 A=0 S
 A=A-1 S
 GOTO signed
positive:
 A=0 S
signed:
 R0=A
 B=0 A
 B=A X
 D=0 A
 D=C X
 A=0 S
 A=0 X
 C=0 S
 C=0 X
 R1=C
 C=0 A
 LC(3) #500
 B=B+C X
 D=D+C X
 D=D-C A
 C=B A
 D=D+C A
 C=R1
* For every digit of C from the lowest, add B that often, and move the sum down.
 CSR W
 CSR W
 CSR W
 B=A W
 A=0 W
again:
 C=C-1 P
 GOC next
 A=A+B W
 GOTO again
next:
 CSR W
 ?C=0 W
 GOYES multiplied
 ASR W
 GOTO again
multiplied:
 .jump __hp48_real_finish
*
* fn __hp48_real_divide(a: u64, b: u64) -> u64
* b must not be 0.
.global __hp48_real_divide
 D1=D1- 16
 A=DAT1 W
 D1=D1- 16
 C=DAT1 W
 D1=D1+ 16
 D1=D1+ 16
 ?A#0 M
 GOYES both
 A=0 W
 D1=D1+ 8
 DAT1=A W
 D1=D1- 8
 RTN
both:
 SETDEC
 ?A=C S
 GOYES positive
 A=0 S
 A=A-1 S
 GOTO signed
positive:
 A=0 S
signed:
 R0=A
 B=0 A
 B=A X
 D=0 A
 D=C X
 A=0 S
 A=0 X
 C=0 S
 C=0 X
 R1=C
 C=0 A
 LC(3) #500
 B=B+C X
 D=D+C X
 C=C+B A
 C=C-D A
 D=C A
 C=R1
 B=C W
 C=0 W
* 14 digits, of which the first can be 0. P counts them.
 P= 2
again:
 CSL W
subtract:
 A=A-B W
 GOC restore
 C=C+1 A
 GOTO subtract
restore:
 A=A+B W
 ASL W
 P=P+1
 GONC again
 CSL W
 A=C W
 .jump __hp48_real_finish
*
* fn __hp48_real_sqrt(a: u64) -> u64
* a must not be negative.
*
* If q is the root so far and n the number, A holds 5 * (n - q * q), and moves up by a
* digit whenever q in C gets a new one. Then adding 1 to the digit at place P of q takes
* away q with a 5 behind that digit, always at the same place.
.global __hp48_real_sqrt
 D1=D1- 16
 A=DAT1 W
 D1=D1+ 16
 ?A#0 M
 GOYES nonzero
 A=0 W
 D1=D1+ 8
 DAT1=A W
 D1=D1- 8
 RTN
nonzero:
 SETDEC
 R0=A
* Half the exponent, which is 5 times as much without the last digit.
 B=0 A
 B=A X
 C=0 A
 LC(3) #500
 B=B+C X
 C=B A
 C=C+C A
 C=C+C A
 C=C+B A
 CSR A
 D=C A
 C=0 A
 LC(3) #250
 D=D+C A
* If the exponent is odd, 10 times the mantissa has an even one.
 SB=0
 C=A W
 CSRB
 A=0 X
 ?SB=0
 GOYES even
 GOTO scaled
even:
 ASR W
scaled:
 B=A W
 A=A+A W
 A=A+A W
 A=A+B W
 C=0 W
 P= 13
 LC(1) 5
 P= 14
again:
 A=A-C W
 GOC restore
 C=C+1 P
 GOTO again
restore:
 ?P= 2
 GOYES last
 A=A+C W
 ASL W
 P=P-1
 C=0 P
 P=P-1
 LC(1) 5
 P=P+1
 GOTO again
last:
 P= 1
 C=0 P
 A=C W
 .jump __hp48_real_finish
*
* Rounds the digits in A, which are not 0. The exponent is in D, five digits, and the
* sign in R0. Stores the result and returns.
.global __hp48_real_finish
 ?A=0 S
 GOYES left
 ASR W
 D=D+1 A
left:
 P= 14
again:
 ?A#0 P
 GOYES round
 ASL W
 D=D-1 A
 GOTO again
round:
 P= 0
 C=0 W
 LC(3) #500
 A=A+C W
 ?A=0 S
 GOYES rounded
 ASR W
 D=D+1 A
rounded:
 C=D A
 P= 4
 ?C#0 P
 GOYES zero
 P= 3
 ?C#0 P
 GOYES overflow
 ?D=0 X
 GOYES zero
 P= 0
 LC(3) #500
 C=C+D X
 A=C X
 C=R0
 A=C S
store:
 SETHEX
 P= 0
 D1=D1+ 8
 DAT1=A W
 D1=D1- 8
 RTN
zero:
 A=0 W
 GOTO store
overflow:
 SETHEX
 A=0 W
 A=A-1 W
 GOTO store
