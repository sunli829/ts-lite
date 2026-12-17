# ts-lite 多平台方案：依赖、AOT、Web 与自研链接器

> 状态：**方案**（尚未实施）。本文档描述 ts-lite 从"嵌入 Rust 的 VM"扩展为"可 AOT 编译为原生可执行文件、也可编译到 Web 平台"的整体设计。语言本身的设计仍以 `design.md` 为准；与 TS 的差异仍记在 `ts-differences.md`。

---

## 0. 目标与原则

| # | 目标 |
|---|------|
| P1 | **标准库最小化**：核心只保留语言语义直接依赖的内建（前导库）；其余能力以**依赖包**的形式在 `tslite.json` 中按项目引入 |
| P2 | **两种依赖**：纯 TS 包；Rust 包（Rust 代码 + TS 外壳，形态同现有 `tsl-std-*`） |
| P3 | **AOT 编译**：`tsl build` 只输出完整应用（各桌面平台的可执行文件、iOS 的签名 `.app`），不输出 `.a` / `.o`；Rust 依赖自动编译为静态库一起链接 |
| P4 | **自研链接器**：原生（ELF / PE / Mach-O）与 wasm 的链接都由 ts-lite 自己的链接器 `tsl-link` 完成，不依赖系统链接器，也不依赖 lld / wasm-ld |
| P5 | **Web 平台**：TS 编译为 JS 在浏览器中运行；Rust 依赖编译为 wasm |
| P6 | **平台可用性可检查**：每个包、每个 API 可声明支持的平台，用到当前目标平台不支持的 API 是**编译错误** |
| P7 | **行为一致**：同一程序在原生（解释 / JIT / AOT）与 Web 上的行为尽可能一致；无法消除的差异写入 `ts-differences.md` |
| P8 | **只编译用到的**：TS 部分按可达性裁剪，链接器按段裁剪，产物只含实际用到的代码 |

与 `design.md` 的关系：`design.md` 第 0 节的非目标"不把 TS 编译成 JS 再执行"指的是**执行模型**——ts-lite 不以 JS 引擎为语义基础。本方案的 Web 目标把 JS 当作**输出格式**：生成的 JS 实现的是 ts-lite 的语义（整数回绕、越界抛 `RangeError` 等），而不是把 TS 当 JS 运行。这是对该非目标的显式调整。

---

## 1. 总体结构

```
                       ┌────────────── 开发期 ──────────────┐
.ts ─ 语法 ─ 检查器 ─ HIR ─┬─ MIR ─┬─ 字节码 ─ 解释器 / JIT   （tsl run，现状）
                           │       └─ cranelift-object ─ .o ┐
                           │                                ├─ tsl-link ─ 可执行文件 / .a
                           │  汇总 crate（运行时 + 用到的 ─ .a ┘
                           │  官方包 + 用户 Rust 包，源码编译）
                           │
                           └─ JS 后端 ─ app.js ┐
                                JS 运行时 ──────┼─ Web 产物
              汇总 crate（用到的 Rust 包）─ wasm 目标文件 ─ tsl-link ─ app.wasm + 胶水 JS
```

- **开发期**（`tsl run`、测试）：保持现状，解释器 + JIT。
- **原生 AOT**（`tsl build --target native`）：MIR 经 cranelift 输出目标文件，与汇总 crate 编出的静态库（运行时与用到的 Rust 包，一律从源码编译）一起由 `tsl-link` 链接。
- **Web**（`tsl build --target web`）：HIR 经 JS 后端输出 JS；Rust 依赖编成 wasm 目标文件，由 `tsl-link` 链接成 `.wasm`，并生成胶水 JS。

---

## 2. 标准库最小化与依赖

### 2.1 核心与官方包的划分

**划分原则**：ECMAScript 内建与语言机制本身需要的放核心；Node / Web 风格的宿主 API 与工具库（包括纯 TS 写的）一律作为官方包。核心随语言提供，不经包机制；官方包随 tsl 安装包附带源码，导入了才编译（2.2）。

