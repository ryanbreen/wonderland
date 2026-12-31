# Data after code. A big-endian file has the high byte of data first, but an A64 instruction
# always has its low byte first.
 .text
 .globl load
 .type load, %function
load:
 .ifdef ARM
 .arm
 ldr r0, literal
 bx lr
 .else
 ldr x0, literal
 ret
 .endif
literal:
 .byte 0x11, 0x22, 0x33, 0x44
 .byte 0x55, 0x66
 .byte 0x77
