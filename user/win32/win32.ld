/* `win32` as the loader (user/apps/win32.rs) copies it into the low window
 * (ADR-0545): from 0, what may run first, then what is only read once its
 * addresses are right, then what may be written. Behind the program are the
 * linker's tables, of which build.rs reads what is to be put right.
 */
OUTPUT_FORMAT(elf32-i386)
ENTRY(wolfos_short_start)
PHDRS {
    all PT_LOAD FLAGS(7);
    tables PT_LOAD FLAGS(4);
    dynamic PT_DYNAMIC FLAGS(4);
}
SECTIONS {
    . = 0;
    .text : { HIDDEN(_start = .); *(.text .text.*) *(.rodata .rodata.*) HIDDEN(__wolfos_relocs = .); } :all
    . = ALIGN(0x1000);
    .fixed : { win32_run_end = .; *(.data.rel.ro .data.rel.ro.*) *(.got) } :all
    . = ALIGN(0x1000);
    .data : { win32_read_end = .; *(.data .data.*) } :all
    .bss : { *(.bss .bss.*) *(COMMON) } :all
    . = ALIGN(0x1000);
    win32_end = .;
    .rel.dyn : { *(.rel.*) } :tables
    .dynamic : { *(.dynamic) } :tables :dynamic
    /* Only a dynamic linker reads what is in this one; the place is one others
     * are reckoned from. */
    .got.plt : { *(.got.plt) } :tables
    .dynsym : { *(.dynsym) } :tables
    .dynstr : { *(.dynstr) } :tables
    .hash : { *(.hash) } :tables
    .gnu.hash : { *(.gnu.hash) } :tables
    /DISCARD/ : { *(.note*) *(.comment*) *(.eh_frame*) *(.interp) }
}
