# ts-lite 多平台方案：依赖、运行器、Web 与 nsh 接入

> 状态：**方案**，部分已实施（nsh 接入见 `nsh-integration.md`，Web 见第 6 节）。本文档描述 ts-lite 从"嵌入 Rust 的 VM"扩展为可在桌面、移动端与 Web 上发布应用的语言工具链，首要目标是替换 nsh（`e:\work\nsh`）中的 QuickJS。语言本身的设计仍以 `design.md` 为准；与 TS 的差异仍记在 `ts-differences.md`。

---

## 0. 目标与原则

| # | 目标 |
|---|------|
| P1 | **替换 nsh 的 QuickJS**：nsh 应用（TSX）由 ts-lite 编译与执行，打包流程、签名、在线更新沿用 nsh 现有的机制 |
| P2 | **发布不需要 Rust**：应用 = 预编译的运行器 + 编译好的 `.tslc`；只有应用带了自己的 Rust 包时才需要 Rust 工具链 |
| P3 | **标准库最小化**：核心只保留 ECMAScript 内建与语言机制；其余能力作为官方包或用户包按需引入 |
| P4 | **两种依赖**：纯 TS 包；Rust 包（Rust 代码 + TS 外壳，形态同现有 `tsl-std-*`） |
| P5 | **执行方式**：解释器始终保留（iOS 禁止 JIT，在线更新与插件要在运行时加载代码）；允许 JIT 的平台用 JIT。AOT 是后续可选的性能优化（第 7 节） |
| P6 | **Web 平台**：TS 编译为 JS 在浏览器中运行；Rust 包编译为 wasm |
| P7 | **平台可用性可检查**：每个包、每个 API 可声明支持的平台，用到当前目标平台不支持的 API 是**编译错误** |
| P8 | **行为一致**：同一程序在各原生平台（解释 / JIT）与 Web 上的行为尽可能一致；无法消除的差异写入 `ts-differences.md` |

与 `design.md` 的关系：`design.md` 第 0 节的非目标"不把 TS 编译成 JS 再执行"指的是**执行模型**——ts-lite 不以 JS 引擎为语义基础。Web 目标是例外：程序由 ts-lite 做类型检查，擦除类型后交给浏览器的 JS 引擎，语义是 JS 的（2026-12-25 改定，见第 6 节）。

---

## 1. 参照：nsh 现在的做法

（据 nsh 代码梳理，路径相对 `e:\work\nsh`。）

- **预编译运行器 + 字节码**：nsh 发布时用 cargo 为各平台编好运行器（iOS 为 `nsh-ios-app`，真机与模拟器各一份），作为独立组件下载并按版本校验（`crates/nsh-cli/src/runtime.rs`）。应用的 TSX 编译成 QuickJS 字节码，作为资源文件 `<App>.app/nsh/bundle.nshc` 放进包里（`package.rs`）。字节码格式绑定 QuickJS 的确切版本。
- **用户不需要 Rust**：只有应用带了 Rust 扩展（`ext/` 或 nshm crate）时，nsh 生成 cargo 工作区重编运行器（`rust_app/`）。有 cargo 时还会尝试编一个只含用到功能的精简运行器，失败就退回预编译的。
- **Apple 平台需要 Mac + Xcode 工具**：`xcrun actool` 编译图标、`codesign` 签名、`ditto` 打 IPA；provisioning profile 由 nsh 自己解析。
- **在线更新**：签名的 `.nshpkg` 包替换随应用发布的代码包，失败自动回滚（`nsh-engine/src/updates.rs`）。
- **其他平台**同样是预编译运行器 + 资源目录；macOS / Windows / Linux 另有"link kit"，用随 nsh 发布的 `rust-lld` 与 SDK 桩把预编译运行器重新链接、去掉没用到的部分，不需要 Rust。
- **Web**：TSX 直接作为浏览器 ES 模块运行，UI 引擎是 wasm（`nsh.wasm`，按应用从 `nsh-browser.wasm` 裁剪链接）。

ts-lite 照搬这个模式：运行器中的 QuickJS 换成 ts-lite 的 VM，`bundle.nshc` 换成 `.tslc`。打包（`.app`、APK、MSIX…）、签名与在线更新的外壳仍由 nsh 负责；本文档只描述 ts-lite 一侧要提供的能力。

---

## 2. 总体结构

```
开发机：  .ts / .tsx ─ 语法 ─ 检查器 ─┬─ HIR ─ MIR ─ 字节码 ─ .tslc
                                       └─ 改写与擦除类型 ─ JS 模块（Web）

运行器（预编译，按平台）：  ts-lite VM（解释器 [+ JIT]）+ 官方 Rust 包 + 宿主（nsh 或 tsl）
应用：                      运行器 + .tslc（+ 资源）
带用户 Rust 包的应用：       cargo 重编运行器（VM + 官方包 + 用户包）+ .tslc
```

