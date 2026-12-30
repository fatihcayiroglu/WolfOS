#!/bin/sh
# Both build it, and build nothing when there is nothing to do.
set -e
cd build
make > make.said
make >> make.said
ninja > ninja.said
ninja >> ninja.said
