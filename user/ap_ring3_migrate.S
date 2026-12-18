/* Trusted two-AP migration fixture. All 15 GPRs, user RSP, CF and
 * an actual user-stack word survive the cross-CPU saved-frame return. */
.intel_syntax noprefix
.section .text,"ax",@progbits
.global _start, _after_first_int80, _after_second_int80, _text_end
.set TAG, 0x51000000 + WOLFOS_FIRST_NONCE * 256
_start:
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
