* For programs that use the calculator's stack: how deep that is, from the RPL
* command just before this.
 GOSBVL #{POP#}
 R3=A
* Garbage collection could move what is on the stack, or this. There is none if
* there is enough memory for everything, also for the results.
 LC(5) #{room}
 ?D>=C A
 GOYES room
 GOSBVL #{SAVPTR}
 GOVLNG #{GPMEMERR}
room:
