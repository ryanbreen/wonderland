# A kernel that starts at a low address and runs at a high one, which 32 bits cut without harm.
.globl _start, high, table
.text
_start: ret
.section .high,"ax"
high: ret
.section .rodata
.long 7
.data
table: .long 1, 2
.bss
.skip 64
.section .note.gnu.property,"a",@note
.p2align 3
.long 4,1f-0f,5
.asciz "GNU"
0: .long 0xc0000002,4,3
.p2align 3
.long 0xc0008002,4,1
.p2align 3
1:
.section .note.GNU-stack,"",@progbits