现状（对照）：除前导库外，还有 19 个纯 TS 公开模块内置在 `ts-lite` crate 中（`std_core.rs`，约 9600 行 TS，底层原语 `native:core`）；7 个 `tsl-std-*` crate 提供其余模块，直接编进 `tsl` 并预先注册（`register_std_extensions`）；用户的 Rust 扩展只能编成动态库经 `--ext` 加载；用户的 TS 包不支持（TS 之间只能相对路径导入）。

#### 2.1.1 核心

| 内容 | 现位置 | 说明 |
|------|--------|------|
| 前导库全局：`Array`、`String`、`Number`、`Boolean`、`Math`、`JSON`、`Object`、`Map` / `Set` / `WeakMap` / `WeakSet` / `WeakRef`、`Promise`、`Date`、`RegExp`、`bigint`（`BigInt`）、`Symbol`、`ArrayBuffer` / `DataView` / 类型化数组、`Error` 及其子类、`Generator` / 迭代协议、`globalThis` | `tsl-driver/prelude` | ECMAScript 内建 |
| 全局 `console`（`log` / `info` / `debug` / `error` / `warn`） | `prelude/console.ts` | 语言层面的输出；**模块** `console`（`Console` 类）是官方包 |
| 全局 `setTimeout` / `setInterval` / `clearTimeout` / `clearInterval` | `prelude/timers.ts` | 事件循环的一部分；**模块** `timers`、`timers/promises` 是官方包 |
| 公开模块 `reflect` | `tsl-driver` | 读取 `unknown` 值的唯一途径，`JSON.parse<T>` 依赖其原语，属语言机制 |
| 公开模块 `platform`（新增，3.5） | — | 编译期目标平台常量 |

`native:core` 中的原语（字符串与字节的编码转换、`f32` / `f64` 与字节互转）并入前导库的原语（`native:string` / `native:bytes`；`DataView` 已有浮点与字节互转），使依赖它们的官方包成为纯 TS 包。

#### 2.1.2 官方包（纯 TS）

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
| `path` | `path`、`path/posix`、`path/win32` | — | `tsl-std-path`（原语只有 `cwd` 与 `is_windows`；Web 上的语义待定，见第 10 节） |

#### 2.1.3 官方包（Rust）

| 包 | 提供的模块 | 平台 | 依赖的官方包 | 现位置 |
|----|-----------|------|--------------|--------|
| `crypto` | `crypto` | native、web（wasm） | `buffer` | `tsl-std-crypto` |
| `zlib` | `zlib` | native、web（wasm） | `buffer`、`stream` | `tsl-std-zlib` |
| `fetch` | `fetch` | native、web（传输原语两份，3.6） | `buffer`、`url` | `tsl-std-net`（拆出） |
| `perf_hooks` | `perf_hooks` | native、web（`performance.now`） | — | `tsl-std-process`（拆出） |
| `fs` | `fs`、`fs/promises` | native | `buffer`、`events`、`stream` | `tsl-std-fs` |
| `os` | `os` | native | — | `tsl-std-os` |
| `process` | `process`、`child_process` | native | `buffer`、`events`、`stream` | `tsl-std-process` |
| `net` | `net`、`dgram`、`tls`、`dns`、`dns/promises`、`http`、`https`、`http2` | native | `buffer`、`events`、`url` | `tsl-std-net` |

拆分依据：同一包内的模块在平台支持上一致；两个平台都能用的（`fetch`、`perf_hooks`、`timers`）从只有原生的包中拆出。官方包之间的依赖由 tsl 自动带上（导入 `fs` 即连带 `buffer`、`events`、`stream`）。

CLI 专用的全局 `print(s: string)` 不属于标准库，保留为 `tsl` 命令行与测试的宿主函数。

### 2.2 模块解析与官方包

