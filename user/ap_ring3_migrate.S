/* Trusted two-AP migration fixture. All 15 GPRs, user RSP, CF and
 * an actual user-stack word survive the cross-CPU saved-frame return. */
.intel_syntax noprefix
.section .text,"ax",@progbits
.global _start, _after_first_int80, _after_second_int80, _text_end
.set TAG, 0x51000000 + WOLFOS_FIRST_NONCE * 256
_start:
.ifdef WOLFOS_FX_MIGRATION
    /* Every logical x87 register and both 64-bit halves of every XMM
     * register differ by process and register. All values use normal
     * ext80 encodings and valid control words. No AVX/XSAVE instructions. */
    fninit
    fldcw WORD PTR [rip + fx_cw]
    ldmxcsr DWORD PTR [rip + fx_mxcsr]
    fld TBYTE PTR [rip + fx_st0]
    fld TBYTE PTR [rip + fx_st1]
    fld TBYTE PTR [rip + fx_st2]
    fld TBYTE PTR [rip + fx_st3]
    fld TBYTE PTR [rip + fx_st4]
    fld TBYTE PTR [rip + fx_st5]
    fld TBYTE PTR [rip + fx_st6]
    fld TBYTE PTR [rip + fx_st7]
    movdqu xmm0, XMMWORD PTR [rip + fx_xmm0]
    movdqu xmm1, XMMWORD PTR [rip + fx_xmm1]
    movdqu xmm2, XMMWORD PTR [rip + fx_xmm2]
    movdqu xmm3, XMMWORD PTR [rip + fx_xmm3]
    movdqu xmm4, XMMWORD PTR [rip + fx_xmm4]
    movdqu xmm5, XMMWORD PTR [rip + fx_xmm5]
    movdqu xmm6, XMMWORD PTR [rip + fx_xmm6]
    movdqu xmm7, XMMWORD PTR [rip + fx_xmm7]
    movdqu xmm8, XMMWORD PTR [rip + fx_xmm8]
    movdqu xmm9, XMMWORD PTR [rip + fx_xmm9]
    movdqu xmm10, XMMWORD PTR [rip + fx_xmm10]
    movdqu xmm11, XMMWORD PTR [rip + fx_xmm11]
    movdqu xmm12, XMMWORD PTR [rip + fx_xmm12]
    movdqu xmm13, XMMWORD PTR [rip + fx_xmm13]
    movdqu xmm14, XMMWORD PTR [rip + fx_xmm14]
    movdqu xmm15, XMMWORD PTR [rip + fx_xmm15]
.endif
    mov BYTE PTR [rip + ap_nonce], WOLFOS_FIRST_NONCE
    push TAG + 16
    mov eax, TAG + 1
    mov ebx, TAG + 2
    mov ecx, TAG + 3
    mov edx, TAG + 4
    mov esi, TAG + 5
    mov edi, TAG + 6
    mov ebp, TAG + 7
    mov r8d, TAG + 8
    mov r9d, TAG + 9
    mov r10d, TAG + 10
    mov r11d, TAG + 11
    mov r12d, TAG + 12
    mov r13d, TAG + 13
    mov r14d, TAG + 14
    mov r15d, TAG + 15
    stc
    int 0x80
_after_first_int80:
.ifdef WOLFOS_TIMER_MIGRATION
/* The first syscall only arms a one-shot local timer and enables user
 * IF in the return frame. There is no yield or syscall in this spin.
 * The peer may release the private byte only after accepting the context. */
.global _timer_cmp, _timer_branch
.ifdef WOLFOS_REPEAT_MIGRATION
.global _timer_pause
    mov BYTE PTR [rip + ap_progress], 1
_timer_pause:
.endif
    pause
_timer_cmp:
    cmp BYTE PTR [rip + ap_release], 0
_timer_branch:
    je _after_first_int80
    stc
.endif
    mov BYTE PTR [rip + ap_nonce], WOLFOS_SECOND_NONCE
    int 0x80
