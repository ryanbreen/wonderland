# The note of a 32-bit object, whose properties are padded to four bytes.
 .section .note.gnu.property, "a"
 .p2align 2
 .long 4, 24, 5
 .asciz "GNU"
 .long 0xc0000002, 4, 3
 .long 0xc0008002, 4, 1
 .data
 .long 7
