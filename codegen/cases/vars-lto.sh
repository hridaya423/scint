#!/bin/bash
# vars-lto.sh: vars.sh for a program with LTO and all debug info, not optimized, so that every variable must be there. Needs gdb.
export FILL_VARS=1 # what we write for optimized code, although such crates go to LLVM for now
FILL_LTO=1 bash "$(dirname "$0")/vars.sh" '--release --config profile.release.debug=2 --config profile.release.lto="fat" --config profile.release.opt-level=0'