`import ... from "<名字>"` 按以下顺序解析：

1. 以 `./` / `../` 开头：项目中的文件（同现状）。
2. **官方模块名**：tsl 内置一份清单，把模块名映射到官方包（一个包可提供多个模块，如 net 包提供 `http`、`https`、`dns`、`net` 等）。无需在 `tslite.json` 中声明，导入即用。
3. `tslite.json` 的 `dependencies` 中声明的名字：**用户包**（TS 包或 Rust 包）。
4. 都找不到：编译错误。

官方模块名是**保留名**：用户依赖不能取 `crypto`、`fs` 等名字，冲突时报错，不允许覆盖（同一个 `import` 在不同项目中总是指向同一实现）。因此不需要 `tsl:` 之类的前缀，沿用"公开模块用裸名"的约定。

官方包的源码随 tsl 安装包附带（离线可用，版本与 tsl 一致），汇总 crate 按路径依赖它们（2.5）。官方包与 tsl 同版本发布，不能单独选版本。

```jsonc
{
  "target": "native",                 // native | web；可被 --target 覆盖
  "dependencies": {
    // TS 包：路径或（将来的）包仓库名
    "utils": { "path": "../utils" },
    // Rust 包：一个带 ts-lite 元数据的 Cargo crate
    "imagekit": { "rust": { "path": "../imagekit" } },
    "fastjson": { "rust": { "version": "0.1" } }
  }
  // crypto、fs 等官方包无需声明
}
```

- 依赖名即导入用的模块名（`import { resize } from "imagekit"`）。
- 包内的私有原语模块仍为 `native:*`，只能在所属包内部导入（外部导入报 `TSL2022`，同现状）。

### 2.3 TS 包

一个目录，含 `tslite.json`（声明包名、入口、支持的平台、它自己的依赖）与 `.ts` 源码。与用户代码一起检查和编译，没有单独的产物格式。

### 2.4 Rust 包

一个普通 Cargo crate，额外带：

- `ts/` 目录：TS 外壳（公开 API），其中以 `declare module "native:xxx"` 声明本包的原语；
- Cargo 元数据中的 ts-lite 段：

  ```toml
  [package.metadata.tslite]
  modules = { crypto = "ts/crypto.ts" }   # 公开模块名 → TS 入口
  targets = ["native", "web"]             # 支持的平台（缺省 ["native"]）
  ```

- Rust 侧用 `tsl-native` 的宏导出原语函数（同现状）；同一份代码按目标平台编为原生静态库或 wasm（见 5.5）。

### 2.5 汇总 crate

`tsl build` 为每个项目在构建目录中生成一个临时 crate（`tsl-deps`），依赖**运行时、程序导入的官方包与声明的用户 Rust 包**（均按路径指向源码，运行时与官方包的源码在 tsl 安装目录中），并导出注册入口，把用到的原语登记到运行时。注册表由编译器按程序实际用到的原语生成，不列出全部原语，链接器因此只拉入用到的代码。用固定参数调用 cargo：

| 目标 | crate 类型 | Rust 目标 | 说明 |
|------|-----------|-----------|------|
| 原生 | `staticlib` | 如 `x86_64-unknown-linux-musl`、`x86_64-pc-windows-gnu` | 一个 `.a`，由 `tsl-link` 链接 |
| Web | `staticlib` | `wasm32-unknown-unknown` | 一个 wasm 目标文件归档，由 `tsl-link` 链接成 `.wasm` |

汇总成一个库，整个产物只有一份 Rust std 与内存分配器（两个各自编出的 Rust 静态库放在一起链接会有重复符号，所以运行时也必须在同一个汇总 crate 中编译，不预编译）。固定的编译参数（`panic=abort`、`codegen-units`、重定位模型等）也减少了链接器要处理的情形。cargo 的增量缓存放在项目构建目录中，依赖不变时不重新编译。