- **开发期**（`tsl run`、`nsh dev`）：解释器 + JIT，开发版运行器内置编译器，直接加载 `.ts` / `.tsx`。
- **发布**：运行器只加载 `.tslc`（不含编译器，见 5.2），桌面与 Android 用 JIT，iOS 用解释器。
- **Web**：检查通过后，源码擦除类型成为 JS 模块（第 6 节）。

---

## 3. 标准库最小化与依赖

### 3.1 核心与官方包的划分

**划分原则**：ECMAScript 内建与语言机制本身需要的放核心；Node / Web 风格的宿主 API 与工具库（包括纯 TS 写的）一律作为官方包。

现状（对照）：除前导库外，还有 19 个纯 TS 公开模块内置在 `ts-lite` crate 中（`std_core.rs`，约 9600 行 TS，底层原语 `native:core`）；7 个 `tsl-std-*` crate 提供其余模块，直接编进 `tsl` 并预先注册（`register_std_extensions`）；用户的 Rust 扩展只能编成动态库经 `--ext` 加载；用户的 TS 包不支持（TS 之间只能相对路径导入）。

#### 3.1.1 核心

| 内容 | 现位置 | 说明 |
|------|--------|------|
| 前导库全局：`Array`、`String`、`Number`、`Boolean`、`Math`、`JSON`、`Object`、`Map` / `Set` / `WeakMap` / `WeakSet` / `WeakRef`、`Promise`、`Date`、`RegExp`、`bigint`（`BigInt`）、`Symbol`、`ArrayBuffer` / `DataView` / 类型化数组、`Error` 及其子类、`Generator` / 迭代协议、`globalThis` | `tsl-driver/prelude` | ECMAScript 内建 |
| 全局 `console`（`log` / `info` / `debug` / `error` / `warn`） | `prelude/console.ts` | 语言层面的输出；**模块** `console`（`Console` 类）是官方包 |
| 全局 `setTimeout` / `setInterval` / `clearTimeout` / `clearInterval` | `prelude/timers.ts` | 事件循环的一部分；**模块** `timers`、`timers/promises` 是官方包 |
| 公开模块 `reflect` | `tsl-driver` | 读取 `unknown` 值的唯一途径，`JSON.parse<T>` 依赖其原语，属语言机制 |
| 公开模块 `platform`（新增，4.5） | — | 编译期目标平台常量 |

`native:core` 中的原语（字符串与字节的编码转换、`f32` / `f64` 与字节互转）并入前导库的原语（`native:string` / `native:bytes`；`DataView` 已有浮点与字节互转），使依赖它们的官方包成为纯 TS 包。

#### 3.1.2 官方包（纯 TS）

两个平台都可用，除非另注。

| 包 | 提供的模块 | 依赖的官方包 | 现位置 |
|----|-----------|--------------|--------|
| `buffer` | `buffer`、`string_decoder` | — | `ts-lite/ts` |
| `events` | `events` | — | `ts-lite/ts` |
| `util` | `util`、`util/types` | `buffer` | `ts-lite/ts` |
| `assert` | `assert` | `util` | `ts-lite/ts` |
| `url` | `url`、`querystring`、`punycode` | — | `ts-lite/ts` |
| `stream` | `stream`、`stream/promises`、`stream/consumers`、`stream/web` | `buffer`、`events` | `ts-lite/ts` |
| `console` | `console`（`Console` 类） | `util` | `ts-lite/ts` |
| `readline` | `readline`、`readline/promises` | `buffer`、`events`、`stream` | `ts-lite/ts` |
| `diagnostics_channel` | `diagnostics_channel` | — | `ts-lite/ts` |
| `async_hooks` | `async_hooks` | — | `ts-lite/ts` |
| `constants` | `constants` | — | `ts-lite/ts` |
| `timers` | `timers`、`timers/promises` | — | `tsl-std-process`（移出，基于全局定时器） |
| `path` | `path`、`path/posix`、`path/win32` | — | `tsl-std-path`（Web 上只按 posix，`cwd()` 为 `/`） |

#### 3.1.3 官方包（Rust）

| 包 | 提供的模块 | 平台 | 依赖的官方包 | 现位置 |
|----|-----------|------|--------------|--------|
| `crypto` | `crypto` | native、web（wasm） | `buffer` | `tsl-std-crypto` |
| `zlib` | `zlib` | native、web（wasm） | `buffer`、`stream` | `tsl-std-zlib` |
| `fetch` | `fetch` | native、web（传输原语两份，4.6） | `buffer`、`url` | `tsl-std-net`（拆出） |
| `perf_hooks` | `perf_hooks` | native、web（`performance.now`） | — | `tsl-std-process`（拆出） |
| `fs` | `fs`、`fs/promises` | native | `buffer`、`events`、`stream` | `tsl-std-fs` |
| `os` | `os` | native | — | `tsl-std-os` |
| `process` | `process`、`child_process` | native | `buffer`、`events`、`stream` | `tsl-std-process` |
| `net` | `net`、`dgram`、`tls`、`dns`、`dns/promises`、`http`、`https`、`http2` | native | `buffer`、`events`、`url` | `tsl-std-net` |

