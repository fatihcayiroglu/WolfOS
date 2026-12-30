# ADR-0556: Finding words in WolfTerminal

Status: accepted.

## Context

WolfTerminal keeps 4096 older lines (ADR-0550), and nothing but looking through them
said where a word is.

## Decision

- **Ctrl, Shift and F** begin. A bar over the last line shows what is typed, which
  place it is, from the newest on, and how many there are; it is over the first line
  where the word itself is in the last.
- Each letter goes on from the place where one is. **Enter or the up arrow** goes to an
  older one, **Shift with Enter or the down arrow** to a newer one, and after the last
  comes the first again.
- The place is chosen as with the mouse (ADR-0553): Ctrl+C copies it, and after Escape
  it is still chosen.
- Capital and small letters are the same, and so are the four Turkish i. A word is
  looked for within one line of the window.
- Neither the shell nor a program gets what is typed meanwhile.

## Evidence

- Host tests: older lines and the grid, wide letters, Turkish letters, going round both
  ways, a word that goes on or is not there; on the desktop with keys, what is seen and
  copied, and that the shell's line stays.

## Limits

- What a line that is too long goes on with in the next is not joined to it.
- No mouse for it, and no search by patterns.