**工具链要求**：**一律从源码编译，`tsl build` 要求用户安装 Rust 工具链**（cargo 与对应的 rustup 目标，如 `x86_64-unknown-linux-musl`、`wasm32-unknown-unknown`），纯 TS 项目也一样（运行时同样从源码编译）。不提供预编译的运行时或包产物。

### 2.6 开发期运行

**不再支持动态库扩展**：Rust 包一律经汇总 crate 静态链接。移除 `Vm::load_native` / `load_native_dir`、`native-dylib` feature（`libloading`）与 `tsl` 的 `--ext` / `--ext-dir`；嵌入方仍可用 `Vm::register_extension` 静态注册扩展（`design.md` 6.8 的静态链接方式）。

`tsl run` 用到的 Rust 包（官方包或用户包）不在 `tsl` 自带的集合中时，经汇总 crate 编出一个包含这些包的运行器（解释器 + JIT 与 `tsl run` 相同），缓存在项目构建目录中，依赖不变时直接复用；首次运行较慢。

---

## 3. 平台

### 3.1 目标平台

`target` 取 `native` 或 `web`，来自 `tslite.json` 或 `tsl build --target`。原生平台另有具体三元组（`--triple`，缺省为本机）。

### 3.2 可用性声明

两级：

1. **包级**：TS 包在 `tslite.json`、Rust 包在 `[package.metadata.tslite]` 中声明 `targets`。
2. **声明级**：JSDoc 标签 `@platform native` / `@platform web`（可写多个），加在模块注释或单个声明（函数、类、方法、变量）上，缩小包级范围。

未写 `@platform` 的声明继承所在模块 / 包的范围。JSDoc 标签与官方 TS 兼容；这是通用机制，用户自己的包同样可用，编译器不按 API 名字特判。

### 3.3 检查规则

- 用户代码（或某个包）**引用**了当前目标平台不可用的声明，在引用处报错（错误码暂定 `TSL2030`），消息指出该声明支持哪些平台。
- 导入了整个不支持当前平台的包，在 `import` 处报错。
- 报错发生在**引用处**而不是调用链深处：检查器在解析名字时就能确定声明的可用性。

### 3.4 自动核对

标准库与包的测试中，编译器检查：每个对某平台可用的函数，其可达的原语在该平台上都有实现。标记写错（声明支持 web，实际调用了只有原生实现的原语）会被测试发现，不靠人工维护。

### 3.5 编译期平台常量（第二阶段）

公开模块 `platform` 导出 `const target: "native" | "web"`（字面量类型，值在编译期确定）。在 `if (target === "web") { … } else { … }` 中，被判定不可达的分支不做可用性检查，生成代码时删除。这复用已有的收窄与不可达分析，不新增语法。

### 3.6 两个平台都有的 API

以 `fetch` 为例，两种做法：

1. **共用 TS，只换原语**（首选）：`fetch.ts` 只有一份——`Headers`、`Request`、`Response`、body 解析、错误类与消息都在 TS 中；底下只有一个窄的原语 `native:http_client`，原生实现用 Rust（hyper），Web 实现调浏览器的 `fetch`。
2. **整个模块两份**（兜底）：`fetch.native.ts` 与 `fetch.web.ts`，按目标平台选取；编译器检查两份的导出签名完全相同。只在传输语义差别过大时使用。

### 3.7 行为一致

1. 逻辑只有一份（TS 或同一份 Rust），平台差异压缩到窄的原语层；原语接口写成规范文档。
2. JS 版原语实现的是 **ts-lite 的语义**，不是浏览器的（例如 `localeCompare` 按码元比较、`Date` 只按 UTC），不能直接转调语义不同的浏览器 API。
3. Rust 包在两个平台上运行的是同一份 Rust 代码（原生与 wasm），行为天然一致。
4. 测试：lang 测试增加 `aot` 与 `js` 模式，与现有 6 种模式用同一份 `.out`；`js` 模式用 node 运行，另有少量用例在无头浏览器中运行（覆盖真正依赖浏览器的原语）。
5. 无法消除的差异（CORS、浏览器禁止设置的请求头、后台标签页定时器限流、栈深度）写入 `ts-differences.md`。

