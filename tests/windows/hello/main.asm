; The entry. Its parts lie at fixed places after each other: see program.asm.
bits 64
default rel
org 0x1000
%include "places.inc"
        sub     rsp, 56
        mov     ecx, -11                ; STD_OUTPUT_HANDLE
        call    [GET_STD_HANDLE]
        mov     rcx, rax
        lea     rdx, [TEXT]
        mov     r8d, TEXT_BYTES
        lea     r9, [rsp + 48]
        mov     qword [rsp + 32], 0
        call    [WRITE_FILE]
        mov     ecx, 8
        lea     rax, [COUNT]
        call    rax                     ; 36
        mov     ecx, eax
        call    [EXIT_PROCESS]
