#!/bin/sh
# A QEMU whose TCG emulates x2APIC (9.0 and later; Ubuntu 24.04 has 8.2),
# for the x2APIC handover test of the desktop (ADR-0601). Built from QEMU's
# own release tag on its GitHub mirror, x86_64 system emulator only, into
# $1 (default ~/qemu-x2apic); the binary is $1/bin/qemu-system-x86_64.
# Nothing is installed system-wide.
set -eu
PREFIX=${1:-$HOME/qemu-x2apic}
VERSION=v9.2.0
if [ -x "$PREFIX/bin/qemu-system-x86_64" ]; then
    "$PREFIX/bin/qemu-system-x86_64" --version | head -1
    exit 0
fi
WORK=$(mktemp -d)
git clone -q --depth 1 -b "$VERSION" https://github.com/qemu/qemu "$WORK/src"
# The three libraries the build fetches, from the same project's mirror.
for wrap in keycodemapdb berkeley-softfloat-3 berkeley-testfloat-3; do
    sed -i 's#https://gitlab.com/qemu-project/#https://github.com/qemu/#' "$WORK/src/subprojects/$wrap.wrap"
done
mkdir "$WORK/build"
cd "$WORK/build"
../src/configure --prefix="$PREFIX" --target-list=x86_64-softmmu --disable-docs --disable-werror \
    --disable-gtk --disable-sdl --disable-vnc --disable-spice --disable-opengl --disable-virglrenderer \
    --disable-libusb --disable-usb-redir --disable-tools --disable-guest-agent --disable-rust --disable-slirp
ninja -j"$(nproc)" qemu-system-x86_64
mkdir -p "$PREFIX/bin"
cp qemu-system-x86_64 "$PREFIX/bin/"
"$PREFIX/bin/qemu-system-x86_64" --version | head -1