---

## 4. 原语层

| 来源 | 原生平台 | Web 平台 |
|------|----------|----------|
| 前导库原语（`native:string`、`native:json` 等）与 `Intrinsic` | Rust（运行时库，现状） | JS（Web 运行时，见 5.4） |
| Rust 包的原语 | Rust，链入 `.a` | 同一份 Rust，编为 wasm |
| 只有某平台才有的宿主能力 | Rust 包（fs、net、process…） | JS 实现的 Web 包（DOM、`localStorage`…，后续） |

前导库原语在 Web 上用 JS 实现而不是 wasm：它们多数对应 JS 内建（字符串、数学、正则），用 JS 实现零拷贝、体积小；语义按 ts-lite 的规范实现，并由 `js` 测试模式核对。

---

## 5. Web 目标

### 5.1 从 HIR 生成 JS

HIR 适合作为 JS 后端的输入：

- 控制流是结构化的（`If` / `Loop` / `Labeled` / `Break` / `Try` / `Await` / `Yield`），可一一对应到 JS 语句；MIR 与字节码已是控制流图，还原结构代价大。
- 泛型已单态化，类型已定；隐式操作都是显式节点（`Convert`、`NonNull`、`CheckedCast`、`BoxValue`、越界检查等），后端逐节点翻译即可如实保留 ts-lite 的语义。

新 crate `tsl-js` 实现 HIR → JS。

### 5.2 值表示（初案）

| ts-lite | JS |
|---------|----|
| `number` / `f64` | `number` |
| `f32` | `number`，运算后 `Math.fround` |
| `i32` | `number`，运算后 `\| 0`，乘法 `Math.imul` |
| `u8` | `number`，运算后 `& 255` |
| `i64` | `BigInt`，运算后 `BigInt.asIntN(64, …)`（正确优先；性能问题见第 10 节） |
| `boolean` / `string` | 同名 JS 类型（字符串都是 UTF-16，语义一致） |
| `null` / `undefined` | 同名 JS 值 |
| 数组 | JS `Array`；下标读写经检查（越界、非整数抛 `RangeError`） |
| 类实例 | JS `class`，字段在构造函数中按固定顺序全部初始化（利于 V8 隐藏类） |
| 接口值 | 对象本身；接口调用按 itable 分派（字符串、数组等内建值经其类型的 itable） |
| 闭包 | JS 函数；被重新赋值的捕获变量经共享单元 |
| 字典 `Record<K, V>` | JS `Map`（键统一转为字符串） |
| `unknown` | 原值加必要的类型标签（使 `typeof` / `instanceof` / `reflect` 的结果与原生一致） |
| 类型化数组、`ArrayBuffer`、`DataView` | 对应 JS 内建 |

### 5.3 语义映射要点

- **整数**：溢出回绕、整数除法截断、除数为 0 抛 `RangeError`，按 5.2 的规则生成。
- **异常**：只能抛 `Error` 子类，直接用 JS `throw` / `try`；JS 自身抛出的错误（如栈溢出 `RangeError`）在 `catch` 入口转换为 ts-lite 的错误类与消息。
- **`process.exit`**：JS 没有不可捕获的异常；编译器在每个 `catch` / `finally` 入口插入"遇到 Exit 标记即重新抛出"。
- **async / 生成器**：ts-lite 的 `Promise` 是前导库中的类，微任务顺序须与原生一致。async 函数与生成器都编为 JS 生成器函数，由前导库的调度器驱动；微任务队列用 `queueMicrotask` 驱动，定时器用 `setTimeout`。
- **`console.log`**：inspect 格式由 Web 运行时按原生规则实现（或将 inspect 移入前导库 TS，经 `reflect` 实现，两个平台共用）。
- **`JSON.parse<T>` / `reflect`**：类型描述表（HIR 的 `TypeDesc`）输出为 JS 常量。

