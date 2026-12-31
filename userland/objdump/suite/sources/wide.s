# What needs 64 bits: moves with an absolute address, and an addend.
 .text
 movabs 0x1234567890909090, %al
 movabs 0x1234567890909090, %eax
 movabs %al, 0x1234567890909090
 movabs %rax, 0x1234567890909090
 .data
 .quad other + 0x123456789
