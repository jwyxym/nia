# Real SQLite through an ordinary dependency

This isolated fixture snapshots the real `sqlite_nia` wrapper and bundled SQLite
Rust backend, rather than a no-std arithmetic stand-in. The consumer has **no
build.nia**: its ordinary `[dependencies]` path entry must propagate the native
archive, producer edge, target and system-library metadata to the executable.
Both Nia manifests explicitly require `protocol-epoch = 4`.

## Source snapshot identity

Exactly these five files were copied byte-for-byte from the local source tree
`E:/github/nia/sqlite_nia` on 2026-12-11; no original library file was modified:

| Snapshot file (under sqlite_nia/) | SHA-256 |
| --- | --- |
| `lib/root.nia` | `3e3ca5d40e172afe4a8dc4582312f8a311225619434b53820f7973a6dfee7408` |
| `lib/ffi.nia` | `d7b5129ff2d7d13419f728fcc090e1cc6780ffc9c8655cdada524042d0e3bd38` |
| `native/src/lib.rs` | `213e06bf586e986f0ce87acd592af127e89955fbe1c2b8dc2fb1b45f2e050cd8` |
| `native/Cargo.toml` | `3083261f1277d9c32fcfda0bc89a84f4319a79311c5d3c685aac95d8b5f4bd3f` |
| `native/Cargo.lock` | `dc6826c9e2be4a42548a03b8c78bc7156487895ab76482c0135180acfcbe2f49` |

This records a local working-tree snapshot, **not an upstream commit identity or
license/provenance audit**. The original manifest, build script, tests, header,
`target/` and `build/` were not copied. The two Nia manifests, dependency build
script, consumer and this README are new. Cargo.lock pins `libsqlite3-sys 0.35.0`
with `bundled`, plus its build dependencies. SQLite's bundled C source is obtained
through that crate, not copied from an existing build output. Rust source is an
unchanged snapshot, including explicit short local types, tabs, and
`panic = "unwind"` required by its `catch_unwind` ABI boundaries.

## Producer and target contract

The dependency build script exports one native archive using
`exportNativeArchive(NativeArchiveOptions::init(path, producer).withTarget(...))`.
The producer runs this argument vector (not a shell command):

```text
cargo build --locked --release --manifest-path <package-input>/native/Cargo.toml --target <cargo-triple> --target-dir <typed-build-output-directory>/cargo
```

`--target-dir` uses `CommandArgument::buildOutputDirectory(.init("cargo"))`, not a
literal directory or a File output. The exported archive is exactly
`cargo/<triple>/release/libsqlite_nia_native.a` (Windows:
`cargo/<triple>/release/sqlite_nia_native.lib`) beneath the dependency's Nia build
output root. The command keeps `search()`'s **Uncacheable** policy and inherited
environment: registry/toolchain state, the lockfile, the source tree and native
compiler configuration are not claimed as exhaustively declared cache inputs.
Cargo may download locked crates; this fixture is isolated, not offline-vendored.

| Nia artifact target | Explicit Cargo target |
| --- | --- |
| `x86_64-unknown-linux` | `x86_64-unknown-linux-gnu` |
| `aarch64-unknown-linux` | `aarch64-unknown-linux-gnu` |
| `x86_64-pc-windows-msvc` | `x86_64-pc-windows-msvc` |
| `aarch64-pc-windows-msvc` | `aarch64-pc-windows-msvc` |
| `x86_64-apple-macos` | `x86_64-apple-darwin` |
| `aarch64-apple-macos` | `aarch64-apple-darwin` |

The artifact target, never host default, selects both Cargo's target and archive
path. Unsupported names fail validation. This mapping does not install targets
or guarantee that every listed target has a working native C compiler/SDK.

## System-library and SDK risks

The archive includes Rust std and real SQLite C code; it is not freestanding.
Declared Linux libraries are `dl,pthread,m,rt,util,c,gcc_eh,gcc`: the first five cover
Rust std/SQLite native use, with libc and the unwinder explicit because the
snapshot retains unwind support. Names and library availability depend on the
actual Rust/GNU SDK; modern glibc merging some libraries does not make an older
sysroot compatible. No musl mapping is supplied.

Windows additionally declares dynamic `ucrt,vcruntime,msvcrt` and
`synchronization`. The library probes the target MSVC `LIB` environment and exports
full SDK/CRT archive paths, not just `/DEFAULTLIB` names that could select Nia's
minimal builtin import stubs. A matching MSVC SDK/UCRT/VCRuntime environment must
be provisioned. The consumer selects `runtime = "libc"`, using official
`mainCRTStartup` and a C ABI main trampoline; no fake CRT aliases are supplied.

macOS declares `System,resolv,iconv`; a compatible Apple SDK and deployment target
remain necessary. Nia's bundled libSystem stub is not a complete Rust std SDK.
The library obtains the SDK root with a recorded `xcrun` probe and exports it.
SDK names and target mappings alone are not proof of runtime compatibility.

For Linux-host to aarch64 cross builds only, this fixture explicitly exports
`/usr/aarch64-linux-gnu/lib` and `/usr/lib/gcc-cross/aarch64-linux-gnu/13` as library
paths. These are **Ubuntu 24.04/GCC 13 fixture-specific SDK paths**, not portable
SDK discovery. Provision `gcc-aarch64-linux-gnu`, the Rust aarch64 GNU target and
appropriate `CC_aarch64_unknown_linux_gnu` / Cargo linker configuration before
building. Other distributions must adapt the fixture paths. Do not run a foreign
binary directly: use an aarch64 machine or QEMU with its matching sysroot.

## Consumer checks and manual validation

The main program opens real in-memory SQLite databases and checks create,
prepared text/blob/float/NULL/int bindings, inserted row id and changes, query
values and row completion, rollback and commit, busy-close ownership,
NoRow/InvalidColumn/BufferTooSmall/Closed errors, malformed SQL and error text.
There is no std::test dependency. Helpers return `sqlite_nia::Error!()` and main
catches failures: exit 1 = values, 2 = transactions, 3 = errors; success = 0.
Resources have deferred fallback cleanup and explicitly checked normal teardown.

On Linux and Windows, add `runtime = "libc"` to the `[[executable]]` entry
before building: Rust std requires hosted CRT initialization, not Nia's default
freestanding startup. The CI verifier applies this explicit manifest setting to
the isolated consumer without adding a build script. Linux resolves the matching
GNU target compiler (`NIA_TARGET_CC` can select it explicitly) and uses its CRT.

With a matching built Nia installation, Cargo, Rust target, C compiler and SDK
already provisioned, commands to run manually from `consumer/` are:

```sh
nia build consumer
nia build run-consumer
# Cross compilation (execution must be handled separately):
nia build consumer --target aarch64-unknown-linux
```

Actual CI evidence and remaining platform limitations are tracked in
[the platform report](../../../SQLite-platform-verification.md). Local validation
is limited to `cargo check` and static checks; compiler builds, native builds and
SQLite execution are performed in authorized GitHub Actions runs. Linux x64 and
Linux-to-AArch64 hosted execution passed in run 48937647077; the complete platform
matrix must also pass before declaring cross-platform support complete.