### 5.4 Web 运行时

一个随 ts-lite 发布的 JS 文件（按用到的部分裁剪后内联进产物）：前导库原语、`Intrinsic`、itable 分派、错误转换、调度器、inspect、wasm 加载与胶水。

### 5.5 Rust 依赖编为 wasm

- 汇总 crate 以 `wasm32-unknown-unknown` 编为 wasm 目标文件归档，由 `tsl-link` 链接成一个 `.wasm`（见 7.4）。
- **胶水 JS 由 ts-lite 生成**（不用 wasm-bindgen）：`tsl-native` 的宏为每个原语生成 wasm 导出，按原语的 TS 签名生成 JS 侧的包装。
- 值传递：数值直接传；字符串、`Buffer` / `Uint8Array` 复制进出线性内存（字符串按 UTF-16 传，避免编码转换）；对象以句柄表示。
- 异步原语返回 Promise 句柄，由胶水 JS 接入调度器。
- 包内不能使用 wasm 上没有的能力（线程、fs、net）；随机数等经胶水 JS 调浏览器 API（`crypto.getRandomValues`）。不满足的包不能声明 `web`。

### 5.6 产物与裁剪

输出 `app.js`（ES 模块，含裁剪后的运行时）与可选的 `app.wasm`。HIR 层按可达性只输出用到的函数（前导库同样裁剪）；`tsl-link` 对 wasm 做段级裁剪。另输出 source map，使 `error.stack` 可映射回 `.ts`。

---

## 6. 原生 AOT

### 6.1 产物

AOT **只输出完整应用**，不输出供宿主链接的 `.a` / `.o`：

| 平台 | 产物 |
|------|------|
| Linux / Windows / macOS | 可执行文件 |
| iOS（真机 `arm64-apple-ios`、模拟器 `arm64-apple-ios-sim`） | 签名后的 `.app` 应用包 |

iOS 禁止的只是运行时生成机器码（JIT），AOT 产物与普通 iOS 应用无异。生成完整 iOS 应用需要：

1. `tsl-link` 的 Mach-O arm64 支持，链接 libSystem、UIKit 等系统框架（SDK 的 `.tbd` 桩，来源见第 10 节）；
2. 打包 `.app`：可执行文件、`Info.plist`、图标与资源；
3. 自研签名：Apple 开发者证书、entitlements、provisioning profile（真机不接受 ad-hoc 签名；参考 apple-codesign 不依赖 macOS 的实现）；
4. 应用生命周期与 UI：入口调用 `UIApplicationMain`，经 Objective-C 运行时（`objc_msgSend`）提供 UIKit 绑定，作为 iOS 平台的官方包；
5. 上架所需的上传（App Store Connect）不在 `tsl` 范围内。

把 ts-lite 嵌入 Rust 宿主程序仍走 `ts-lite` crate 的 VM（解释器 / JIT，iOS 上只用解释器），与 AOT 无关。

### 6.2 代码生成

现有 JIT 基于 cranelift-module，运行时辅助函数按符号名导入；AOT 换用 cranelift-object，复用同一套翻译代码，输出可重定位目标文件。

### 6.3 静态数据

现在由运行时在内存中构建的结构改为带重定位的数据段：类布局、字符串常量、itable、类型描述表、全局变量、错误类表等；启动时只做必要的初始化（如需要在堆上的对象）。

### 6.4 运行时库

运行时（tsl-runtime、GC、解释器、前导库原语等）的源码随 tsl 安装包附带，作为汇总 crate 的依赖与官方包、用户 Rust 包一起编成一个静态库（下文的 `libtsl_rt.a` 即指汇总 crate 的产物），不预编译。

### 6.5 覆盖面

