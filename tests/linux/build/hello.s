# A program that says how it came to be.
    .globl _start
    .text
_start:
    mov $1, %eax
    mov $1, %edi
    lea text(%rip), %rsi
    mov $size, %edx
    syscall
    mov $60, %eax
    xor %edi, %edi
    syscall
    .section .rodata
text: .ascii "Built inside WolfOS by GNU as and ld\n"
    .set size, . - text
