# Native archive through an ordinary package dependency

This example links a single-file Rust `no_std` static library through Nia package
metadata. No third-party download, Cargo project, registry dependency, C compiler,
or custom consumer build script is needed.

## Package graph

- [consumer](consumer/nia.toml): directly depends on `bridge` through an ordinary
  `[dependencies]` path entry and calls the exported C ABI symbol.
- [transitive](transitive/nia.toml): depends only on `relay`; the relay calls
  `bridge`. The final executable must still receive the native archive.
- [diamond](diamond/nia.toml): depends on both `bridge` and `relay`, with `relay`
  depending on the same `bridge` package. This checks the shared dependency path.
- [relay](relay/lib/root.nia): a normal Nia library with no build script.
- [bridge](bridge/nia.toml): a Nia library declaring the C ABI function in
  [its library root](bridge/lib/root.nia). Its [build script](bridge/build.nia)
  exports the archive produced from [one Rust source file](bridge/bridge.rs).

All three consumers intentionally have **no `build.nia`**. They do not declare
native archives, link arguments, or system libraries themselves. Each executable
checks the returned sum and exits with status 0 on success and nonzero on failure.

## Native producer contract

The dependency build script invokes the installed `rustc` directly:

```text
rustc --crate-name native_bridge --crate-type staticlib --edition 2021 -C panic=abort -C opt-level=3 <package-input>/bridge.rs -o <build-output>/native-bridge.lib
```

On Linux and macOS the output filename is `native-bridge.a` instead. The `-o`
argument uses `CommandArgument::buildOutput` with that exact archive path: it is a
**File** output, not a directory or a Cargo target directory. The source uses
`CommandArgument::packageInput`, so it is an explicit producer input.

`NativeArchiveOptions::init(path, producer)` exports the file with its producer
edge, and `.withTarget(b.artifactTarget())` records the invocation's artifact
target. No Rust `std` or native system-library metadata is added. The Rust source
uses `#![no_std]`, provides the required looping `#[panic_handler]`, and uses
`wrapping_add` to avoid arithmetic panic paths. Panic abort and optimization keep
this tiny add function independent of unwinding/personality support. No
`rust_eh_personality` shim or unwinding library is part of this example.

The script rejects `artifactTarget != hostTarget` **before** registering the
producer. There is intentionally no `--target`: `rustc` uses its host default.
Use a Rust toolchain whose default host ABI matches the Nia host target (for
example MSVC Rust, not GNU Rust, for Nia's Windows MSVC host). Linux, Windows and
macOS therefore use their installed host toolchain, without maintaining a Nia to
Rust cross-target mapping. Cross-compilation is deliberately unsupported.

The external command inherits the environment so installed Rust/rustup works on
all three systems. It keeps the default uncacheable command policy; no claim is
made that undeclared rustup state or inherited environment is safely cached.

## Run locally or in CI

Prerequisites: an already-built `nia` on `PATH`, its matching Nia libraries and
LLVM/linker setup, and an installed host `rustc` on `PATH`. No Rust commands are
needed to prepare this example: Nia runs the producer itself. After the CI job
has provisioned those toolchains, run from the repository root:

```sh
(cd examples/build/native-dependency/consumer && nia build consumer && nia build run-consumer)
(cd examples/build/native-dependency/transitive && nia build consumer && nia build run-consumer)
(cd examples/build/native-dependency/diamond && nia build consumer && nia build run-consumer)
```

Equivalent PowerShell commands:

```powershell
Push-Location examples/build/native-dependency/consumer
nia build consumer
if ($LASTEXITCODE -ne 0) { throw "direct build failed" }
nia build run-consumer
if ($LASTEXITCODE -ne 0) { throw "direct run failed" }
Pop-Location

Push-Location examples/build/native-dependency/transitive
nia build consumer
if ($LASTEXITCODE -ne 0) { throw "transitive build failed" }
nia build run-consumer
if ($LASTEXITCODE -ne 0) { throw "transitive run failed" }
Pop-Location

Push-Location examples/build/native-dependency/diamond
nia build consumer
if ($LASTEXITCODE -ne 0) { throw "diamond build failed" }
nia build run-consumer
if ($LASTEXITCODE -ne 0) { throw "diamond run failed" }
Pop-Location
```

Run the commands in each maintained host CI job (Linux, Windows, macOS), not a
cross-target job. A successful build alone is not the full check: every
`run-consumer` must also return status 0. The transitive case is particularly
important because its manifest does not directly mention `bridge`.

## Validation status

This example was source-reviewed against existing Nia manifest, build API and C
ABI examples. It has **not been built or run on this machine**, where the required
LLVM setup is unavailable. No `rustc`, `cargo build`, `cargo fmt`, or `cargo test`
was executed while adding it. The CI commands above still need to validate native
production, archive propagation, linking, and executable exit status on all three
host platforms; this README does not claim those checks have already passed.
