# The relocations that x86-64 and i386 share.
.globl f, var
.data
var: .long 0
.long var, other+4
.short word
.byte half
.text
f: call other
mov $var, %eax