现在 JIT 是混合模式，编不了的函数由解释器执行。AOT 第一版照搬：能编的编成机器码，其余函数的字节码嵌入可执行文件，由运行时库中的解释器执行；之后逐步做到全部编译，届时解释器可从产物中裁掉。

### 6.6 启动

入口由 ts-lite 提供：初始化运行时与 GC → 登记 Rust 依赖的原语（汇总 crate 的注册入口）→ 运行模块初始化 → 驱动事件循环 → 以 `process.exitCode` 退出。

---

## 7. 自研链接器 `tsl-link`

### 7.1 范围与顺序

只做**静态链接产出可执行文件 / wasm 模块**（不产出动态库）：

| 顺序 | 格式 | 目标 | 要点 |
|------|------|------|------|
| 1 | ELF | x86_64 / aarch64 Linux | musl 完全静态，无动态段；最规整，先行 |
| 2 | wasm | wasm32 | 可重定位 wasm 目标文件（tool-conventions 的 `linking` / `reloc.*` 段）→ 最终模块；格式最简单 |
| 3 | PE/COFF | x86_64 / aarch64 Windows | 生成系统 DLL（`kernel32.dll` 等）的导入表，导入库由 ts-lite 自己生成；`.pdata` / `.xdata` 展开表 |
| 4 | Mach-O | arm64 / x86_64 macOS；arm64 iOS（真机与模拟器） | 必须动态链接 `libSystem` 与系统框架；chained fixups；macOS 的 ad-hoc 签名，iOS 用证书签名（6.1） |

### 7.2 输入

- cranelift 输出的目标文件（格式完全可控）；
- 汇总 crate 的 `.a`（运行时与 Rust 包，rustc 产出，含 TLS、COMDAT、`.eh_frame` 等）；
- C 运行时：Linux 用随 ts-lite 发布的 musl（`crt1.o`、`libc.a`）；Windows 的 CRT 选择见第 10 节；macOS 需要 `libSystem` 的桩（`.tbd`），来源见第 10 节。

### 7.3 功能清单

- 归档（`.a`）解析与按需取成员；
- 符号解析：强 / 弱符号、COMDAT 去重、未定义符号报告；
- 段合并与布局、对齐、入口点；
- 各架构的重定位（x86_64、aarch64、wasm）；
- 线程局部存储（ELF TLS、PE TLS 目录、Mach-O TLV）；
- 栈展开信息（`.eh_frame` / `.eh_frame_hdr`、`.pdata` / `.xdata`、`__unwind_info`）；
- 按段裁剪（`--gc-sections` 等价）——"只编译用到的"在链接层的落实；
- PE 导入表、Mach-O 动态信息与签名；
- 第一版不输出调试信息。

目标文件与归档的**解析**可用 `object` crate；链接逻辑与产物写出全部自研。可参考 wild（Rust 实现的 ELF 链接器，MIT / Apache 许可）。

### 7.4 wasm 链接

Rust 依赖的 wasm 目标文件经 `tsl-link` 链接：合并函数 / 数据 / 表段，处理重定位与符号，按导出清单（原语）裁剪，输出最终模块；不使用 rustc 自带的 wasm-ld（cargo 只产出 `staticlib` 归档，不做最终链接）。

### 7.5 测试

- 差异测试：同样的输入分别用 `tsl-link` 与 lld 链接，比较产物的运行结果（lld 只作为测试工具，不随 ts-lite 发布）；
- 逐级用例：C / Rust 的 hello world → 带 TLS 与 panic 的 Rust 程序 → `libtsl_rt.a` → lang 测试的 `aot` 模式全量；
- 每种格式达到上述标准后才作为该平台的默认。

### 7.6 开发期过渡

AOT 前端（第 6 节）先于链接器完成时，开发期间用 lld 跑通整条链路，验证 AOT 本身正确；`tsl-link` 的对应格式达标后替换，发布版本不含 lld。

---

## 8. 命令行