_after_second_int80:
    ud2
_text_end:
.section .data,"aw",@progbits
.global ap_nonce
ap_nonce:
    .byte 0
.ifdef WOLFOS_TIMER_MIGRATION
.global ap_release
ap_release:
    .byte 0
.endif

.ifdef WOLFOS_FX_MIGRATION
.global fx_cw, fx_mxcsr, fx_data_end
fx_cw:
    .word 0x037f + ((WOLFOS_FIRST_NONCE == 0x33) & 0x0400)
fx_mxcsr:
    .long 0x1f80 + ((WOLFOS_FIRST_NONCE == 0x33) & 0x2000)
fx_st0:
    .quad 0x8000000000000000 + TAG + 1
    .word 0x3fff
fx_st1:
    .quad 0x8000000000000000 + TAG + 2
    .word 0x3fff
fx_st2:
    .quad 0x8000000000000000 + TAG + 3
    .word 0x3fff
fx_st3:
    .quad 0x8000000000000000 + TAG + 4
    .word 0x3fff
fx_st4:
    .quad 0x8000000000000000 + TAG + 5
    .word 0x3fff
fx_st5:
    .quad 0x8000000000000000 + TAG + 6
    .word 0x3fff
fx_st6:
    .quad 0x8000000000000000 + TAG + 7
    .word 0x3fff
fx_st7:
    .quad 0x8000000000000000 + TAG + 8
    .word 0x3fff
fx_xmm0:
    .quad 0x1122334400000000 + TAG + 1
    .quad 0x99aabbcc00000000 + TAG + 1
fx_xmm1:
    .quad 0x1122334400000000 + TAG + 2
    .quad 0x99aabbcc00000000 + TAG + 2
fx_xmm2:
    .quad 0x1122334400000000 + TAG + 3
    .quad 0x99aabbcc00000000 + TAG + 3
fx_xmm3:
    .quad 0x1122334400000000 + TAG + 4
    .quad 0x99aabbcc00000000 + TAG + 4
fx_xmm4:
    .quad 0x1122334400000000 + TAG + 5
    .quad 0x99aabbcc00000000 + TAG + 5
fx_xmm5:
    .quad 0x1122334400000000 + TAG + 6
    .quad 0x99aabbcc00000000 + TAG + 6
fx_xmm6:
    .quad 0x1122334400000000 + TAG + 7
    .quad 0x99aabbcc00000000 + TAG + 7
fx_xmm7:
    .quad 0x1122334400000000 + TAG + 8
    .quad 0x99aabbcc00000000 + TAG + 8
fx_xmm8:
    .quad 0x1122334400000000 + TAG + 9
    .quad 0x99aabbcc00000000 + TAG + 9
fx_xmm9:
    .quad 0x1122334400000000 + TAG + 10
    .quad 0x99aabbcc00000000 + TAG + 10
fx_xmm10:
    .quad 0x1122334400000000 + TAG + 11
    .quad 0x99aabbcc00000000 + TAG + 11
fx_xmm11:
    .quad 0x1122334400000000 + TAG + 12
    .quad 0x99aabbcc00000000 + TAG + 12
fx_xmm12:
    .quad 0x1122334400000000 + TAG + 13
    .quad 0x99aabbcc00000000 + TAG + 13
fx_xmm13:
    .quad 0x1122334400000000 + TAG + 14
    .quad 0x99aabbcc00000000 + TAG + 14
fx_xmm14:
    .quad 0x1122334400000000 + TAG + 15
    .quad 0x99aabbcc00000000 + TAG + 15
fx_xmm15:
    .quad 0x1122334400000000 + TAG + 16
    .quad 0x99aabbcc00000000 + TAG + 16
fx_data_end:
.ifdef WOLFOS_REPEAT_MIGRATION
.global ap_progress, repeat_data_end
ap_progress:
    .byte 0
repeat_data_end:
.endif
.endif
