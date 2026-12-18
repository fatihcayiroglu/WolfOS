/* WolfOS P3: independently assembled AP ET_EXEC CPL3 guest.
 * This is trusted test code, never an injected runtime kernel byte array.
 * Exactly two INT80 instructions, first returns by IRETQ.
 */
.ifndef WOLFOS_FIRST_NONCE
.set WOLFOS_FIRST_NONCE, 0x11
.endif
.ifndef WOLFOS_SECOND_NONCE
.set WOLFOS_SECOND_NONCE, 0x22
.endif
.intel_syntax noprefix
.section .text,"ax",@progbits
.global _start
.global _after_first_int80
.global _after_second_int80
_start:
    mov BYTE PTR [rip + ap_nonce], WOLFOS_FIRST_NONCE
    int 0x80
_after_first_int80:
    mov BYTE PTR [rip + ap_nonce], WOLFOS_SECOND_NONCE
    int 0x80
_after_second_int80:
    ud2

.section .data,"aw",@progbits
.global ap_nonce
ap_nonce:
    .byte 0
