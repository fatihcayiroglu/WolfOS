// WolfOS desktop application "paint" (ADR-0349): a Ring 3 program with a
// window of its own.
//
// It opens a 240x160 window titled "Paint", draws its scene with one
// WolfGFX command list (ADR-0348) and then waits for input: a click
// draws an orange box where it landed, B draws a blue box in the next
// place along the bottom, a resize draws the scene again, and Q or the
// close button closes the window. It then prints how many boxes it drew
// and exits with status 0, or with the step that went wrong.
//   30 WIN_CREATE, 31 WIN_DRAW, 32 WIN_EVENT, 33 WIN_DESTROY, 4 PUTC,
//   9 EXIT_STATUS.

.intel_syntax noprefix
.include "wolfos.inc"

.equ WIDTH, 240
.equ HEIGHT, 160
// A wait this long with nothing coming counts once; this many end it.
.equ WAIT, 500
.equ GIVE_UP, 60

.section .text
.global _start
_start:
    // handle = WIN_CREATE(240x160, "Paint")
    mov eax, SYS_WIN_CREATE
    mov edi, (WIDTH << 16) | HEIGHT
    lea rsi, [rip + title]
    mov edx, title_end - title
    int 0x80
    test rax, rax
    jle fail1
    mov r12, rax
    xor r13d, r13d              # boxes drawn
    xor r14d, r14d              # waits that ended with nothing

    call scene
    cmp rax, 5
    jne fail2

wait_event:
    mov eax, SYS_WIN_EVENT
    mov rdi, r12
    lea rsi, [rip + event]
    mov edx, WAIT
    int 0x80
    test rax, rax
    js fail3
    jnz got_event
    inc r14
    cmp r14, GIVE_UP
    jae fail4
    jmp wait_event

got_event:
    movzx eax, byte ptr [rip + event + EV_KIND]
    cmp eax, EV_CLOSE
    je quit
    cmp eax, EV_RESIZE
    je redraw
    cmp eax, EV_BUTTON
    je button
    cmp eax, EV_KEY
    jne wait_event
    // A key: only presses that typed one byte count.
    cmp byte ptr [rip + event + EV_DOWN], 0
    je wait_event
    cmp byte ptr [rip + event + EV_TEXT_LEN], 1
    jne wait_event
    movzx eax, byte ptr [rip + event + EV_TEXT]
    or eax, 0x20                # either case
    cmp eax, 'q'
    je quit
    cmp eax, 'b'
    jne wait_event
    // The next place along the bottom: 8 to a row, 2 rows, then over.
    mov eax, r13d
    and eax, 15
    mov ecx, eax
    and ecx, 7
    imul ecx, ecx, 28
    add ecx, 8
    shr eax, 3
    imul eax, eax, 28
    add eax, 96
    mov edx, 0xff2a6fdb         # blue
    jmp draw_box

button:
    cmp byte ptr [rip + event + EV_DOWN], 0
    je wait_event
    movsx ecx, word ptr [rip + event + EV_X]
    movsx eax, word ptr [rip + event + EV_Y]
    sub ecx, 6
    sub eax, 6
    mov edx, 0xfff08a24         # orange
draw_box:
    // box: RECT x, y, 12, 12, colour
    mov word ptr [rip + box + 1], cx
    mov word ptr [rip + box + 3], ax
    mov dword ptr [rip + box + 9], edx
    mov eax, SYS_WIN_DRAW
    mov rdi, r12
    lea rsi, [rip + box]
    mov edx, box_end - box
    int 0x80
    cmp rax, 1
    jne fail5
    inc r13
    jmp wait_event

redraw:
    call scene
    cmp rax, 5
    jne fail2
    jmp wait_event

quit:
    mov eax, SYS_WIN_DESTROY
    mov rdi, r12
    xor esi, esi
    xor edx, edx
    int 0x80
    test rax, rax
    jnz fail6

    // "paint drew N boxes\n"
    lea rbx, [rip + drew]
    call print
    mov eax, r13d
    xor edx, edx
    mov ecx, 10
    div ecx
    test eax, eax
    jz ones
    add eax, '0'
    call putc
ones:
    lea eax, [rdx + '0']
    call putc
    lea rbx, [rip + boxes]
    call print
    wolf_exit 0

// The whole scene, in one list: RAX = commands drawn.
scene:
    mov eax, SYS_WIN_DRAW
    mov rdi, r12
    lea rsi, [rip + scene_list]
    mov edx, scene_end - scene_list
    int 0x80
    ret

// Print the NUL-ended text at RBX.
print:
    movzx eax, byte ptr [rbx]
    test eax, eax
    jz printed
    call putc
    inc rbx
    jmp print
printed:
    ret

// Print the byte in EAX.
putc:
    push rdx
    mov edi, eax
    xor esi, esi
    mov eax, SYS_PUTC
    int 0x80
    pop rdx
    ret

fail1: wolf_exit 1
fail2: wolf_exit 2
fail3: wolf_exit 3
fail4: wolf_exit 4
fail5: wolf_exit 5
fail6: wolf_exit 6

.section .data
title:
    .ascii "Paint"
title_end:
scene_list:
    gfx_clear 0xff1d2230
    gfx_rect 0, 0, WIDTH, 22, 0xff2b3245
    gfx_text 8, 8, 0xfff2f2f2, 1, "Click or B for a box; Q quits"
    gfx_line 0, 22, WIDTH-1, 22, 0xff5a6480
    gfx_text 8, 40, 0x80ffffff, 2, "Ring 3"
scene_end:
box:
    gfx_rect 0, 0, 12, 12, 0
box_end:
event:
    .zero 16
drew:
    .asciz "paint drew "
boxes:
    .asciz " boxes\n"
