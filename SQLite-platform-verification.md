# 实际 SQLite 普通依赖、多平台及交叉构建验证

## 最终结果：四项全部通过

[GitHub Actions 48937646982](https://github.com/jwyxym/nia/actions/runs/48937646982) 在提交 `493c67343573e4b5a8dd222ce2b811519d8eec38` 上完成，整体 conclusion 为 success。四个 artifact 均包含 `result.txt`，记录 `result=passed`、`consumer_build_script=absent` 和 `database=actual bundled SQLite`。

| 平台 | 原生归档 | 最终链接 | 实际数据库运行 | artifact |
|---|---|---|---|---|
| Linux x86_64 | 通过 | 通过 | **通过** | sqlite-dependency-linux-x64 |
| Linux x86_64 → AArch64 | 交叉构建通过 | AArch64 通过 | **QEMU 通过** | sqlite-dependency-linux-to-aarch64 |
| Windows x86_64 | 通过 | 通过 | **通过** | sqlite-dependency-windows-x64 |
| macOS ARM64 | 通过 | 通过 | **通过** | sqlite-dependency-macos-arm64 |

Linux 双架构另有独立全绿复核：[Actions 48937647077](https://github.com/jwyxym/nia/actions/runs/48937647077)。默认 freestanding 原生依赖 direct/transitive/diamond 样例也在 [回归 Actions 48939196334](https://github.com/jwyxym/nia/actions/runs/48939196334) 全部通过。完整平台与回归轮次均复用了 LLVM 缓存，没有重新编译 LLVM。

## 范围与验证内容

采用原 `sqlite_nia` 的五份字节快照：Nia wrapper、FFI、Rust staticlib 源码、Cargo manifest/lock。来源及 SHA-256 在 [样例 README](examples/build/sqlite-dependency/README.md)。最终再次核对五个哈希，全部与初始记录一致；没有修改原始库，也没有移除 `catch_unwind` 或改变 Rust release `panic="unwind"`。

库侧 `build.nia` 使用 Cargo、typed output directory 和 native archive export。消费者仅声明普通 manifest path dependency，没有 `build.nia`，也不复制系统链接参数。Linux/Windows 消费者通过 manifest 显式选择 `runtime="libc"`；CI 在隔离副本中写入这一声明，macOS 保持原启动方式。

每项验证包含：

- fresh dry-run 不生成 action outputs；
- 首次及重复构建成功、恰好一个原生归档；
- 执行真实内存 SQLite：建表、预处理绑定（整数/文本/Blob/浮点/Null）、查询、事务回滚/提交、错误码、资源生命周期检查；
- warm dry-run 不修改产物哈希和时间戳；
- cross 检查 ELF 架构并使用 QEMU 与目标 sysroot 执行。

## 实际修复

### Linux：显式 hosted libc 启动

早期运行在 x64 收到 signal 4、AArch64 收到 signal 5。诊断 [Actions 48928887947](https://github.com/jwyxym/nia/actions/runs/48928887947) 的 ELF 表确认存在 IRELATIVE 重定位及 PT_TLS，而默认 freestanding relocator 仅接受 RELATIVE。仅链接 libc 不会完成其初始化。

新增 `Runtime::Libc` / manifest `runtime="libc"` / CLI `--runtime libc`：

- 保持默认 freestanding 不变；
- 从匹配目标的 GCC 探测 CRT、sysroot、GCC runtime 和库搜索目录；跨目标不回退错误的宿主 GCC，可用 `NIA_TARGET_CC` 显式指定；
- CRT `_start` 负责 TLS、IFUNC、libc 初始化，再调用 Nia C ABI main trampoline；
- trampoline 构造原有 `process::Init`，调用用户 main，并把退出码返回 CRT，保留正常退出清理；
- 不调用 Nia freestanding 自重定位，不以关闭 trap 或修改 SQLite 行为解决；
- hosted 最终链接缓存暂时保守禁用，避免遗漏传递 SDK/CRT 输入导致错误复用。

功能分支实现提交 `2a81cdf`，退出码公开 accessor 重导出修正 `49801b1`。

### Windows：完整 SDK/动态 CRT 和官方启动

早期仅声明六个系统库，缺少 Rust std 的 CRT、同步 API 等符号。库侧现在通过配置探针记录 MSVC `LIB`，导出匹配目标的 SDK/UCRT/VC 搜索路径及完整 archive 路径，避免 Nia 最小 builtin import stubs 替代完整 SDK。

动态库包含 `ucrt,vcruntime,msvcrt,synchronization`。本机 SDK 检查确认 `synchronization.lib` 提供 WaitOnAddress/WakeByAddress 导入，不强制不存在的 APIset `.lib`。

仅补库后还暴露 CRT 初始化符号缺失，最终新增 Windows hosted runtime，使用官方 `mainCRTStartup` 与 C ABI main trampoline。没有添加 CRT 空 stub、伪造符号或 `/alternatename` 绕过初始化。功能分支提交 `5d05c0e`。最终真实 SQLite 数据库操作通过。

### macOS：Darwin 参数和完整 SDK

修正 Darwin 系统库参数为单参数 `-lSystem`，不是拆开的 `-l`, `System`。通用功能分支提交 `16d7cc9`。库侧通过配置探针调用 `xcrun` 发现完整 SDK，导出 `-syslibroot`，使用 System/resolv/iconv。最新完整矩阵回归通过。

### 验证环境

还修复了 helper 返回字符串生命周期、Cargo 误继承父 workspace、Windows staged path 超长、Linux static link unwind 库选择等问题。Rust 源码快照保持不变。

## 协议与兼容性

runtime codec 保留 Bare=0、Freestanding=1，新增 Libc=2；build plan magic 同步升级到 `NIA-PLN\\x07`，不混读旧计划。全局 protocol epoch 仍为 4。需要配套更新编译器与 std 资源。

## 仍需评审的边界

- 已实际覆盖的目标仅上表四项。Windows ARM64、macOS Intel、Android、musl 尚未验证，不因源码存在映射而宣称通过。
- hosted Linux 当前依赖 GNU SDK；缺失或目标不匹配明确报错，不自动安装或打包 libc。
- Windows 需要可用的匹配 SDK/MSVC 环境；测试使用动态 CRT，其他 CRT 组合没有运行证据。
- cross fixture 的显式库路径针对 Ubuntu 24.04 / GCC 13，不是通用 SDK 发现承诺。
- hosted 最终链接缓存保守禁用，正确性优先，完整 SDK 内容身份可另行完善。
- 更广的 hosted startup、不同 linkage 组合和退出钩子语义仍需独立评审；本轮证据证明当前真实 SQLite 场景，不代表所有 C/C++/Rust 库均已覆盖。

## 本地约束

本地只执行 `cargo check` 和静态检查，没有本地 `cargo build/test/fmt`。metadata、build-plan、toolchain、linker 检查通过；完整 driver/build/CLI 的本地 check 因缺 LLVM23 不能完成，实际 Actions 的完整 compiler build 已在所有四个任务通过。所有原生构建、数据库运行和 QEMU 验证在授权 Actions 中完成。仅推送功能/验证分支，没有修改或推送 main。
