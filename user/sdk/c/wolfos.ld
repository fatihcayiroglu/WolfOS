/* WolfOS desktop program in C (ADR-0353): the same two PT_LOADs as
 * user/hello.ld, a page each. Text and read-only data: read+execute;
 * data and BSS: read+write, never executable. Entry 0x401000 (crt0).
 */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)
PHDRS {
    text PT_LOAD FLAGS(5);
    data PT_LOAD FLAGS(6);
}
SECTIONS {
    . = 0x401000;
    .text : { *(.text.start) *(.text*) *(.rodata*) } :text
    ASSERT(. <= 0x402000, "text and read-only data must fit one page")
    . = 0x403000;
    .data : { *(.data*) } :data
    .bss (NOLOAD) : { *(.bss*) *(COMMON) } :data
    ASSERT(. <= 0x404000, "data and BSS must fit one page")
    /DISCARD/ : { *(.note*) *(.comment*) *(.eh_frame*) *(.got*) *(.plt*) *(.rela*) }
}
