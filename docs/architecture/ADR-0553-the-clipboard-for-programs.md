# ADR-0553: The clipboard for programs

Status: accepted.

## Context

The desktop had one clipboard (ADR-0454), but only its own windows could use it.
Windows programs had one of their own that ended with the process (ADR-0518), and
in WolfBrowser nothing could be copied or pasted.

What a person copies can be a passphrase or a recovery key. On many systems every
program can read it at any time.

## Decision

- **A program gets the text only where the person pastes**, and that text alone:
  they pressed Ctrl+V or Shift+Insert in its window. Once something else is on the
  clipboard they must do so again. Until then it learns only whether there is any.
- **A program puts a text there only after a key or a button in its window**, one
  text for what the person did since the clipboard last changed. So none can wait
  in the background and exchange an address that was copied.
- `CLIP_SET(window, text, at << 32 | length)` (101) and `CLIP_GET(window, buffer,
  at << 32 | room)` (102), 4096 bytes at once, are how. Who may is kept by window in
  `model/src/clipboard.rs`; a window that takes the place of another starts anew.
- It holds 32 KiB of UTF-8 in place of 1024 bytes. Of what programs give, lines end
  in one way and controls are left out. The place of an older text is overwritten.
- The C and Rust SDKs have `wolf_clip_copy`, `wolf_clip_paste`, `Window::copy` and
  `Window::paste`.
- **WolfBridge**: what a Windows program copies is the desktop's too, once it closes
  the clipboard; a picture, or more than fits, leaves no text there. At Ctrl+V and
  Shift+Insert the desktop's text takes the place of the program's, unless it is the
  one the program gave, whose other formats then stay.
- **WolfBrowser**: the mouse chooses words of a page, twice pressed one word, Shift
  with the arrows goes on, Ctrl+A chooses all. The text has the page's own lines, not
  those the window broke, and tabs between the cells of a table. What is written
  in fields and the address can be chosen in part, copied, cut and pasted; what is in
  a password field cannot be copied. A link is followed when the button is let go.
- **WolfTerminal**: the mouse chooses letters of what is shown, also of older lines
  when it is pulled over the window's edge; twice pressed a word. While something is
  chosen Ctrl+C copies it and does not reach the program; any key lets go of it, and
  Escape does only that. A line that went on in the next is copied as one.

## Evidence

- Host tests: who may read and write and when, also with windows that close and texts
  in parts; the calls with wrong places and lengths; three windows of the desktop;
  the C SDK; places, lines, tables and lists of pages; choosing in fields;
  letters of the terminal between its cells, in older lines and with the mouse.
- `scripts/qemu_desktop_windows_smoke.py`: a word copied in one Windows program is
  pasted in Notepad2, which is another process, in 64 and 32 bits.
- `scripts/browser_desktop_smoke.py`: words chosen with the mouse and the keys, and
  the address, arrive at a server through a form.

## Limits

- Text only. Pictures, HTML and files stay within one program.
- Pasting from a program's own menu gets what that program copied itself, not the
  desktop's text: the desktop cannot know what a menu says.
- A program with no window has no clipboard; WolfTerminal pastes for it, one line.
- What is chosen in WolfTerminal is places, not letters: if a program writes over
  them, the new ones are chosen.
- WolfEditor takes 8 KiB (ADR-0336) and the shell's line 120 bytes of a paste.
