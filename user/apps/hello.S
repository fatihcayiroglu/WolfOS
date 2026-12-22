// WolfOS desktop application "hello" (ADR-0340).
//
// An ordinary static ELF64 program, assembled and linked at build time
// and started from WolfShell with `run hello`. It runs at CPL3 in its
// own address space and reaches the kernel only through INT 0x80:
// RAX = call number, RDI/RSI = arguments, RAX = result.
//   1 WOLFOS_ID, 2 U32_ADD, 4 PUTC (one byte), 9 EXIT_STATUS.

.intel_syntax noprefix
.section .text
.global _start
_start:
    // The kernel answers with its identifier "WOLF".
    mov eax, 1
    xor edi, edi
    xor esi, esi
    int 0x80
    cmp eax, 0x574f4c46
    jne failed

    // Checked addition in the kernel: 7 + 35.
    mov eax, 2
    mov edi, 7
    mov esi, 35
    int 0x80
    cmp rax, 42
    jne failed

    // The greeting lives in this program's own writable data page.
    lea rbx, [rip + greeting]
print:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz done
    mov eax, 4
    xor esi, esi
    int 0x80
    test rax, rax
    jnz failed
    inc rbx
    jmp print

done:
    mov eax, 9
    xor edi, edi
    xor esi, esi
    int 0x80
    ud2

failed:
    mov eax, 9
    mov edi, 1
    xor esi, esi
    int 0x80
    ud2

.section .data
greeting:
    .asciz "Hello from a Ring 3 WolfOS app!\n"
