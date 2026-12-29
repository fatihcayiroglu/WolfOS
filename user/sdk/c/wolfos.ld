/* WolfOS desktop program in C or Rust (ADR-0353, ADR-0355): two PT_LOADs.
 * Text and read-only data: read+execute; data and BSS: read+write, never
 * executable. Each may span pages; besides the stack the kernel
 * takes at most 1022 LOAD pages (ADR-0522) within three page tables. Entry 0x401000.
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
    /* Addresses the linker resolved for calls and loads through the GOT,
     * then the start-up code's relocation table (ADR-0358). */
    .got : { *(.got) *(.got.plt) } :data
    .wolfos_relocs : { *(.wolfos_relocs) } :data
    .bss (NOLOAD) : { *(.bss*) *(COMMON) } :data
    . = ALIGN(0x1000);
    ASSERT(. <= 0x401000 + 1022 * 0x1000, "a program takes at most 1022 pages of code and data")
    /DISCARD/ : { *(.note*) *(.comment*) *(.eh_frame*) *(.plt*) *(.rela*) }
}
