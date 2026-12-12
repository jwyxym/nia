# feat(build): dependency-owned native archive exports

## 背景与目标

允许 Nia 库在自己的 `build.nia` 中构建并导出原生静态库。使用方只需在 `nia.toml` 中声明普通依赖，随后运行 `nia build`，无需应用侧 `build.nia`、Shell 接线或复制链接参数。

这项修改扩展 Nia 构建系统，不修改语言语法、类型系统或代码生成规则，也不对 SQLite、Rust 或 Cargo 做专用识别。未引入 `[[native]]` 清单字段。

## 分支

- 功能分支：`feat/dependency-build-exports`
- GitHub Actions 验证分支：`ci/dependency-build-exports`，从功能分支创建并合入后续修复。
- 基础分支：`main`

功能 PR 推荐使用功能分支；验证分支额外包含专用 Actions 工作流和验证脚本。

## 修改内容

### 1. 库侧原生产物导出 API

新增 `NativeArchiveOptions` 和 `Build::exportNativeArchive`。库声明原生构建命令，再导出归档及其 producer：

```nia
let producer = b.addExternalCommandStep("native-build", command).?;
_ = b.exportNativeArchive("native-export",
    build::NativeArchiveOptions::init(.init("native/libbridge.a"), producer)
).?;
```

选项支持目标平台、系统库、库搜索路径和额外链接参数。目标默认来自消费该库的 artifact target，而非配置脚本的 host target。

### 2. 自动接入普通依赖

依赖构建脚本独立配置，显式导出和其前置步骤随后合并到应用最终执行图：

- 使用消费者已经解析的依赖图，不重新解析依赖自己的锁文件。
- 传递普通依赖；开发依赖只进入 test artifact；build-only 依赖不自动成为应用链接输入。
- 每个实际物理来源、包身份与目标平台只配置一次，避免菱形引用重复构建同一个归档。
- 重映射包、模块、产物、action、step 和 typed logical paths，隔离各依赖输出。
- 不自动执行依赖的无关默认步骤、应用或测试。
- 从消费者选择的构建步骤建立 producer → export → link 的调度关系。

### 3. 显式计划类型与校验

新增 `NativeArchive` action（声明，无直接工作），不伪造 Nia compiler artifact。冻结计划时验证归档真实 producer、祖先依赖、目标一致性和输出所有权。

新增 `ResolvedDependency` 包来源，用于表示传递依赖。同步 LSP 对已配置计划的只读路径解析，不通过网络重新解析依赖。

原生归档按稳定拓扑顺序传入链接器，依赖者位于其所需静态库之前，避免菱形图 DFS 的过早输出问题。

### 4. 目录输出和 Cargo 接入基础

新增 `CommandArgument::buildOutputDirectory`，对应 typed directory output。可将其作为 Cargo `--target-dir` 参数，随后导出目录中的归档。

- 仅允许不缓存的外部命令声明目录输出。
- 命令必须创建该目录，且不允许把目录输出作为 stdin。
- 沿用 typed staged-output transaction，成功后再发布。
- 每次是新的 staging directory；当前不保留 Cargo incremental 目录。

### 5. 链接、缓存和观察边界

- 链接前读取并 fingerprint 原生归档的实际内容。
- 系统库和原始链接参数沿用链接器的保守缓存限制，不为提高命中率绕过现有规则。
- 含原生输入的 dry-run 保守报告不可缓存，不打开尚未生成的归档，也不运行已声明的原生构建命令。
- 依赖脚本在根 configure cache 命中时仍重新配置；其配置结果不冒充根包的相对路径 observation。
- build runner key 加入脚本所属包源码 fingerprint，覆盖本包 helper module 的修改。
- build-plan magic 从 `NIA-PLN\x05` 经 native exports 的 `\x06` 更新至 hosted runtime 的 `NIA-PLN\x07`，拒绝混用旧格式；整个工具链 protocol epoch 仍为 4，编译器与 std 资源需配套更新。

## 样例及验证设计

`examples/build/native-dependency/` 包含一个无第三方下载的 Rust `no_std staticlib` 桥接库，以及直接、传递、菱形依赖三个消费者。消费者均没有 `build.nia`，通过普通 manifest path dependency 接入。

桥接库直接调用 host `rustc`，声明精确文件输出，并检查 host/target 一致性；此样例不声称支持交叉构建。

验证分支提供：

