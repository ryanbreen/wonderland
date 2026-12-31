# The note of a 32-bit object that tells the size of its stack.
 .section .note.gnu.property, "a"
 .p2align 2
 .long 4, 12, 5
 .asciz "GNU"
 .long 1, 4, 0x1000
 .data
 .long 7
