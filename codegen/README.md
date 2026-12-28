# Scint's code generator

Makes machine code for unoptimized crates in place of LLVM. rustc loads it as a library that
`toolchain/dist-opt/build-generator.sh` builds with the compiler it ships with. `cases/` holds its test programs.
`SCINT_CODEGEN=0` turns it off.