拆分依据：同一包内的模块在平台支持上一致；两个平台都能用的（`fetch`、`perf_hooks`、`timers`）从只有原生的包中拆出。官方包之间的依赖自动带上（导入 `fs` 即连带 `buffer`、`events`、`stream`）。

CLI 专用的全局 `print(s: string)` 不属于标准库，保留为 `tsl` 命令行与测试的宿主函数。

### 3.2 模块解析

`import ... from "<名字>"` 按以下顺序解析：

1. 以 `./` / `../` 开头：项目中的文件（同现状）。
2. **官方模块名**：tsl 内置一份清单，把模块名映射到官方包（一个包可提供多个模块）。无需声明，导入即用。
3. `tslite.json` 的 `dependencies` 中声明的名字：**用户包**（TS 包或 Rust 包）。
4. 都找不到：编译错误。

官方模块名是**保留名**：用户依赖不能取 `crypto`、`fs` 等名字，冲突时报错，不允许覆盖。不需要 `tsl:` 之类的前缀，沿用"公开模块用裸名"的约定。

```jsonc
{
  "target": "native",                 // native | web；可被 --target 覆盖
  "dependencies": {
    "utils": { "path": "../utils" },                      // TS 包
    "imagekit": { "rust": { "path": "../imagekit" } },    // Rust 包
    "fastjson": { "rust": { "version": "0.1" } }
  }
  // crypto、fs 等官方包无需声明
}
```

- 依赖名即导入用的模块名。
- 包内的私有原语模块仍为 `native:*`，只能在所属包内部导入（外部导入报 `TSL2022`，同现状）。

### 3.3 TS 包

一个目录，含 `tslite.json`（包名、入口、支持的平台、它自己的依赖）与 `.ts` 源码。与用户代码一起检查和编译进 `.tslc`，没有单独的产物格式。

### 3.4 Rust 包

一个普通 Cargo crate，额外带：

- `ts/` 目录：TS 外壳（公开 API），其中以 `declare module "native:xxx"` 声明本包的原语；
- Cargo 元数据中的 ts-lite 段：

  ```toml
  [package.metadata.tslite]
  modules = { crypto = "ts/crypto.ts" }   # 公开模块名 → TS 入口
  targets = ["native", "web"]             # 支持的平台（缺省 ["native"]）
  ```

- Rust 侧只依赖 `tsl-native`（与 VM 无关的 SDK，C ABI 描述符），用其宏导出原语函数。同一份代码在原生平台注册进 VM，在 Web 上编为 wasm（6.5）——wasm 中没有 VM，所以包不能依赖 `ts-lite` crate。

### 3.5 运行器与 Rust 包的组合

- **预编译运行器**包含 VM 与**全部官方包**（与现在的 `tsl` 一样），随 tsl（或 nsh）按平台分发。只用官方包与 TS 包的应用直接使用它，不需要 Rust。
- **带用户 Rust 包的应用**：tsl 生成一个 cargo 工作区，编出"VM + 全部官方包 + 用户 Rust 包"的运行器（同 nsh 的 `rust_app`）。这需要 Rust 工具链；包含 C 代码的包（如 `ring`）还需要对应的 C 工具链。官方包与运行时的源码随 tsl 安装包附带，cargo 按路径依赖它们，离线可用、版本与 tsl 一致。构建缓存按"tsl 版本 + 目标平台 + 包集合"放在全机共享的目录中。
- **不再支持动态库扩展**：移除 `Vm::load_native` / `load_native_dir`、`native-dylib` feature（`libloading`）与 `tsl` 的 `--ext` / `--ext-dir`。嵌入方用 `Vm::register_extension` 静态注册（`design.md` 6.8 的静态链接方式）。
- **精简运行器**（可选，后续）：参照 nsh 的 link kit，随 tsl 分发运行器的目标文件与 `rust-lld`，按应用用到的官方包重新链接，去掉其余部分，不需要 Rust。前提是注册表按用到的包生成，不引用全部包。

---

## 4. 平台

### 4.1 目标平台

`target` 取 `native` 或 `web`，来自 `tslite.json` 或命令行 `--target`。原生平台另有具体三元组，决定使用哪个运行器。

### 4.2 可用性声明

1. **包级**：TS 包在 `tslite.json`、Rust 包在 `[package.metadata.tslite]` 中声明 `targets`。
2. **声明级**：JSDoc 标签 `@platform native` / `@platform web`（可写多个），加在模块注释或单个声明上，缩小包级范围。

未写 `@platform` 的声明继承所在模块 / 包的范围。JSDoc 标签与官方 TS 兼容；这是通用机制，用户自己的包同样可用，编译器不按 API 名字特判。

### 4.3 检查规则

- 引用了当前目标平台不可用的声明，在**引用处**报错（错误码暂定 `TSL2030`），消息指出该声明支持哪些平台。
- 导入了整个不支持当前平台的包，在 `import` 处报错。

