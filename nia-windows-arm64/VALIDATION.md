# Windows ARM64 validation

## Host CRT and standalone programs

Run: https://github.com/jwyxym/nia/actions/runs/47615700556

Both target legs passed on a native Windows ARM64 runner:

- `aarch64-pc-windows-msvc`: native execution; executable PE machine `0xAA64`.
- `x86_64-pc-windows-msvc`: emulated execution; executable PE machine `0x8664`.

Each leg emitted self-contained and host-runtime objects, created MSVC static
libraries, linked a normal CRT C executable using the host-runtime library,
linked a CRT-free Win32 executable using the self-contained library, and ran a
freestanding Nia executable. All executions returned zero and their success
markers. The normal CRT case also verified 8192-byte copy, overlapping move,
and fill operations. No `/FORCE:MULTIPLE` was used.

## Native compiler distribution

Run: https://github.com/jwyxym/nia/actions/runs/47615429195

The native `windows-11-arm` job passed in 50m5s. It built pinned static LLVM
23.1.2 and LLD with native ARM64 MSVC, then checked and release-built `nia-cli`
and `nia-lsp` for `aarch64-pc-windows-msvc`. The packager checked ARM64 PE inputs,
created `nia-0.4.0-dev-windows-aarch64.zip` and `SHA256SUMS-windows-aarch64`,
unpacked the ZIP and invoked its compiler and language server. The installed
compiler emitted and ran native pure Nia, default-CRT C/Nia, and CRT-free C/Nia
programs. This first package smoke used the arithmetic-only fixture; the
separate run above covers memory operations.

Follow-up run: https://github.com/jwyxym/nia/actions/runs/47616447722

The follow-up passed in 8m12s using the saved ARM64 LLVM prefix. It checked and
rebuilt the current compiler/server, applied the expanded memory fixture, and
invoked the installed compiler from outside the checkout working directory.
The packaged compiler's default-CRT, CRT-free and pure Nia cases all passed.

Artifact: `nia-windows-aarch64-native-package` on the run page. This is an
experimental Actions artifact, not a formally published GitHub release.

## Scope

This is smoke coverage, not full ABI or standard-library conformance. Windows
ARM64 variadic extern declarations remain unsupported. Native ARM64 editor
coverage is not claimed. LLVM Host mode delegates memory routines only; other
compiler helpers remain supplied by Nia.
