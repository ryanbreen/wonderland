// Call frame information with what a compiler seldom writes. It is for any machine.
 .cfi_sections .eh_frame, .debug_frame
 .text
f:
 .cfi_startproc
 .long 0
// DW_CFA_val_expression, DW_CFA_expression, and DW_CFA_def_cfa_expression
 .cfi_escape 0x16, 3, 3, 0x92, 4, 0
 .long 0
 .cfi_escape 0x10, 5, 2, 0x70, 8
 .long 0
 .cfi_escape 0x0f, 2, 0x71, 16
 .long 0
// DW_CFA_offset_extended for registers of each kind
 .cfi_escape 5, 0, 2, 5, 7, 2, 5, 12, 2, 5, 15, 2, 5, 16, 2, 5, 17, 2, 5, 31, 2, 5, 63, 2
 .long 0
// DW_CFA_GNU_negative_offset_extended, DW_CFA_def_cfa, and the state on its stack
 .cfi_escape 0x2f, 3, 2
 .cfi_escape 0x0c, 3, 8, 0x0a
 .long 0
// DW_CFA_register, DW_CFA_same_value, and DW_CFA_undefined
 .cfi_escape 9, 5, 6, 8, 7, 7, 8
 .long 0
 .cfi_escape 0x0b
 .long 0
 .cfi_endproc