### 4.4 自动核对

标准库与包的测试中，编译器检查：每个对某平台可用的函数，其可达的原语在该平台上都有实现。标记写错会被测试发现。

### 4.5 编译期平台常量（第二阶段）

公开模块 `platform` 导出 `const target: "native" | "web"`（字面量类型，编译期确定）。被判定不可达的分支不做可用性检查，生成代码时删除。复用已有的收窄与不可达分析，不新增语法。

### 4.6 两个平台都有的 API

以 `fetch` 为例：

1. **共用 TS，只换原语**（首选）：`fetch.ts` 只有一份——`Headers`、`Request`、`Response`、body 解析、错误类与消息都在 TS 中；底下只有一个窄的原语 `native:http_client`，原生实现用 Rust（hyper），Web 实现调浏览器的 `fetch`。
2. **整个模块两份**（兜底）：`fetch.native.ts` 与 `fetch.web.ts`，编译器检查两份的导出签名完全相同。

### 4.7 行为一致

1. 逻辑只有一份（TS 或同一份 Rust），平台差异压缩到窄的原语层；原语接口写成规范文档。
2. 编译到 JS 的程序用引擎自己的内建对象，语义以 JS 为准；差别写明（6.3）。
3. Rust 包在原生与 wasm 上运行的是同一份 Rust 代码。
4. 测试：同一批用例的 JS 输出由 node 运行，与同一份 `.out` 比较（6.3）。
5. 无法消除的差异（CORS、浏览器禁止设置的请求头、后台标签页定时器限流、栈深度）写入 `ts-differences.md`。

---

## 5. 原生运行器与 `.tslc`

### 5.1 执行方式

| 平台 | 执行 |
|------|------|
| Windows / macOS / Linux / Android | JIT（运行时探测，不可用时退回解释器，现状） |
| iOS | 解释器（系统禁止运行时生成机器码） |

iOS 上的性能以基准测试对照 QuickJS（nsh 现状）验证；ts-lite 的解释器有静态类型，预期不低于 QuickJS。

### 5.2 发布运行器与开发运行器

- **发布运行器**：只加载 `.tslc`，不含编译器（oxc、检查器、MIR 优化），体积小。
- **开发运行器**（`tsl run`、`nsh dev`）：内置编译器，直接加载 `.ts` / `.tsx`，支持热更新。
- 在线更新与插件的代码在服务器或开发机上编译成 `.tslc` 再分发（nsh 的签名包机制）；设备上不编译 TS。

### 5.3 `.tslc` 格式

- 已有：格式版本（`FORMAT_VERSION`）与 HIR / MIR / 字节码定义的模式指纹（`SCHEMA_HASH`），加载时校验。
- 与 nsh 的 QuickJS 字节码一样，`.tslc` 绑定 ts-lite 的确切版本：在线更新包必须与设备上运行器的版本一致，不一致时拒绝加载（由 nsh 的更新机制回退到随应用发布的版本）。
- `.tslc` 只加载可信输入（`design.md` 已注明）；nsh 的签名包满足这一点。

### 5.4 独立程序（不经 nsh）

`tsl build` 为桌面平台输出独立可执行文件：预编译的 `tsl` 运行器 + 应用的 `.tslc`（放在可执行文件旁的资源目录，或附加在文件末尾，二者择一在实施时确定）。带用户 Rust 包时用 3.5 的重编运行器。

---

## 6. Web 目标

> 2026-12-25 改定并实现。原方案（从 HIR 生成 JS、在 JS 里逐项还原 ts-lite 的语义）不做：nsh 的 Web 宿主本来就把应用作为 ES 模块交给浏览器引擎，与浏览器 API、npm 包、`nsh-bundler` 的热更新共用同一套对象；另建一套值表示会让这些全部要包一层，产物也更大更慢。代价是没有 ts-lite 的运行期检查，见 6.3。

### 6.1 输出方式

新 crate `tsl-js`，由 `Vm::compile_js`（`ts-lite` 的特性 `js`）与 `tsl build --target js` 使用：

1. ts-lite 先按原生的规则对整个程序做类型检查，有错即停（性能提示 `TSL-P…` 不报告：它们说的是 ts-lite 自己的引擎）。
2. 只有 ts-lite 才有的写法在**源码上**改写成 TypeScript：映射表达式 `{ [K in keyof T as …]: … }`、不带执行器的 `new Promise<T>()` 与 `fulfill` / `fail`、`reflect` 模块。它们调用一个小运行时（`tsl_js::RUNTIME`），用到的模块才导入。
3. 其余（类型擦除、`enum`、`namespace`、参数属性、无用的导入）由 oxc 完成。某个导入的名字是不是类型，由整个程序判定（`tsl_js::Program`），不要求写 `import type`。

模块仍是模块，对象、函数、类、数组、`Promise` 都是引擎自己的。

