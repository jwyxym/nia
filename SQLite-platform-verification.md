# 实际 SQLite 普通依赖、多平台及交叉构建验证

## 范围

使用原 `sqlite_nia` 的五份源码字节快照：Nia wrapper、FFI、Rust staticlib 源码、Cargo manifest/lock。快照校验值与来源记录在 [样例 README](examples/build/sqlite-dependency/README.md)。未修改原始库，也未更改其 `catch_unwind` 或 release panic=unwind 策略。

新的库侧 `build.nia` 使用 Cargo、typed output directory 和 native archive export。消费者只有普通 manifest path dependency，没有 `build.nia`，不复制链接参数。测试覆盖真实 bundled SQLite，而非替代实现或只调用版本号。

## 已确认结果

| 平台 | Nia 编译 | SQLite/Rust 原生归档 | 最终链接 | 数据库运行 |
|---|---|---|---|---|
| macOS ARM64 | 通过 | 通过 | 通过 | **通过** |
| Linux x86_64 | 通过 | 通过 | 通过 | **失败：signal 4** |
| Linux x86_64 → AArch64 | host 编译器通过 | 交叉归档通过 | AArch64 static PIE 通过 | **QEMU 失败：signal 5** |
| Windows x86_64 | 通过 | 通过 | **失败：缺少 CRT/系统符号** | 未进入 |

### macOS ARM64

[Actions 48927893327](https://github.com/jwyxym/nia/actions/runs/48927893327)，提交 `32020fccbd74e239386a73e8a6378b8e41c24d59`，artifact `sqlite-dependency-macos-arm64` 的 `result.txt` 记录 `result=passed`。

通过内容：首次构建、重复构建、执行消费者、fresh/warm dry-run，归档唯一性与无消费者构建脚本检查。程序执行真实内存库建表、预处理参数绑定（整数/文本/Blob/浮点/Null）、查询、事务回滚及提交、错误码和资源生命周期检查。

验证暴露并修复了 Darwin `-l` 参数编码问题：`-lSystem` 必须为单个参数。通用修复在功能分支提交 `16d7cc9`，`cargo check -p nia-linker` 通过。样例显式通过 `xcrun` 配置探针获取 SDK root，再通过库导出传递 `-syslibroot`。

### Linux 双架构：构建和链接成功不等于运行成功

[Actions 48927893277](https://github.com/jwyxym/nia/actions/runs/48927893277) 已证明 host/cross 的首次与重复构建成功，且 cross 的 `file` 证据确认为 AArch64 static PIE。两者实际执行失败。

[诊断 Actions 48928887947](https://github.com/jwyxym/nia/actions/runs/48928887947)，提交 `fffa18d`，artifact `sqlite-linux-cross-false` / `sqlite-linux-cross-true` 的 `elf-startup.log` 进一步确认：

- x86_64 有 `R_X86_64_IRELATIVE`（37）重定位；
- AArch64 有 `R_AARCH64_IRELATIVE`（1032）重定位；
- 两者均有 `PT_TLS` 段。

现有 `lib/runtime/start/freestanding/linux/relocate.nia` 的 `requireRelative` 仅接受本架构 RELATIVE 重定位，其余直接 trap。`startup.nia` 在构造 `process::Init` 和进入用户 main 前执行这个 relocator。因此实际产物已经满足该启动拒绝条件，与观测到的信号一致。没有采集 PC/backtrace，不能把信号描述为逐指令调试定位。

此外，现有 `process::Init` 只是参数与环境视图，不会完成 libc/TLS/IFUNC/constructors 初始化。Nia 当前 manifest runtime 仅提供 `freestanding` / `bare`；单纯链接 libc、改成动态链接、传 argc/argv/envp 或禁用 Rust unwind，都不是正确 hosted startup 的替代。

这应作为独立的 hosted libc runtime 能力设计，而非通过修改 SQLite 或 freestanding 检查让测试假绿。本次未实施该大型 runtime 扩展。

### Windows x86_64

[Actions 48927893327](https://github.com/jwyxym/nia/actions/runs/48927893327)，artifact `sqlite-dependency-windows-x64` 的 `fresh-build.log` 确认 Cargo 原生归档成功，最终链接缺少 `__CxxFrameHandler3`、`malloc/free`、`WakeByAddressSingle/All`、`WaitOnAddress` 等 CRT/系统符号。

Nia 自带的 Windows import 描述只覆盖自身 freestanding runtime 使用的符号，不是完整 Windows SDK/CRT。库侧声明六个系统库不足以覆盖 Rust std 后端；完整接入还需匹配的 SDK/CRT 链接和启动生命周期设计。本次不使用 CRT stub alias 绕过初始化，也不宣称数据库运行成功。

## 已修复的验证环境问题

- helper 返回字符串需要静态存储：提取为顶层 static。
- 样例在 Nia Cargo workspace 内导致 Cargo 拒绝独立 crate：复制到仓库外临时目录，保持源快照不变。
- Windows staged Cargo 路径过长：使用短路径隔离目录。
- Linux static link 不可直接使用 `gcc_s`：样例改为静态 GCC unwind 库和显式目标库搜索路径。
- Windows/macOS/Linux 工具链分别精确缓存；不会跨宿主平台错误复用。首次构建已成功保存各平台缓存。

## 最终复核

[最终四平台运行 48928887965](https://github.com/jwyxym/nia/actions/runs/48928887965) 已全部结束：macOS ARM64 成功；Linux x64/AArch64 仍为相同启动失败；Windows 仍为相同 CRT/系统符号链接失败。该轮复用了各宿主 LLVM 缓存，没有重新编译 LLVM。验证提交 `fffa18d`，后续仅修改本报告与 PR 说明。

## 后续建议

1. 为 Linux 设计显式 libc-hosted runtime，正确处理目标 CRT、TLS、IFUNC、libc init 与退出；保持 freestanding 默认和语言错误语义不变。
2. 明确 Windows Rust std 所需 SDK/CRT 与启动约定，再进行数据库运行验证。
3. macOS 结果仅覆盖 ARM64；macOS Intel、Windows ARM64、Android、musl 尚未测试。
4. cross SDK 路径当前针对 Ubuntu 24.04 / GCC 13，是验证 fixture，不是通用 SDK 发现方案。

## 本地约束

本地仅执行允许的 `cargo check` 与静态检查，没有运行本地 `cargo build/test/fmt`。compiler build、Cargo 原生构建、消费者执行和 QEMU 均在用户授权的 GitHub Actions 中完成。所有提交仅在功能/验证分支，未修改或推送 `main`。
