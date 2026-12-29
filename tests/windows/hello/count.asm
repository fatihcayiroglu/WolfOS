; RAX = the sum of 1 to RCX.
bits 64
        xor     eax, eax
next:   add     rax, rcx
        dec     rcx
        jnz     next
        ret