| 选项（`JsOptions`） | 作用 |
|------|------|
| `jsx` | JSX 原样保留（交给框架的编译器），或编成 `<模块>/jsx-runtime` 的调用 |
| `files` | 输出可以直接加载的一组文件（导入写成文件名，运行时在旁边）；否则导入保持原样，给打包器 |
| `keep_types` | 仍输出 TypeScript，只改写第 2 步的写法，每一行留在原处；没有这类写法的模块原样不动 |
| `source_maps` | source map |

### 6.2 命令行

```sh
tsl build --target js [--jsx <模块>] [--tsconfig <tsconfig.json>] [-o <目录>] main.ts
node <目录>/main.js
```

### 6.3 与原生的差别

语义是 JS 引擎的语义，类型只在编译时起作用，列在 `ts-differences.md` 第 6 节。`tests/run` 与 `tests/compat` 的全部用例都在 node 中运行，与同一份 `.out` 比较（`crates/ts-lite/tests/js.rs`）；输出不同的用例逐个登记原因（`DIFFERENT`），登记了却相同也算失败。

### 6.4 nsh 的 Web 版本

`nsh run | build | package --vm tsl --target web`（nsh-cli 的特性 `tsl`）：

- `nsh_tsl::check` 用与原生相同的 nsh 模块声明检查应用，返回程序的文件与改写过的模块（`keep_types`）。
- `nsh-bundler` 的 `Checker` 在打包前调用它，用改写过的源码替换相应文件，其余步骤（nsh 的 JSX、tree shaking、分包、热更新）不变。没用 ts-lite 特有写法的应用，产物与不带 `--vm tsl` 时相同。
- 开发服务器也监视只有类型的文件；类型错误显示在页面上，改对后恢复。

验证：14 个 example 都能打包，gallery 的 91 个页面在 Chromium 中与普通构建的文字相同（时间、随机数等实时内容除外）；网站 demo 87 个中 86 个可打包，`el-split-view` 是 demo 自身的类型错误（把样式对象当颜色用，tsc 也拒绝）。

### 6.5 Rust 包编为 wasm（未做）

nsh 应用用的是 nsh 自己的 wasm 运行时与模块，不需要这一项。独立的 ts-lite 程序在浏览器中使用 `tsl-native` 包时才需要：由宏生成 wasm 导出与 JS 包装，getrandom 用 `custom` 后端，声明 `web` 的包不能用线程、fs、net。

---

## 7. 后续可选：AOT

不是发布的前提，只作为性能优化，在 nsh 接入完成、有基准数据后再决定是否做。

- **可行性已确认**：JIT 生成的代码不嵌入运行时地址（字符串与函数表经 ctx 表读取，辅助函数按符号名导入，GC 栈映射按函数内偏移记录，错误靠返回值传递、不走原生栈展开），把 `cranelift-jit` 换成 `cranelift-object` 即可输出目标文件；辅助函数需从运行时导出为稳定的 C 符号。
- **用法**：把随应用发布的 `.tslc` 中的函数预先编成机器码，链接进运行器（主要受益者是 iOS）；运行器照常解码 `.tslc` 建表，只是登记预编译函数的地址；在线更新的代码仍解释执行，所以解释器保留。
- **链接**：沿用 nsh link kit 的方式（`rust-lld` + SDK 桩，或 Xcode 工具链），不自研链接器。

---

## 8. nsh 接入

| 工作 | 说明 |
|------|------|
| JSX / TSX | 语法层与检查器支持 JSX（ts-lite 现在完全不支持）；按 nsh 的 JSX 约定（Solid 风格的 signal + 组件函数）定型元素与属性 |
| nsh 代码对照 | 用 nsh 的 examples（约 400 个 TSX 文件）与 `nsh/base` 检查 ts-lite 更严格的类型规则（无 `any`、名义类、函数类型精确匹配等）下需要改写的写法，必要时调整 ts-lite 或 nsh 的 API 写法 |
| 宿主绑定 | 把 `nsh-js`（约 5.7 万行 Rust，基于 rquickjs）的绑定层移植到 ts-lite 的宿主 API（`register_fn`、宿主类、`TypedFunc`、异步宿主函数） |
| 打包 | nsh 的 `bundle.nshc` 换成 `.tslc`，运行器换成内嵌 ts-lite 的版本；打包、签名、在线更新流程不变 |
| 性能 | 各平台对照 QuickJS 的基准（启动、渲染、列表滚动、iOS 解释执行） |

### 8.1 类型规则对照结果

用 `tsl check` 对 nsh 生成的声明（约 1.8 万行）中的关键写法逐个探测，并统计应用代码（959 个 TS / TSX 文件）的写法。JSX 尚不支持，TSX 本身未能检查。

**ts-lite 缺少、需要补上的 TS 特性**（与设计不冲突，按官方 TS 行为实现）：