- Ubuntu 24.04 / Linux x64；
- LLVM 23.1.2 静态构建及精确缓存；
- 编译新版 `nia`，复制仓库资源原始 manifest 后进行 portable staging；
- 三种消费者的 fresh build、repeat build、`run-consumer`；
- fresh/warm dry-run 前后原生产物内容与时间戳不变；
- 验证消费者不存在构建脚本并检查原生归档产生；
- 上传阶段日志和验证证据。

## 实际验证状态

- [x] `cargo check -p nia-build-plan -p nia-toolchain -p nia-compat` 通过。
- [x] `git diff --check` 通过。
- [x] 验证脚本通过 PowerShell AST 静态解析。
- [x] 已创建并推送两个新分支；没有推送或修改 `main`。
- [x] Linux x64 完整 release 编译与三个消费者端到端样例验证通过：[Actions run 48777963112](https://github.com/jwyxym/nia/actions/runs/48777963112)，验证提交 `f6c8a3f19e75fa0d6275a238f00130a09a2787f1`。
- [x] direct / transitive / diamond 的 fresh、repeat、run、fresh/warm dry-run 及单份桥接归档断言均通过。

首次 Actions 的 Rust release 编译成功，但样例配置发现 `resolveArtifactTarget` 的模块可见性错误；功能提交 `8b5ebc7` 将 helper 限定为标准库内部可见后，上述运行全绿。验证证据已上传为 `nia-native-dependency-linux-x64-evidence` artifact。本文档的后续提交仅更新验证记录，不改变已验证的源码和脚本。

### 可复核入口

- [功能分支](https://github.com/jwyxym/nia/tree/feat/dependency-build-exports)
- [Actions 验证分支](https://github.com/jwyxym/nia/tree/ci/dependency-build-exports)
- [该分支的 Actions 运行记录](https://github.com/jwyxym/nia/actions/workflows/native-dependency.yml?query=branch%3Aci%2Fdependency-build-exports)

首次运行需要从源码构建 LLVM，后续使用同一精确缓存。等待该步骤不等于 Nia 编译或样例验证已成功。追加提交可能替换尚未启动的 pending 运行；应检查最新提交对应的运行结果，而不是仅查看早期提交。

CI 额外断言三个消费者均恰好产生一份桥接归档，以覆盖同一物理包经过不同依赖 alias 的去重。

本地尝试 `cargo check -p nia-build -p nia-cli`，在 `nia-llvm` / `llvm-sys` 依赖阶段因缺少 LLVM 23 的 `llvm-config` 而失败；该次本地检查不能证明完整集成代码可编译，完整编译证据来自上述成功的 Linux CI。本地未运行 `cargo build`、`cargo test` 或 `cargo fmt`。Actions 中只运行 compiler build 和样例接入验证，不运行 Rust test/format suites。

## 已知限制与评审重点

- 真实 SQLite 完整矩阵已全绿：[Actions 48937646982](https://github.com/jwyxym/nia/actions/runs/48937646982)，验证提交 `493c673`。Linux x64、Linux→AArch64/QEMU、Windows x64、macOS ARM64 均通过原生构建、最终链接、数据库操作和 dry-run 验证。完整证据见 [SQLite 平台验证报告](SQLite-platform-verification.md)。
- 为修复实际运行失败，新增显式 `runtime="libc"`：Linux 使用目标 GNU CRT，Windows 使用官方 MSVC mainCRTStartup，保持 freestanding 默认不变。Windows 库侧导出完整 SDK/动态 CRT。未伪造初始化符号、未修改 SQLite Rust unwind。hosted 最终链接缓存暂时保守禁用；Android、musl 和其余架构尚未验证。
- 导出步骤实际引用的 Local 子包若不对应某个已解析 manifest package root，当前明确报错，不把外部目录伪装为合法依赖来源。
- 库搜索路径/原始参数按声明传入，不自动推断 SDK 或 Rust system libraries，也不自动解析 Cargo 输出。
- 构建依赖程序以用户权限运行；typed argv 和输出事务不等于操作系统沙箱。
- `--list`/`--dry-run` 不执行已声明的原生 action，但沿用现有语义，显式配置 probe 仍可能运行。
- 独立依赖 runner 的性能、包源码 fingerprint 导致的保守失效、复杂 host-tool 原生依赖和完整跨平台行为需要继续评审。

## 建议 PR 标题

`feat(build): propagate dependency-owned native archive exports`
