/* WolfOS desktop program in C or Rust (ADR-0353, ADR-0355): two PT_LOADs.
 * Text and read-only data: read+execute; data and BSS: read+write, never
 * executable. Each may span pages; together with the stack the kernel
 * takes at most 30 LOAD pages within two page tables. Entry 0x401000.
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
    . = ALIGN(0x1000);
    .data : { *(.data*) } :data
    .bss (NOLOAD) : { *(.bss*) *(COMMON) } :data
    . = ALIGN(0x1000);
    ASSERT(. <= 0x401000 + 29 * 0x1000, "a program takes at most 29 pages of code and data")
    /DISCARD/ : { *(.note*) *(.comment*) *(.eh_frame*) *(.got*) *(.plt*) *(.rela*) }
}