| 特性 | nsh 中的用处 | 程度 |
|------|-------------|------|
| 接口的调用签名（`interface Accessor<T> { (): T }`，可调用且带方法的对象） | `Accessor`、`Signal`、`Context`、`Resource`——响应式核心 | 阻塞 |
| 递归类型别名 | `JSX.Element`（含 `() => Element` 与数组）、`StyleProp<T>` | 阻塞 |
| JSX / TSX | 全部 TSX；`IntrinsicElements` 为空，元素都是组件函数，JSX 即"函数调用 + props 对象字面量" | 阻塞 |
| `keyof` 为字面量联合、以泛型 `K` 做索引访问 | `token<K extends keyof Tokens>(name: K): Tokens[K]` | 高 |
| 以 `K[number]` 为键的泛型 `Pick` / `Omit`；`as const` 元组满足 `readonly (keyof T)[]` 约束 | `split(props, keys)` | 高 |
| 有返回值的箭头函数作为可选回调 `(() => void) \| undefined` 的上下文定型 | JSX 事件处理器（`onPress={() => xs.push(1)}`） | 高 |
| 对象属性上的 `as const`（现被拓宽为 `string`） | `{ variant: "primary" as const }` | 中 |
| 映射类型的键重映射与模板字面量类型（`as \`on${Capitalize<K>}\``） | `NativeEventHandlers<E>` | 中 |

已可用：重载、泛型默认值、`satisfies`、顶层 `as const`、`keyof typeof`、可辨识联合、多继承接口、行内对象字面量的 props（含 `...rest` 展开）、字符串字面量联合。

**定位**（2026-12-19，design.md 11.16）：目标是 nsh 使用的 strict TS（nsh 生成的 tsconfig 本就是 `"strict": true`），不追求 JS / test262 兼容。

**原则**：nsh **使用方**写的 TS / TSX 尽量不改（以 nsh 的 `examples/` 与 `website/demos` 为代表）；nsh **内部**（声明生成器、JSX 编译器、运行时与绑定、`crates/` 下的测试）可以改。

**与 ts-lite 规则冲突的写法及决定**：

| 写法 | 位置 | 决定 |
|------|------|------|
| 交叉类型 `A & B`（组合 props、`MotionFrame`、i18n 的 `string & {}`） | nsh 声明 | **改 nsh 的声明生成器**：改用 `interface extends` 或合并后的对象类型 |
| `(e as Error & { code?: string }).code` | 使用方 4 处、nsh 内部测试 5 处 | **ts-lite 支持检查型 `as` 到交叉类型**：只在 `as` 中允许 `T & { 额外的可选属性 }`；值的实际类有该字段就读它，否则为 `undefined` |
| 联合中含 `void`（`effect(fn: () => void \| (() => void))`） | nsh 声明 | **改 nsh 的声明**：写成两个重载，使用方写法不变 |
| 返回值的函数赋给 `() => void`；必填属性的对象变量传给可选属性的接口 | 使用方 | **ts-lite 对齐 TS**：编译器生成适配（丢弃返回值、必填字段转可选），同现有少参数回调的适配闭包 |
| 向下转型 `as`（`as DocNode`、`as Extract<…>`、`e.target as HTMLElement`） | 使用方约 110 处（`examples` 76、`website` 37） | **ts-lite 恢复检查型 `as`**：向下转型生成一次运行时类型测试，失败抛 `TypeError`（同 `design.md` 11.14 之前的 `CheckedCast`）；向上转型仍零成本。调整 11.14 中"`as` 只允许零成本转换"的规则 |
| `any`（富文本编辑器扩展的 `options: any`、`globals` 中的流 API） | nsh 声明 | 改 nsh 的声明为具体类型或 `unknown` |
| `any` 在使用方（`children: any`；读 `JSON.parse` 结果的字段，`examples/gallery/demos/chat/local.ts`） | 使用方 2 处 | **ts-lite 支持 `any` 的最小形式 + 只读动态访问**（2026-12-19，见 design.md 11.16）：可收窄、传递、检查型转换为具体类型；读成员、调用、运算经运行时查找，只在出现 `any` 处付费；不支持写入 |
| `Object.defineProperty` 动态加 getter（`examples/nsh-gallery-ui/theme.ts` 2 处） | 仓库内部的共享 UI 层 | **改 nsh**：写成静态的 getter 对象字面量（导出的名字与类型不变，使用方不受影响）；ts-lite 不支持运行时增加属性 |
| 宿主 API 返回 `unknown`、使用方再 `as` 成自己的类型（编辑器的 `resolve`、`nodeRect`、`pageCoordsAtPos`、`getAttributes`、`findParentNode`） | nsh 声明 | **改 nsh 的声明为精确类型**：如实反映运行时的值时使用方的 `as` 仍成立，并多数变为零成本；验收为 `tsc --strict` 检查 examples 与 website/demos 不新增错误 |

尚未覆盖：运行时语义差异（数组越界抛 `RangeError`、对象字面量属性顺序等）类型检查发现不了，在 nsh 的测试套件中暴露。

### 8.2 静态接入方案

**总原则**：泛型与结构化的部分写在 TS 中、由 ts-lite 单态化；Rust 宿主只处理具体类型（数值、字符串、句柄）。不靠 `unknown` 装箱与运行时按名查找。

