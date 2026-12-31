/* PT_GNU_PROPERTY describes the notes. The gap between the segments is short, for a small file. */
ENTRY(_start)
PHDRS { headers PT_LOAD FILEHDR PHDRS; note 0x6474e553; low PT_LOAD; high PT_LOAD; stack PT_GNU_STACK FLAGS(6); }
SECTIONS {
 . = 0x100000 + SIZEOF_HEADERS;
 .note.gnu.property : { *(.note.gnu.property) } :headers :note
 .rodata : { *(.rodata) } :headers
 .text : ALIGN(0x100) { *(.text) } :low
 . = . + 0xffffffff80000000;
 .high : AT(ADDR(.high) - 0xffffffff80000000) { *(.high) } :high
 .data : AT(ADDR(.data) - 0xffffffff80000000) { *(.data) } :high
 .bss : AT(ADDR(.bss) - 0xffffffff80000000) { *(.bss) } :high
}
