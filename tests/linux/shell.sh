#!/bin/sh
# What a shell does with programs, in a file to compare with Linux' own.
exec > shell.said 2>&1
cat poem | wc -l
for n in 1 2 3; do echo "line $n"; done | cat | wc -c
( echo one; echo two ) > both
cat both >> twice; cat both >> twice
wc -l < twice
x=$(cat twice | wc -c)
echo "x=$x"
nothing-here || echo "status $?"
cat <<EOF | head -n 2
here
there
nowhere
gone
EOF
if [ -d /bin ] && [ ! -e /nowhere ]; then echo tests; fi
sh -c 'exit 5' &
wait $!
echo "waited $?"
sh -c 'kill -TERM $$'
echo "ended $?"
trap 'echo bye' EXIT
rm both twice