#### 8.2.1 JSX 归 nsh，ts-lite 提供通用的语法变换钩子

nsh 的 JSX 语义属于框架（`crates/nsh-bundler/src/jsx.rs`，Solid 风格）：

- 组件以 props 对象调用（不追踪），静态 props 是值，动态的是 getter（`get title() { return … }`），`children` 也是 getter；展开经 `merge` 保留 getter。
- 宿主元素（`View`、`Text` 等）就地编成渲染器调用：静态值 `prop(el, "name", v)`，动态值 `bindProp(el, "name", () => …)`、`insert`；静态子树打包成模板（`template` / `clone`）。
- `<If>` / `<Each>` 是控制流。

ts-lite 不内置任何框架的 JSX 语义，只提供**通用的语法变换钩子**，作用在 **ts-lite 自己的 AST** 上，接口中没有 oxc 的类型（2026-12-23 决定；nsh 因 rolldown 锁定 oxc 0.153，ts-lite 为 0.162，共享 oxc AST 会把两边的版本绑死）：

- 解析时 JSX 保留为 AST 节点 `ExprKind::JsxElement`（标签、属性、子节点、元素类型；文本保留原文，`tsl_syntax::jsx_text` 给出 tsc 规则下的值）。
- 嵌入方实现 `tsl_syntax::SyntaxTransform`，注册到 `Project::transforms`；每个源文件解析后、检查前依次调用。
- 钩子剩下的 JSX 由默认变换 `tsl_syntax::jsx::desugar` 按 tsc 的函数组件规则处理（即现在的行为）。
- 辅助：`visit::VisitMut` 遍历模块；`parse_expr` 把生成的代码文本解析成节点；`set_spans` 让生成的节点取 JSX 元素的位置。nsh 现有的做法（生成带空位的代码、解析、把应用自己的表达式移进空位）可以照搬，表达式保留原来的位置，诊断仍指向原 TSX。
- `ts_lite` 再导出 `syntax`（即 `tsl_syntax`）、`Transforms`、`FileId`、`Span`。

nsh 的 JSX 编译器改写为在 ts-lite AST 上工作，输出**带类型的 TS** 节点（现在输出 JS 文本）。

#### 8.2.2 宿主元素的属性按属性定型

`prop(el, "testID", v)` 以字符串属性名加任意值调用，只能装箱。改为 nsh 的声明生成器从 Rust 的属性注册表为每个属性生成带类型的设置函数（或按元素生成带类型字段的宿主类），JSX 编译器直接调用；宿主收到的是具体类型的值。

#### 8.2.3 响应式 API 写在 TS 中

`signal<T>`、`computed<T>`、`Resource<T>`、`Context<T>` 是泛型，值的类型随应用而定。宿主若持有 `T` 的值就只能装箱。改为：值与泛型逻辑在 nsh 的 TS 包中（如 `class` 持有 `T` 类型的字段，单态化），Rust 的响应式核心只处理依赖图（节点句柄的追踪与通知）。

#### 8.2.4 可调用且带成员的值

`Signal<T>` 是 `{ (): T; set(v: T): void; update(f): void }`。

- **只有调用签名的接口**与对应的函数类型等价（同 TS），表示即闭包。
- **调用签名 + 成员**：支持 TS 的函数扩展属性写法（TS 3.1 起：`const s = () => v; s.set = (x: T) => { … };`，在同一作用域内对函数赋属性，TS 推断出带调用签名与成员的类型）。编译期知道完整形状，表示为带额外字段的闭包对象，其接口表含调用槽；调用 `s()` 与读 `s.set` 都是静态分派。不需要 `Object.assign`。

#### 8.2.5 保留 getter 的展开与 `split`

JS 的 `{ ...a }` 会立即求值 getter，响应式的展开需要**转发**：新对象的每个字段都是读源对象同名字段的 getter。ts-lite 已有值层面的映射表达式 `{ [K in keyof x]: x[K] }`（TS 没有的扩展，4.4），增加其 getter 形式：

```ts
const forwarded = { get [K in keyof x]() { return x[K]; } };
```

按 `x` 的静态类型逐字段展开为 getter，零动态。nsh 的 JSX 编译器（多个展开时依次展开，后者覆盖前者）与 `split` 的 TS 实现使用它。

#### 8.2.6 ts-lite 侧的规则对齐（均同 TS）

- 只有 getter 的对象字面量可赋给字段可写的接口（组件 props 的 getter；写入时抛 `TypeError`，同 JS 严格模式）。
- 有返回值的函数可赋给返回 `void` 的函数类型（编译器生成丢弃返回值的适配）。
- 必填属性的对象可赋给可选属性的接口（编译器生成适配或按接口表读取）。
- 可选回调 `(() => void) | undefined` 的上下文定型、属性上的 `as const`。
- 递归类型别名（递归只经过引用类型：数组、函数、类、接口）。
- `keyof` 为字面量联合；单态化后 `T[K]` 中的 `K` 是具体字面量，即静态字段访问。
- 泛型 `Pick` / `Omit`（键为 `K[number]`）、映射类型的键重映射与模板字面量类型。

