; hello.exe: a PE32+ file by hand, around the parts that were assembled before.
bits 64
org 0

        dw      "MZ"
        times 58 db 0
        dd      pe
pe:     dd      "PE"
        dw      0x8664, 3               ; x86-64, three sections
        dd      0, 0, 0
        dw      optional_end - optional
        dw      0x0022                  ; a program, large addresses
optional:
        dw      0x020b, 0
        dd      0x200, 0x400, 0
        dd      0x1000, 0x1000          ; entry, code
        dq      0x140000000
        dd      0x1000, 0x200
        dw      6, 0, 0, 0, 6, 0
        dd      0
        dd      0x4000, 0x200, 0        ; size in memory, of the headers
        dw      3, 0x0140               ; console; at any address, NX
        dq      0x100000, 0x1000, 0x100000, 0x1000
        dd      0, 16
        dd      0, 0
        dd      0x3020, 40              ; imports
        times 14 dq 0
optional_end:
%macro section_at 4                     ; name, place, in the file, kind
%%name: db      %1
        times 8 - ($ - %%name) db 0
        dd      0x1000, %2, 0x200, %3, 0, 0, 0, %4
%endmacro
        section_at ".text", 0x1000, 0x200, 0x60000020
        section_at ".rdata", 0x2000, 0x400, 0x40000040
        section_at ".idata", 0x3000, 0x600, 0xc0000040

        times 0x200 - ($ - $$) db 0
        incbin  "main.bin"
        times 0x300 - ($ - $$) db 0xcc
        incbin  "count.bin"
        times 0x400 - ($ - $$) db 0xcc
        incbin  "text.bin"
        times 0x600 - ($ - $$) db 0

%define at(label) (label - idata + 0x3000)
idata:
addresses:
        dq      at(get_std), at(write), at(exit), 0
descriptor:
        dd      0, 0, 0, at(library), at(addresses)
        times 5 dd 0
library:        db "KERNEL32.dll", 0
get_std:        db 0, 0, "GetStdHandle", 0
write:          db 0, 0, "WriteFile", 0
exit:           db 0, 0, "ExitProcess", 0
        times 0x800 - ($ - $$) db 0