```
tsl build [--target native|web] [--triple <三元组>] [-o <输出>] <入口.ts>
```

- 缺省读取项目的 `tslite.json`；
- `--target web` 输出 `<名>.js`（及 `<名>.wasm`）；
- `tsl run` 不变（解释器 + JIT）。

---

## 9. 实施阶段

| 阶段 | 内容 | 验收 |
|------|------|------|
| 1 | 依赖机制：模块解析顺序与官方模块清单（保留名）、`tslite.json` 的 TS 包与 Rust 包、汇总 crate（运行时、官方包源码随安装包附带）、包级 `targets` 与 `@platform`、`TSL2030`、自动核对；`tsl-std-*` 改为官方包；移除动态库扩展（`load_native`、`native-dylib`、`--ext`）；`tsl run` 的运行器重编与缓存；HIR 可达性裁剪 | 现有测试全过（官方包按导入解析）；用户 TS 包与 Rust 包的用例；保留名冲突与平台检查的 check 用例 |
| 2 | 原生 AOT 前端：cranelift-object、静态数据、汇总 crate 的静态库、按用到的原语生成注册表、启动入口、混合模式；开发期用 lld 链接 | lang 测试 `aot` 模式全过（Linux / Windows） |
| 3 | `tsl-link` ELF（x86_64 / aarch64，musl 静态） | 差异测试与 `aot` 模式在 Linux 上全过，替换 lld |
| 4 | `tsl-link` PE/COFF | 同上（Windows） |
| 5 | Web：`tsl-js` 后端、Web 运行时、`tsl-link` wasm、胶水 JS、两平台共有的原语（`fetch` 传输、定时器、随机数、`performance`、`console`） | lang 测试 `js` 模式全过；crypto 包在 `js` 模式下的测试全过 |
| 6 | `tsl-link` Mach-O（macOS）；Web 专有包（DOM 等）与无头浏览器测试；编译期平台常量 | — |
| 6a | iOS 完整应用：Mach-O arm64 iOS、`.app` 打包、证书签名、`UIApplicationMain` 入口与 UIKit 绑定包 | 示例应用在模拟器与真机上运行 |
| 7 | 包仓库：用户 TS 包与 Rust 包按名字与版本分发（源码） | — |

---

## 10. 待定问题

- **`i64` 在 JS 中的表示**：`BigInt` 正确但慢；备选为两个 32 位数（快但实现复杂），或按值域分析把可证明不溢出 2^53 的 `i64` 降为 `number`。
- **前导库 `bigint` 在 Web 上**：继续用前导库的 TS 实现（与原生一致），还是映射到 JS 原生 `BigInt`（快，但需保证全部运算结果一致）。
- **Windows 的 CRT**：Rust 的 `windows-gnu` 目标（mingw 运行时，可随 ts-lite 分发）还是 `windows-msvc`（需 UCRT / vcruntime 的导入库，由 ts-lite 自己生成）。
- **macOS 的 `libSystem` 桩**：SDK 的 `.tbd` 不能随意分发；可能需要从系统中读取（要求安装 Xcode Command Line Tools），或自行生成符号清单。
- **`tsl-abi` / `tsl-native` 的去留**：二者原为动态库的 C ABI 边界而设（模块中不带 VM）。动态库移除后，AOT 代码与 wasm 胶水调用原语仍需要稳定的 C ABI，可能保留描述符格式、简化其余部分；在实施第 1 阶段确定。
- **`path` 在 Web 上**：只提供 posix 语义、`cwd()` 为 `/`，还是整个包只限原生。
- **`tsl` 自带哪些官方包**（2.6）：全部官方包都编进 `tsl`（`tsl run` 用官方包无需重编运行器），还是只带最常用的几个。
- **调试信息与 source map** 的范围（AOT 第一版不输出 DWARF / PDB）。
- **现有动态扩展（`native-dylib`）** 在新依赖机制下是否保留。
