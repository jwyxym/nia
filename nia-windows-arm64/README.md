# Windows ARM64 source-built compiler experiment

Migrated from jwyxym/jwyxym. Unlike the original v0.3.0 release experiment,
this workflow builds the compiler from this commit on Linux with LLVM 23.1,
cross-compiles Windows ARM64 and x64 COFF objects and pure Nia executables,
then downloads those exact artifacts on a native `windows-11-arm` runner.

Each target independently attempts:

1. Nia C ABI exports -> all native objects -> MSVC static `.lib` -> C `.exe` -> execution.
2. Nia freestanding `.exe` -> execution.

C linking has a default CRT case using `--builtin-runtime host` and a CRT-free
Win32-entry case using self-contained objects. The CRT case verifies integer
calls plus 8192-byte copy, overlapping move, and fill operations. No forced
multiple definitions are used. A separate native package workflow builds LLVM,
Nia and nia-lsp for ARM64, produces a checksummed ZIP and invokes its installed
compiler against the same native smoke cases.
PE machine checks distinguish native ARM64 (`0xAA64`) from x64 (`0x8664`)
emulation. Runtime checks require exit code zero and an explicit success marker.
Every executable has a 30-second runtime timeout. Compilation failures block
only dependent steps; both Nia compilation commands still run.

Compiler logs and commit/target-bound manifests travel with the artifacts.
Any failed or blocked case makes the corresponding execution job fail.
No `cargo test` or `cargo fmt` is run by this workflow. `cargo check` validates
Rust and `cargo build` produces the compiler necessary for this experiment.
The existing unrelated correctness workflows are not dispatched.

This is a smoke test, not a complete ABI or standard-library conformance suite.
Windows ARM64 variadic extern declarations remain explicitly unsupported.