### 8.3 接入现状（2026-12-24）

先跑通、再优化：允许用动态特性，临时做法记在 `docs/nsh-integration.md`。

- **位置**：ts-lite 侧在 `nsh-support` 分支（`crates/nsh-jsx`：nsh 的 JSX 编译器作为语法变换）；nsh 侧在 nsh 仓库的 `tsl-integration` worktree（基于最新 main），新 crate `nsh-tsl` 与 `nsh-engine` 的 `tsl` 特性（`BundleCode::TsLite`、`Bundle::ts_lite`、ts-lite 版 `Script`）。
- **运行时写在 TS 中**（`nsh-tsl/runtime/`）：响应式图（Solid 式的 signal / memo / effect 与所有者）、渲染器 `nsh:rt`（`element` / `insert` / `prop` / `each` / `cond` / `merge` / `template` / `clone` …）、`nsh`（`signal` / `computed` / `effect` / `batch` / `untracked` / `cleanup` / `context` / `mount`）与 `nsh/desktop` 的 `Window`（暂为移动端行为）。响应式全部在 TS 中，没有用 Rust 的 `nsh_core::reactive`（8.2.3 的折中，之后再定）。
- **与核心的接口**：宿主模块 `native:nsh` 的函数（`create` / `createText` / `setText` / `insertNode` / `removeNode` / `listen` / `setProp` / `setDispatcher`）生成 `nsh_core::Op`；属性与样式值暂经 JSON 传递，Rust 侧用核心的 `HostProps` 解码（`HostInput` 的 JSON 实现）。8.2.2 的按属性定型的设置函数尚未做。
- **`Signal<T>`**：按 8.2.4 支持 expando 函数，表示为带 `#call` 字段的对象（调用与读成员静态分派；经 `any` 时 `typeof` 为 `"function"`、可调用）。
- **验收**：`nsh-engine` 的 counter 端到端测试（首帧、两个按钮、点击后 `1` 与 `• 1`）在 ts-lite 上通过（`cargo test -p nsh-engine --no-default-features --features tsl --test tsl`）。下一步：依赖 `nsh/base` 等 UI 集的示例、事件载荷、定时器与 `fetch`、gallery。

---

## 9. 实施阶段

| 阶段 | 内容 | 验收 |
|------|------|------|
| 1 | 依赖机制：模块解析顺序与官方模块清单（保留名）、`tslite.json` 的 TS 包与 Rust 包、包级 `targets` 与 `@platform`、`TSL2030`、自动核对；`tsl-std-*` 与 `std_core` 的模块改为官方包；移除动态库扩展；带用户 Rust 包时重编运行器与共享缓存 | 现有测试全过（官方包按导入解析）；用户 TS 包与 Rust 包的用例；保留名冲突与平台检查的 check 用例 |
| 2 | 运行器：发布运行器（只加载 `.tslc`、不含编译器）与开发运行器；`tsl build` 的独立程序；`.tslc` 版本校验 | 各桌面平台独立程序运行 lang 用例；发布运行器体积报告 |
| 3 | JSX / TSX 与 8.1 中 ts-lite 缺少的 TS 特性（调用签名、递归类型别名、`keyof` 字面量联合与泛型索引访问、泛型 `Pick` / `Omit`、可选回调的上下文定型、属性上的 `as const`、键重映射）；函数与结构兼容对齐 TS | 各特性的 check 与 run 用例；nsh 声明在 ts-lite 下通过检查（nsh 侧按 8.1 改完之后） |
| 4 | nsh 接入（第 8 节）：宿主绑定、打包替换、nsh examples 通过、iOS 解释执行基准 | nsh 的测试与 examples 在各平台通过；基准不低于 QuickJS |
| 5 | Web：`tsl-js` 输出 JS 模块，nsh 的 Web 目标可用 `--vm tsl`（**已完成**，第 6 节） | 用例在 node 中的输出与 `.out` 相同（差别逐个登记）；nsh Web 示例运行 |
| 6 | Web 专有包（DOM 等）与无头浏览器测试；编译期平台常量 | — |
| 7 | 可选：精简运行器（link kit）、AOT（第 7 节） | 视基准决定 |
| 8 | 包仓库：用户 TS 包与 Rust 包按名字与版本分发（源码） | — |

---

## 10. 待定问题

- **独立程序中 `.tslc` 的位置**：资源目录还是附加在可执行文件末尾（5.4）。
- **调试信息**：原生运行器的崩溃符号化；Web 的 source map 范围。
- **JSX 的类型规则**：内建元素、组件属性与 `children` 的定型方式，需结合 nsh 的类型声明确定（阶段 3）。
- **接口调用签名的运行时表示**：可调用且带方法的值（`Signal`）由宿主创建时如何表示（闭包加方法表，或带调用方法的宿主类）。
