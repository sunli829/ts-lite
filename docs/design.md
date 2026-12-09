# ts-lite 设计文档

> 一个用 Rust 实现、可嵌入的 TypeScript 子集虚拟机：以静态类型为核心，常用的动态写法支持并给出性能警告，代价过大或少有人用的特性不支持。
> 目标：静态类型驱动的高性能（对标 Go），JIT 优先、可退化为纯解释执行，与 Rust 双向调用零摩擦。

---

## 0. 设计目标与非目标

### 目标

| # | 目标 | 衡量方式 |
|---|------|----------|
| G1 | **性能接近 Go** | 数值/结构体/数组密集型基准在 JIT 模式下达到 Go 的 0.6~1.0x；解释模式达到 Lua 5.4 水平以上 |
| G2 | **作为 Rust 库嵌入** | `cargo add ts-lite` 即可使用；无全局状态；可同时创建多个 VM |
| G3 | **与 Rust 互调方便** | 注册 Rust 函数/类型只需一个宏；从 Rust 调 TS 是强类型的 `TypedFunc<Args, Ret>` |
| G4 | **JIT + 解释双模式** | 同一份 IR 两个后端；编译期 feature 与运行期探测都可关闭 JIT（iOS、WASM、W^X 受限环境） |
| G5 | **直接运行 TS，工具链自给自足** | 输入只有 `.ts` 源码，不经过 JS；**不依赖官方 tsc 和 Node.js**：语法沿用 TypeScript，类型检查、诊断、语言服务全部由 ts-lite 自己提供，类型规则与运行时语义都以本文档为准 |
| G6 | **内存占用小、GC 暂停短** | 参照 Go 的并发 GC：STW 暂停 p99 < 200µs；峰值堆约为存活数据的 2 倍，可设内存上限；空 VM 常驻内存 < 1 MB（见第 4 节） |

### 本阶段范围

本阶段**只实现语言本身**：编译器（前端、类型检查、MIR、优化）、解释器与 JIT、GC 与运行时、动态层、与 Rust 的交互（静态链接与动态链接两种方式）。
语言语义直接依赖的少量内建（见 8.1）随语言一起实现；**标准库是下一阶段的计划**（见 8.2）。

### 非目标

- **不支持 JavaScript**：不接受 `.js` 输入，也不把 TS 编译成 JS 再执行；运行时语义不需要与 JS/Node 保持一致，凡是 JS 语义拖累性能或类型安全的地方，一律按“强类型语言”的方式重新定义（见 1.5）。
- 不追求运行任意 npm 包，不实现 ECMAScript 语义。
- 不支持代价会扩散到无关代码、或很少有人使用的动态特性：`eval`、`new Function`、运行时修改原型、`Proxy`、`with` 等（完整列表与替代写法见 1.2.3）。常用的动态写法（如 `any`）支持，但会给出性能警告。
- 不做 Node.js / 浏览器 API 兼容层（宿主需要什么就通过 Rust 注册什么）。

### 核心思路

JS 引擎（V8 等）慢在**类型未知**：需要 inline cache、隐藏类、推测优化与去优化（deopt）。
ts-lite 反其道而行：**把 TypeScript 的类型当作真实的、可信的类型**，在编译期确定所有值的内存布局。这样：

- 不需要推测，也就**不需要 deopt**——JIT 实际上是“加载时 AOT 编译”，复杂度大幅降低；
- 数值不装箱，对象是定长结构体，字段访问是固定偏移；
- 同一份类型化 IR 既能翻译成机器码，也能翻译成高效的寄存器字节码。

这本质上是把 TS 当作一门“长得像 TS 的 Go/Swift”来编译。

对于类型无法静态确定、但很常用的写法（`any`、动态对象等），ts-lite **按使用付费**：

- 只有用到这些特性的值和代码走动态路径（装箱值 + 隐藏类 + 内联缓存），其余静态类型代码完全不受影响；
- 动态值进入静态代码时只在边界做一次检查型转换（类似渐进类型 gradual typing），之后又回到快路径；
- 编译器对每一处动态用法给出性能警告，说明代价和静态替代写法；
- 动态路径仍然不做推测优化，内联缓存只缓存数据、不改写代码，所以依旧**不需要 deopt**。

代价会扩散到无关代码（如修改原型让整个类变慢）、需要运行时编译器（如 `eval`）、或很少有人使用的特性，则直接不支持，编译时报错并给出替代写法（见 1.2）。

---

## 1. 语言子集定义

### 1.1 支持的特性

| 类别 | 支持内容 | 备注 |
|------|----------|------|
| 基础类型 | `boolean`、`number`、`string`、`null`、`undefined`、`void`、`never` | `null` 与 `undefined` 在运行时合并为同一个空值 |
| 扩展数值类型 | `i32`、`i64`、`u8`、`f32`、`f64`（编译器内建类型） | 见 1.3 |
| 变量 | `let`、`const`、`var` | `var` 按函数作用域提升，无额外开销 |
| 函数 | 函数声明、箭头函数、闭包、默认参数、剩余参数 | 闭包捕获按引用（盒子化被修改的变量） |
| 类 | 字段、方法、构造函数、`extends` 单继承、`implements`、`static`、`private`/`protected`/`readonly`、抽象类 | 类是**封闭的**：字段集合在编译期固定 |
| 接口 | `interface`、结构化类型匹配 | 运行时通过 itable 分派，见 3.4 |
| 泛型 | 泛型函数、泛型类、泛型接口、约束 `extends` | **单态化**（monomorphization） |
| 联合类型 | `T \| null`、可辨识联合（discriminated union）、字面量联合 | 见 3.3 |
| 枚举 | 数值 `enum`、字符串 `enum`、`const enum` | |
| 控制流 | `if/else`、`switch`、`for`、`for...of`、`for...in`、`while`、`do-while`、`break/continue` 带标签 | 对静态类型对象的 `for...in` 在编译期展开为字段名列表 |
| 异常 | `throw`、`try/catch/finally` | 推荐抛出 `Error` 子类；抛出其他值时装箱（见 1.2） |
| 集合 | `T[]`、`Array<T>`、`Map<K,V>`、`Set<T>`、元组 `[A, B]` | 数组无空洞（见 1.2.3） |
| 模块 | ES `import`/`export`、`namespace`、动态 `import()` | 动态 `import()` 只支持字面量路径 |
| 异步 | `async`/`await`、`Promise<T>` | 第二阶段；编译为状态机，执行器由宿主提供 |
| 其他 | 模板字符串、解构、展开、可选链 `?.`、空值合并 `??`、类型收窄（`typeof`/`instanceof`/判别字段/`in`）、getter/setter | getter/setter 编译为方法调用，可内联 |

### 1.2 动态特性：取舍与性能警告

ts-lite 是 TypeScript 的子集。对于会让布局在编译期无法确定的特性，按下面的标准取舍：

- **支持**：常用，且代价只落在用到它的那个值、那一行上。会变慢的给出性能警告。
- **不支持**：满足以下任一条——
  1. 代价会**扩散**到不相关的代码（例如修改原型会让整个类的所有方法调用变慢）；
  2. 需要在运行时**内嵌编译器**；
  3. 现代 TS 中**很少使用**，且有直接的静态替代写法。

  不支持的特性在编译时报错，并给出替代写法。

#### 1.2.1 代价分级

| 级别 | 含义 | 默认诊断 |
|------|------|----------|
| **P0** | 纯语法糖或编译期即可消解，无运行时代价 | 无 |
| **P1** | 局部的小开销：一次哈希查找、一次间接调用、一次空值检查 | `info`（默认不显示，`--perf-verbose` 时显示） |
| **P2** | 明显开销：值装箱、按名查找属性、运行时类型检查，通常比静态写法慢 3~20 倍 | `warning` |

#### 1.2.2 支持的动态特性

| 特性 | 实现方式 | 级别 |
|------|----------|------|
| `var`、`namespace`、`declare global`、getter/setter | 语法层面消解 | P0 |
| 条件类型、映射类型、模板字面量类型 | 泛型全部单态化，类型检查器把它们求值成具体类型后擦除 | P0 |
| 交叉类型构造值（`{...a, ...b}` 得到 `A & B`） | 生成合并后的匿名结构体 | P0 |
| 可选属性上的 `delete obj.x` | 等价于置空 | P0 |
| 字面量路径的动态 `import()` | 编译期解析，运行时延迟加载 | P0 |
| `keyof T` 与 `obj[k]`（`k: keyof T`） | `k` 编译为小整数枚举，`obj[k]` 编译为按字段的跳转表 | P1 |
| 索引签名 `{[k: string]: T}`、`Record<string, T>` | 类型化哈希表 `Dict<T>`，值按 `T` 的表示存储、不装箱 | P1 |
| `bigint` | 堆上任意精度整数（小值内联） | P1 |
| 抛出非 `Error` 值 | 装箱为通用 `Value`；`catch (e)` 的 `e` 本来就是 `unknown` | P1 |
| `this` 参数、`call`/`apply`/`bind` | `this` 作为隐式首参；`bind` 生成闭包 | P1 |
| `Object.keys/values/entries/assign`（随标准库实现，见 8.2） | 类实例使用编译期生成的字段元数据（P1）；动态对象按形状遍历（P2） | P1 / P2 |
| **显式的 `any`** | 通用 `Value` 表示，一切操作走动态运行时（见 3.9）；赋给静态类型变量时插入检查型转换 | P2 |
| 不安全转换 `x as unknown as T` | 变为运行时检查转换：目标是类时比较 `TypeDesc`；目标是接口/对象类型时做结构检查并生成 itable；失败抛 `TypeError` | P2 |
| 动态对象上增删属性 | 赋给 `any` 的对象字面量是动态对象，可以增删属性（隐藏类迁移，`delete` 后转为字典模式） | P2 |

#### 1.2.3 不支持的特性

| 特性 | 不支持的原因 | 替代写法 |
|------|--------------|----------|
| `eval`、`new Function` | 需要运行时内嵌编译器；直接 `eval` 还会让所在函数的局部变量全部搬到堆上 | 写成普通函数；需要运行时加载脚本时，由 Rust 宿主调用 `vm.load_file` 加载新模块 |
| 非字面量路径的动态 `import()` | 需要运行时编译 | 用字面量路径，或由宿主加载 |
| 运行时修改原型（`C.prototype.m = …`、`Object.setPrototypeOf`、`__proto__`） | 代价扩散：整个类及其子类的方法调用都要变成动态分派 | 继承、组合，或把可替换的行为声明为函数类型的字段 |
| 给类实例或静态类型对象添加未声明的属性 | 代价扩散：所有对象都得能挂额外属性表 | 声明可选字段，或使用 `Map`；经由 `any` 尝试时运行时抛 `TypeError` |
| `delete` 非可选属性 | 破坏类型 | 声明为可选属性或 `T \| null` |
| `Proxy`、`Reflect`、`Object.defineProperty` | 很少使用；`Proxy` 会让被代理对象的一切操作都变成间接调用 | getter/setter、显式的包装类 |
| 装饰器 | 嵌入场景很少使用；改变形状的装饰器会让类布局不确定 | 显式调用包装函数（如有需求，后续可考虑支持不改形状的方法装饰器） |
| `arguments` | 现代 TS 已用剩余参数取代 | `...args: T[]` |
| 稀疏数组（越过 `length` 写入、不可空元素类型的 `new Array(n)`） | 每次读取都要检查空洞 | `new Array(n).fill(x)`、`Array.from({ length: n }, f)`；稀疏数据用 `Map<number, T>` |
| 以 `symbol` 为键的属性 | 很少使用（内置的 `Symbol.iterator` 等由编译器直接识别，仍然支持） | 字符串键或 `Map` |
| 隐式 `any`（函数参数未标注类型） | 会在不知不觉中产生大量动态代码 | 标注类型；确实需要动态值时显式写 `any` |
| `with` | 严格模式下本来就不合法 | — |

```
error[TSL1010]: modifying a class prototype at runtime is not supported
  --> src/patch.ts:8:1
   |
 8 | Order.prototype.total = function () { ... };
   | ^^^^^^^^^^^^^^^^^^^^^ prototype of 'Order' is modified here
   |
   = reason: every method call on 'Order' and its subclasses would become dynamic
   = help: declare 'total' as a method of 'Order', or as a field of function type
```

#### 1.2.4 性能警告的形式与控制

```
warning[TSL-P2001]: property access on 'any' uses dynamic lookup
  --> src/order.ts:42:17
   |
42 |     const price = item.price * qty;
   |                   ^^^^^^^^^^ 'item' has type 'any'
   |
   = cost: P2, about 5-20x slower than a typed field access
   = help: give 'item' a type, e.g. `interface Item { price: number }`
```

- **项目配置**（`tslite.json`）：

  ```jsonc
  {
    "perf": {
      "report": "warn",          // P2 的默认级别：off | info | warn | error
      "allow": ["TSL-P2001"]     // 按警告码放行
    }
  }
  ```

- **就地放行**：`// @tsl-allow TSL-P2001` 作用于下一行，`// @tsl-allow-file TSL-P2001` 作用于整个文件。放行注释必须写明警告码，防止一行注释把所有警告都压掉。
- **严格模式**：`--deny-dynamic` 把所有 P2 当作错误，得到“纯静态子集”，适合性能关键的模块。可以按目录配置，例如 `src/core/**` 严格、`scripts/**` 宽松。
- **性能报告**：`tsl check --perf-report` 按函数汇总动态用法，并标出位于循环内的动态用法（这些最值得先改）。
- **运行时统计**（调试构建）：可开启内联缓存统计，列出未命中最多的动态访问点，与编译期报告对照。

### 1.3 数值类型

TS 只有 `number`（f64）。要达到 Go 的性能必须有真正的整数。由于不依赖 tsc，ts-lite 直接把它们作为**编译器内建类型**，不需要任何声明文件或品牌类型技巧：

| 类型 | 表示 |
|------|------|
| `number` / `f64` | 64 位浮点（`f64` 是 `number` 的别名） |
| `f32` | 32 位浮点 |
| `i32` / `i64` | 32 / 64 位有符号整数 |
| `u8` | 8 位无符号整数（主要用于字节数组） |

规则：

- 整数溢出按二进制补码回绕（与 Go 一致）；整数的 `/` 是截断除法，除零抛 `RangeError`；`%` 对整数是取余。
- **字面量按上下文定型**：`let i: i32 = 0`、`f(1)`（参数为 `i64`）都无需转换；没有上下文时，整数字面量与小数字面量都是 `number`。
- **只允许无损的隐式拓宽**：`u8 → i32 → i64`、`i32 → f64`、`f32 → f64`。其余转换（如 `number → i32`、`i64 → i32`）必须显式写 `i32(x)` 等内建转换函数，编译器给出明确的错误和修改建议。这与 Go、Swift 一样，避免了“看似整数运算，实际走浮点”的隐蔽性能问题。
- 未标注的 `number` 永远是 f64（IEEE 754）。
- **显式转换的语义**（已实现）：浮点转整数时先向零截断，再按 2^32 / 2^64 取模回绕，`NaN` 与无穷变为 0（与 JS 的 `ToInt32` 一致，因此 `i32(x)` 与 `x | 0` 结果相同）；转 `u8` 保留低 8 位。转换函数的参数单独定型，`i32(4294967297)` 先得到 `number` 再转换，而不要求字面量本身放得进 `i32`。其他内建转换：`f64(x)` / `Number(x)`（字符串按数字字面量解析，失败为 `NaN`）、`String(x)`、`Boolean(x)`（真值规则）。
- **优化（后续阶段）**：对 `number` 类型的循环变量做整数范围推断，证明安全时降级为 i32/i64。

`bigint` 支持，代价见 1.2。

### 1.4 不依赖 tsc

ts-lite 不使用官方 TypeScript 编译器（tsc）或 Node.js 做任何事情——既不参与执行，也不参与类型检查或测试：

- **语法**沿用 TypeScript，由 oxc 解析（2.2），因此现有的语法高亮、格式化工具仍然可用。
- **类型规则以本文档为准**。大方向与 TS 一致（结构化类型、类型收窄、泛型），但不追求与 tsc 逐条一致：tsc 的历史包袱与边角规则可以不实现，ts-lite 自己的需要（内建整数类型、1.5 中的语义）可以直接加入。
- **内建声明**：语言内建（8.1）的类型声明放在 `prelude/` 中，用 TS 声明语法书写，由 ts-lite 自己的编译器读取，不是给 tsc 用的。
- **编辑器支持**：由 ts-lite 自带的语言服务器 `tsl-lsp`（LSP 协议）提供诊断、悬停类型、跳转定义与补全，与编译器共用同一套前端。在 VS Code 中使用时，需要在工作区关闭内置的 TypeScript 检查（`"typescript.validate.enable": false`），否则它会把 `i32` 等内建类型报为错误。
- **没有兼容性承诺**：ts-lite 接受的程序不保证 tsc 也接受，反之亦然。不支持的特性（1.2.3）报明确的错误并给出替代写法；ts-lite 额外的检查只给警告。

### 1.5 ts-lite 自定义的运行时语义

由于不需要兼容 JS，以下语义按强类型语言重新定义：

| 场景 | JS 的行为 | ts-lite 的行为 |
|------|-----------|----------------|
| 整数类型溢出 | 无整数类型 | 二进制补码回绕（同 Go） |
| 数组越界读 | 返回 `undefined` | 抛 `RangeError` |
| `null` / `undefined` | 两个不同的值 | 运行时是同一个空值 |
| `==` | 带隐式类型转换 | 等同于 `===`（包括 `any` 值之间的比较：比较 tag 与内容，不做转换） |
| 隐式转换 | 规则复杂 | 只保留以下几种，且规则固定：`str + x` 把 `x` 格式化为字符串；一元 `+str` 解析为数字（失败为 `NaN`）；条件判断中 `false`、空值、`0`、`NaN`、`""` 为假，其余为真。都是 P0。**当前实现（M0）**：`&&` / `||` 的结果总是 `boolean`（操作数按真值规则判断），尚不返回操作数本身的值 |
| 字符串编码 | UTF-16 | UTF-8，`length` 与下标按字节计（同 Go/Rust），见 3.7 |
| `Map`/`Set` 键比较 | SameValueZero | 值类型按值、字符串按内容、对象按引用 |
| 对象属性枚举顺序 | 复杂规则 | 类实例按字段声明顺序（父类在前）；动态对象按插入顺序 |
| `typeof` | 运行时字符串 | 静态类型的值在编译期求值；`any`/`unknown` 运行时查 tag |

---

## 2. 整体架构

```
              ┌────────────── 编译前端（纯 Rust，无 unsafe） ──────────────┐
 .ts 源码 ──▶ │ Parser ──▶ AST ──▶ 名称解析 ──▶ 类型检查 ──▶ HIR（带类型）│
              └───────────────────────────────┬────────────────────────────┘
                                              ▼
                                 单态化 + 降级（lowering）
                                              ▼
                              ┌──────── MIR（类型化 SSA） ────────┐
                              │  优化：内联、常量折叠、DCE、       │
                              │  边界检查消除、逃逸分析、LICM      │
                              └───────────────┬───────────────────┘
                     ┌────────────────────────┼────────────────────────┐
                     ▼                        ▼                        ▼
          寄存器字节码生成器          Cranelift JIT 后端         （可选）Cranelift AOT
                     │                        │                    → .o / 缓存
                     ▼                        ▼
             解释器（Tier 0）          原生机器码（Tier 1）
                     └──────────┬─────────────┘
                                ▼
                 运行时：GC 堆 / 字符串 / 集合 / 异常 / 宿主绑定
```

### 2.1 Crate 划分

按功能划分 crate，所有 crate 平铺在 `crates/` 下，以名字前缀区分职责。

```
ts-lite/
├── Cargo.toml          # workspace（edition = "2021"，resolver = "2"）
├── .rustfmt.toml       # 见 2.3
├── crates/
│   ├── tsl-diagnostics # 诊断：源码位置、错误码（TSLxxxx / TSL-Pxxxx）、终端渲染
│   ├── tsl-syntax      # 解析：封装 oxc_parser，产出 AST；检测 1.2.3 中不支持的语法
│   ├── tsl-types       # 名称与模块解析、类型检查、类型收窄、性能警告判定
│   ├── tsl-hir         # 类型化 HIR 定义，AST → HIR 降级
│   ├── tsl-mir         # MIR 定义，HIR → MIR，单态化
│   ├── tsl-opt         # MIR 优化 pass（内联、逃逸分析、边界检查消除、写屏障消除等）
│   ├── tsl-bytecode    # 字节码格式，MIR → 寄存器字节码
│   ├── tsl-interp      # 字节码解释器
│   ├── tsl-jit         # MIR → Cranelift IR → 机器码
│   ├── tsl-gc          # 页分配器、span、标记 / 清扫、写屏障、pacer
│   ├── tsl-runtime     # 对象模型、TypeDesc、字符串、数组、Dict、Value / DynObject、IC、异常、语言内建
│   ├── tsl-abi         # 稳定的 C ABI：repr(C) 描述符与函数表，零依赖（6.8）
│   ├── tsl-host        # 静态链接的宿主绑定：类型映射 trait、ModuleDef、TypedFunc、Local / Root
│   ├── tsl-macros      # 过程宏：#[ts_module]、#[ts_fn]、#[derive(TsClass)]、#[derive(TsValue)]
│   ├── tsl-native      # 原生模块 SDK：动态链接模块（cdylib）唯一需要依赖的 crate，不含 VM
│   ├── tsl-loader      # 加载动态原生模块、ABI 版本校验
│   ├── tsl-driver      # 编译流水线编排、模块图、编译缓存、执行模式选择
│   ├── ts-lite         # 对外门面：Vm、VmConfig、Module、错误类型，统一 re-export
│   ├── tsl-cli         # 命令行：tsl run / tsl check / tsl dts
│   └── tsl-lsp         # 语言服务器（LSP）：诊断、悬停、跳转、补全，复用前端
├── prelude/            # 语言内建的类型声明（TS 声明语法，由 ts-lite 编译器读取）
├── tests/              # 语言测试（期望输出快照）、解释器 / JIT 差异测试
├── benches/            # 与 Go / Lua 等对比的基准
└── docs/
```

依赖分层（箭头表示“依赖于”，只允许自上而下）：

```
                  tsl-cli   tsl-lsp
                          │
                       ts-lite ─────────────┬──────────────┐
                          │                 │              │
                      tsl-driver        tsl-host       tsl-loader
          ┌───────────┬───┴──────┬─────────┐ │              │
      tsl-types    tsl-opt  tsl-interp  tsl-jit            │
          │           │          │         │ │              │
      tsl-syntax   tsl-mir   tsl-bytecode  │ │              │
          │           │          │         │ │              │
          │        tsl-hir       └──── tsl-runtime ─────────┤
          │           │                    │                │
     tsl-diagnostics ─┘                 tsl-gc           tsl-abi ◀── tsl-native ◀── tsl-macros
```

约束：

- **编译器与运行时互不依赖**：前端、中端 crate 不依赖 `tsl-runtime` / `tsl-gc`；运行时不依赖编译器。二者只通过 `tsl-bytecode` 的格式和 `tsl-jit` 产出的代码对象衔接，便于分别测试。
- **`tsl-abi` 零依赖**，`tsl-native` 只依赖 `tsl-abi`：动态链接的原生模块里不会再带一份 VM 或 GC。
- **`tsl-macros` 同时服务两种链接方式**：生成的胶水代码面向 `tsl-abi` 的描述符格式（6.8），静态链接时由 `tsl-host` 直接注册，动态链接时由 `tsl-native` 导出。

`ts-lite` 门面的 feature：

| feature | 默认 | 作用 |
|---------|------|------|
| `jit` | 开 | 链接 `tsl-jit` 与 Cranelift；关闭后只有解释器（WASM、iOS） |
| `native-dylib` | 开 | 链接 `tsl-loader`，允许加载动态原生模块；不支持动态加载的平台关闭 |
| `concurrent-gc` | 开 | 后台标记线程；关闭后为增量标记（4.5） |
| `pointer-compression` | 关 | 指针压缩（4.4），后续阶段 |

### 2.2 关键技术选型

| 组件 | 选择 | 理由 |
|------|------|------|
| Parser | **oxc_parser** | 目前最快的 Rust TS 解析器，AST 完整，维护活跃；只取语法层，不依赖其语义分析 |
| 类型检查 | **自研** | 不依赖 tsc。类型规则以本文档为准，不必复刻 tsc 的边角规则，规模可控；分阶段实现：先做静态核心（预计 1~2 万行），条件类型、映射类型等高级特性随后补齐 |
| JIT 后端 | **Cranelift** | 纯 Rust、编译速度快、支持 x86_64 / aarch64 / riscv64 / s390x；生成代码质量约为 LLVM -O2 的 70%~90%，足以达到 Go 级别 |
| 解释器 | **自研寄存器 VM** | 见第 5 节 |
| GC | **自研精确式、并发三色标记-清除、不移动、不分代（参照 Go）** | 见第 4 节 |

> 为什么不是 LLVM：LLVM 依赖重、编译慢、交叉编译麻烦，不适合作为可嵌入库的 JIT。若将来需要极致性能，可加一个可选的 LLVM AOT 后端，共享同一份 MIR。

### 2.3 工程规范

- **Rust edition**：2021。
- **工具链分工**：**只有格式化用 nightly，编译与测试一律用 stable**（在 workspace 中声明 MSRV）：

  | 用途 | 工具链 | 命令 |
  |------|--------|------|
  | 编译 | stable | `cargo build --workspace` |
  | 测试 | stable | `cargo test --workspace` |
  | 静态检查 | stable | `cargo clippy --workspace --all-targets -- -D warnings` |
  | 格式化 | nightly | `cargo +nightly fmt --all` |

- **格式化**：使用 nightly 的 rustfmt，因为下面的配置项（`imports_granularity`、`group_imports`、`wrap_comments`、`normalize_comments`、`format_code_in_doc_comments`）都是 rustfmt 的不稳定选项，stable 版会忽略它们：

  ```sh
  rustup toolchain install nightly --component rustfmt
  cargo +nightly fmt --all            # 格式化
  cargo +nightly fmt --all -- --check # CI 检查
  ```

  仓库中不放 `rust-toolchain.toml`，以免把编译和测试也锁到 nightly。

- **`.rustfmt.toml`**（放在仓库根目录）：

  ```toml
  edition = "2021"
  newline_style = "unix"
  # comments
  normalize_comments = true
  wrap_comments = true
  format_code_in_doc_comments = true
  # imports
  imports_granularity = "Crate"
  group_imports = "StdExternalCrate"
  # report
  #report_fixme="Unnumbered"
  #report_todo="Unnumbered"
  ```

---

## 3. 类型系统到运行时表示的映射

这是性能的根本。**每一个静态类型都对应一个确定的机器表示。**

### 3.1 值表示

| TS 类型 | 运行时表示 | 大小 |
|---------|-----------|------|
| `boolean` | `u8`（0/1） | 1 |
| `number` / `f64` | `f64` | 8 |
| `i32` / `i64` / `u8` / `f32` | 对应机器类型 | 4/8/1/4 |
| `string` | `GcRef<Str>`（不可变） | 8 |
| `class C` 实例 | `GcRef<C>`，指向定长结构体 | 8 |
| `T[]` | `GcRef<Array<T>>`，元素**按 T 的表示内联存储**（`number[]` 即 `Vec<f64>`） | 8 |
| `C \| null` | 可空指针（null = 0），无额外开销 | 8 |
| `number \| null` 等 | `Option` 风格：值 + tag | 16 |
| 一般联合 / `unknown` | 见 3.3 | 16 |
| 函数类型 | `GcRef<Closure>`（函数指针 + 捕获环境） | 8 |
| 接口类型 | 胖指针：`(data: GcRef, itable: *const ITable)` | 16 |
| 元组 `[A, B]` | 不可逃逸时拆成标量；否则堆上定长结构体 | — |
| 对象字面量类型 `{x: number}` | 匿名结构体（等价于编译器生成的类） | 8 |

启用指针压缩（4.4）时，表中 8 字节的引用变为 4 字节，接口胖指针变为 8 字节。

### 3.2 对象布局

```
对象头 (8 字节)                    ← type_id: u32 + aux: u32，标记位不在头里（见 4.4）
├─ field_0: f64                   ← 父类字段在前，子类字段追加在后
├─ field_1: GcRef<Str>            ← 同一层级内按对齐从大到小重排，减少 padding
└─ field_2: i32
```

- 字段偏移在编译期确定，`obj.x` = 一条带偏移的 load 指令。
- 类型描述符（`TypeDesc`）通过 `type_id` 查表得到，包含：大小、size class、是否含指针（决定放入 scan 还是 noscan span）、GC 指针位图、vtable、已实现接口列表、字段元数据（含声明顺序）、类名（调试用）。
- `instanceof` = 比较类型描述符链（深度固定，可用 Cohen 显示表做到 O(1)）。
- **当前实现（M1.3a）**：
  - 对象头的 `type_id` 是该类注册到 GC 的类型号，同时用来查找类（类号 = 类型号 − 第一个类的类型号）；对象头 `aux` 暂不使用。
  - 布局在 MIR 阶段计算：父类布局原样保留，本类字段按大小从大到小排列以减少填充（`u8`/`boolean` 1 字节，`i32`/`f32` 4 字节，`i64`/`number`/引用 8 字节），对象大小按 8 字节对齐；含引用字段的类注册为 scan 类型，只含数值字段的类为 noscan。
  - 每个实例方法占一个 vtable 槽位，子类覆盖时复用父类的槽位。调用点做类层次分析：没有任何子类覆盖该槽位时直接静态调用，否则按接收者类的 vtable 间接调用；`super.m()` 总是静态调用父类实现。
  - `instanceof` 目前沿父类链逐级比较（Cohen 显示表留到优化阶段）。
  - 构造函数编译为普通函数，第一个参数是新对象：`new C(args)` = 分配清零的对象 + 调用构造函数。参数属性与字段初始化器在构造函数开头执行，派生类则在 `super(...)` 之后执行；派生类构造函数必须在顶层调用一次 `super(...)`。
  - 每个字段都必须有初始化器、是参数属性，或在构造函数顶层以 `this.x = ...` 赋值，否则报 `TSL3005`。构造期间若在赋值前读取引用字段，运行时抛 `TypeError`（引用字段读取会检查是否仍为 0）。
  - 静态字段是模块级全局变量，在模块初始化代码中、按类声明所在的位置初始化；静态方法是普通函数。
  - 支持 `private` / `protected` / `public`（包括 `#name` 私有字段）、`readonly`（只能在本类构造函数中通过 `this` 赋值）、`abstract` 类与方法（不能实例化抽象类；具体类必须实现所有抽象方法）。
  - 尚未实现：getter/setter、把方法当作值使用、类表达式与嵌套类、泛型类、`implements`（M1.3b）。

### 3.3 联合类型

| 形态 | 表示 |
|------|------|
| `T \| null`（T 为引用类型） | 可空指针 |
| `T \| null`（T 为值类型） | `{ tag: u8, value: T }` |
| 全部成员都是类、且都是某个基类的子类 | 基类指针 + `instanceof` 收窄 |
| 可辨识联合（每个成员都是带字面量判别字段的类/对象类型） | 共享对象头的指针；判别字段编译为对象头里的小整数，`switch (x.kind)` 编译为跳转表 |
| 字面量联合 `'a' \| 'b' \| 'c'` | 编译为小整数枚举，字符串仅在需要时物化 |
| 其他（如 `string \| number`、`unknown`） | 通用 `Value`：`{ tag: u32, payload: u64 }`（16 字节），收窄时检查 tag |

### 3.4 接口与结构化类型

TS 的接口是结构化的：任何形状匹配的类都满足接口。采用 **Go 的做法**：

1. 当一个具体类型 `C` 的值被**转换**成接口类型 `I` 时（赋值、传参），编译期已知 `C` 和 `I`，生成或复用一张 `ITable(C, I)`：方法指针数组 + 字段偏移数组。
2. 接口值是胖指针 `(data, itable)`。
3. `i.method()` = 从 itable 取函数指针间接调用；`i.field` = 从 itable 取偏移再 load。
4. 接口到接口的转换（`I → J`）如果 J 是 I 的子集，编译期即可从 I 的 itable 生成 J 的 itable 映射；否则走运行时全局缓存（`(TypeDesc, InterfaceId) → ITable`）。

优化：MIR 层做去虚拟化——当接收者的具体类型可推断时直接静态调用并可内联。

**当前实现（M1.3b）**，与上面设计的差异：

- **接口值是普通的对象指针（8 字节），不是胖指针。** 经接口访问成员时，从对象头的 `type_id` 得到类号，再查一张稠密表 `itable_index[类 × 接口]` 得到 itable（字段的偏移/大小/是否引用，方法的实现函数）。代价是每次访问多两次读取；好处是接口值与类引用一样大小、可以直接存入数组和字段，不需要转换。
- itable 在编译期为“程序中被动态访问的每个接口类型 × 每个按结构满足它的具体类”全部生成，因此接口到接口的转换、类到接口的转换在运行时都不需要任何操作。
- 兼容性是结构化的：类或接口类型要具备目标的每个属性（类型完全相同）和每个方法（参数与返回类型完全相同）。`implements` 子句在编译期校验，不影响运行时。
- 声明的接口（`interface`，支持 `extends` 合并成员）与对象类型字面量（`{ x: number }`、类型别名 `type P = {...}`）都按此处理；只有属性的对象类型按“属性名 + 类型”驻留，结构相同即为同一类型。
- 对象字面量编译为按形状去重的匿名类的实例：有期望类型时按期望类型的属性构造，多余或缺少属性报错；没有期望类型时推断为对象类型。属性值按源码顺序求值。对象字面量还不能提供方法（需要 M1.4 的函数值），也不能赋给类类型（类是名义类型，需用 `new`）。
- 尚未实现：可选属性（需要联合类型与 `null`）、泛型接口、索引签名。

### 3.5 泛型

- **全部单态化**：`function max<T>(a: T[]): T` 对 `number[]` 和 `string[]` 各生成一份代码。
- 为了控制代码膨胀，按**表示**而不是按类型去重：所有引用类型参数（类、字符串）共享一份实例（都是 `GcRef`），只在需要类型特定操作时传递隐藏的 `TypeDesc` 参数（类似 Go 的 GC shape stenciling）。
- 单态化在 MIR 生成阶段按需进行（从入口函数出发的可达实例化）。

**当前实现（M1.5）**，与上面设计的差异：

- 单态化在**类型检查阶段**进行：每组不同的类型实参生成一个实例（函数、类、接口、类型别名各自缓存），实例的声明在类型参数绑定到实参的环境中重新检查，因此 HIR 中不存在类型参数，后续阶段无需任何改动。同一问题在多个实例中报出的诊断会去重。
- 尚未按表示去重：每个实例生成独立的代码（M5 优化）。
- **泛型函数体只在被实例化时检查**：从未被调用的泛型函数中的错误不会报告。另外，函数体按具体类型检查，因此比 TS 宽松——对 `T` 的操作只要对实际类型合法即可，不要求约束允许；约束 `T extends X` 在实例化时检查（类型实参必须可赋给约束）。
- 类型实参可以显式写出，也可以从参数推断：先检查非 lambda 参数并与参数类型做结构匹配，再用已推断出的类型检查 lambda 参数（因此 `map(xs, (x) => ...)` 可以从 lambda 的返回值推断 `U`）。`new C(...)` 从构造函数参数推断。推断不出时报错，要求显式写出。
- 支持：泛型函数、泛型类（包括继承泛型类的实例 `extends Box<T>` / `extends Box<i32>`、实例之间相互引用）、泛型接口、泛型类型别名、类型参数约束。
- 尚未实现：泛型方法、泛型类的静态成员、泛型接口的 `extends`、把泛型函数当作值、类型参数默认值。

### 3.6 闭包

- 每个闭包 = 函数指针 + 捕获环境对象。
- 只读捕获按值拷贝；被修改的捕获变量提升到堆上的 `Box` 单元（逃逸分析可撤销）。
- 不捕获任何变量的箭头函数编译为普通函数指针，无分配。

**当前实现（M1.4）**：

- 函数类型 `(a: A) => R` 是驻留类型，兼容性要求参数与返回类型完全相同。
- 闭包对象 = 对象头（`aux` 存函数号）+ 每个捕获 8 字节。每个闭包函数在 GC 中注册自己的类型，只有引用类型的捕获和 box 是指针槽位。闭包函数的第 0 个参数是闭包对象本身，捕获通过它读取；调用函数值时从对象头取函数号后直接进入。
- **哪些变量放进 box** 由语法分析保守决定：在函数中（含嵌套函数）被赋值、且被嵌套函数引用的名字。box 是 16 字节的对象，按值是否为引用分为 scan / noscan 两种；被捕获的参数在函数入口装箱。`let`/`const` 每执行一次声明就创建一个新的 box，因此 `for...of` 的每次迭代有独立的变量。
- **与 JS 的差异**：C 风格 `for (let i = 0; ...; i++)` 头部的变量如果被闭包捕获，所有迭代共享同一个变量（JS 为每次迭代复制一份）。需要按迭代捕获时，在循环体内用 `const v = i;` 复制一份。
- 箭头函数中的 `this` 作为捕获变量处理（词法 `this`）；普通函数表达式中没有 `this`。
- 函数体内的函数声明等价于 `const name = function name(...) {...}`：不提升（不能在声明之前使用），但可以递归调用自身；递归引用需要写出返回类型。
- 顶层函数与宿主函数作为值使用时，生成一个转发参数的适配函数（每个函数只生成一个）；不捕获变量的闭包目前仍会分配闭包对象（“无分配”的优化留到 M5）。
- 参数未标注类型时，从期望的函数类型推断（如 `const f: (x: i32) => i32 = (x) => x * 2`），否则报隐式 `any` 错误。
- 尚未实现：把方法当作值（`obj.method` 不调用）、对象字面量中的方法简写。

### 3.7 字符串

- 存储：**UTF-8**，不可变；可选 rope 形式用于连续拼接（`s += x` 在循环中常见）。
- **当前实现（M1.1）**：字符串是 GC 堆上的 noscan 对象，对象头的 `aux` 存字节长度，UTF-8 字节紧随对象头；`s.length`（`i32`）与 `s[i]`（`u8`，下标可以是 `i32` 或整数值的 `number`，越界或非整数抛 `RangeError`）已实现；比较按 UTF-8 字节序进行；`number` 按 JS 的 `Number.prototype.toString` 规则格式化（`ryu-js`）。`for (const ch of s)` 按码点迭代（M1.2），每次产生一个新字符串。rope 尚未实现。
- 语义（同 Go/Rust，不采用 JS 的 UTF-16）：
  - `s.length` 是字节数，O(1)；
  - `s[i]` / `s.byteAt(i)` 返回 `u8`，O(1)；
  - `for (const ch of s)` 按 Unicode 码点迭代，`ch` 类型为 `string`；
  - `slice`/`substring` 按字节偏移，切在非字符边界上抛 `RangeError`；
  - 需要按字符处理时用 `s.chars()`、`s.charCount()`（字符串方法属于标准库，见 8.2；这里只定义语义）。
- 与 Rust 互通时 `&str` 双向零拷贝，无需转码。
- 字符串常量驻留（interning），字面量比较可退化为指针比较。

### 3.8 数组

- `T[]` 是 `{ header, len: u32, cap: u32, data: *mut T }`，元素按值内联。
- 越界读：**抛 `RangeError`**（与 Go 的 panic 一致）。`a[i]` 的类型就是 `T`，不会是 `T | undefined`；需要可空结果时用 `a.at(i): T | null`（标准库方法，见 8.2）。
- 写入 `a[a.length] = x` 允许（等价于 push）；更远的写入抛 `RangeError`（无空洞）。
- 边界检查消除：MIR 层对 `for (let i = 0; i < a.length; i++)` 模式消除检查。
- **当前实现（M1.2）**：
  - 布局：数组对象 24 字节（对象头的 `aux` 存长度，之后是缓冲区指针、容量、元素大小、是否为引用），元素存放在单独的缓冲区对象中，按类型内联（`u8`/`boolean` 1 字节，`i32`/`f32` 4 字节，`i64`/`number`/引用 8 字节）；扩容时只换缓冲区，数组对象地址不变。引用元素的缓冲区是 scan 对象，未使用的槽位始终为 0。
  - 下标可以是 `i32` 或整数值的 `number`（非整数抛 `RangeError`）；读越界抛 `RangeError`；写在 `length` 处等于 `push`，更远处抛 `RangeError`。
  - 语言内建只有 `length`、`push(...values)`（返回新长度）与 `pop()`；**空数组 `pop()` 抛 `RangeError`**（TS 中返回 `undefined`；待联合类型实现后再决定是否改为返回 `T | null`）。其他方法属于标准库。
  - `==` / `!=` 按引用比较。
  - `for...of` 在类型检查阶段降级为下标循环，循环条件每次重新读取长度。
  - 复合赋值与 `++` / `--` 的目标（数组与下标）只求值一次，且先于右侧求值，与 JS 的求值顺序一致。
  - 解释器的数组指令不按元素大小特化（运行时从数组对象读取元素大小），JIT 会按类型特化。

### 3.9 动态值与动态对象

1.2.2 中 P2 级别的特性都建立在这一层上。它与静态层之间只有三种 MIR 操作相连：`Box`（静态值→`Value`）、`Unbox`（检查型，`Value`→静态值，失败抛 `TypeError`）和 `CheckedCast`。静态代码的快路径因此不受影响。

**通用值 `Value`**：16 字节，`{ tag: u32, payload: u64 }`。tag 区分 boolean / f64 / i32 / i64 / string / bigint / 空值 / 类实例 / 动态对象 / 数组 / 函数等。`any` 与 `unknown` 都用它表示（区别只在编译期：`unknown` 必须先收窄）。

**动态对象 `DynObject`**：

```
GcHeader
shape: *Shape        ← 隐藏类：属性名 → 槽位下标；相同的添加顺序共享同一 Shape
slots: [Value; N]    ← 内联槽位
overflow: *[Value]   ← 超出内联容量后的扩展槽位
```

- 添加属性沿 Shape 转移树迁移；`delete` 或属性数超过阈值后转为字典模式（`hashbrown` 表）。
- 对象字面量赋给 `any` 时直接创建合适 Shape 的 `DynObject`；赋给静态类型时则是结构体，两者互不干扰。

**对类实例的动态访问**：每个类的 `TypeDesc` 都带有字段名 → (偏移, 类型) 表和方法表。通过 `any` 访问类实例时按这张表查找，读出的字段值装箱为 `Value`，写入时检查类型（类型不符抛 `TypeError`）。访问未声明的属性读到空值；写入未声明的属性抛 `TypeError`（见 1.2.3）。

**内联缓存（IC）**：每个动态属性访问点有一个缓存单元，依次经历：

1. 单态（Shape/TypeDesc → 槽位或偏移）；
2. 多态（最多 4 项）；
3. 超多态（退回全局哈希缓存）。

解释器把缓存单元放在指令旁的侧表里。JIT 生成的代码内联“比较 Shape → 命中则直接 load”，未命中时调用运行时辅助函数更新缓存单元。缓存是**数据而不是代码**：不改写机器码，也不需要 deopt。

---

## 4. 内存管理与 GC

目标：**内存占用小、分配快、GC 暂停短**。整体参照 Go 的运行时：并发三色标记-清除、不移动对象、不分代，靠逃逸分析减少短命对象，靠 pacer 控制堆增长。ts-lite 比 Go 多一个有利条件：每个 VM 只有一个执行线程（见 6.6），很多需要跨线程协调的地方可以简化。

### 4.1 目标

| 指标 | 目标 |
|------|------|
| STW 暂停 | p99 < 200µs，典型 < 50µs，与堆大小基本无关（只与栈深度有关） |
| 内存开销 | 默认配置（`gc_percent = 100`）下峰值堆 ≈ 2 × 存活数据；设置内存上限后在上限附近收紧 |
| GC 的 CPU 占用 | 标记期间后台标记的 CPU 约为 VM 线程的 25%（Go 的目标同样是 25%） |
| 空 VM 常驻内存 | < 1 MB（不含已编译模块；已编译模块可在 VM 间共享） |
| 分配快路径 | JIT 代码中内联，约 10 条指令，无函数调用 |

### 4.2 选型

| 方案 | 结论 |
|------|------|
| 引用计数 | 每次指针赋值都有开销，与“对标 Go”冲突；循环引用需额外收集器 → **不选** |
| 保守式扫描栈 | 与 Cranelift 寄存器分配配合差，且会误保留垃圾 → **不选** |
| 移动式 / 分代（复制年轻代） | 暂停可以很短，但需要读屏障或更新所有指针，与 Rust 侧持有原始指针冲突，实现复杂度高。Go 也没有采用 → **不选** |
| **精确式、并发三色标记-清除、不移动、不分代** | Go 的方案。暂停只有两个很短的 STW 阶段；不移动对象使 Rust 侧持有指针简单安全；短命对象主要靠逃逸分析消除 → **选用** |

### 4.3 堆布局与分配器

仿照 Go 的 mheap / mcentral / mcache 三层结构：

```
全局页分配器（进程内共享）
  └─ 以 64 KB arena 块为单位向操作系统申请 / 归还
       └─ 每个 VM 的堆
            ├─ span：连续的 8 KB 页，只存放同一种 size class 的对象
            │    ├─ alloc 位图：哪些槽位已分配
            │    └─ mark 位图：标记位（不在对象头里）
            └─ 大对象（> 32 KB）：单独占用若干页
```

- **约 40 个 size class**（8 B ~ 32 KB），按 Go 的方法选取，使每级的内部碎片不超过 12.5%。
- **scan / noscan 分离**：静态类型让编译器确切知道每种对象里有没有指针。不含指针的对象（`number[]`、`u8[]`、字符串内容、只有数值字段的类）放进 **noscan span**，GC 永远不扫描其内容，只置一个标记位。这一点比 Go 更彻底，因为 ts-lite 的大量数值数据都是不装箱的。
- **分配快路径**：每个 size class 当前有一个 span，用 alloc 位图的缓存字（同 Go 的 `allocCache`）找下一个空闲槽位。这一步内联进 JIT 代码与解释器的分配指令；span 用完时才调用慢路径。
- **页在 VM 之间流动**：每个 VM 的堆独立，便于隔离和销毁。但页来自进程内共享的页分配器，一个 VM 释放的页可以给另一个 VM 用，大量小 VM 时不会各自囤积内存。
- **归还操作系统**（同 Go 的 scavenger）：空闲超过一段时间的页用 `madvise(MADV_DONTNEED)` / `VirtualFree(MEM_DECOMMIT)` 归还；设置了内存上限时更积极地归还。
- **销毁 VM** 时整块归还它的所有页，不需要逐个对象释放。

### 4.4 对象头与紧凑布局

```
对象头（8 字节）
├─ type_id: u32      ← 类型描述符表的下标（而不是 8 字节指针）
└─ aux:     u32      ← 按类型复用：数组/字符串的长度、对象的 identity hash 等
```

- 标记位放在 span 的 mark 位图里，不占对象头，并且标记时不需要写对象本身，缓存更友好。
- 数组与字符串的长度复用 `aux`，比“头 + 单独的长度字段”省 8 字节。
- **字段重排**：编译器按对齐要求从大到小排列字段，减少 padding（例如 `boolean` 和 `i32` 字段会挤在一起）。字段的声明顺序另外记录在元数据里，`Object.keys`、调试器等仍按声明顺序显示。父类字段依然在前，以保证子类对象可以当作父类对象使用。
- **代价**：虚方法调用要先用 `type_id` 查表再取 vtable，多一次 load。去虚拟化（7.2）会消掉大部分虚调用，因此划算。

**指针压缩（可选 feature，后续阶段）**：参照 V8，把每个 VM 的堆放进一块预留的 4 GB 地址空间，堆内引用存为 32 位偏移。引用类型字段、引用数组的大小减半，指针密集的数据可省 30%~40% 内存；代价是每次读引用多一次加法，单个 VM 的堆不能超过 4 GB。是否启用由 feature 决定，嵌入 API 对两种模式保持一致。

### 4.5 并发标记

```
 mutator（VM 线程） ──────┬─[STW①]─────────────────────────────┬─[STW②]──────────▶
                         │ 开启写屏障、扫描栈                   │ 收尾、关闭写屏障
 后台标记线程      ───────┴── 并发标记（25% CPU）+ 分配时辅助 ──┴── 并发 / 惰性清扫 ──▶
```

1. **STW①（标记开始）**：VM 线程在最近的安全点停下，开启写屏障，扫描自己的栈、全局变量和宿主根集合，把它们指向的对象标灰。耗时只与栈深度和根数量有关，与堆大小无关。
2. **并发标记**：后台标记线程从灰色对象出发，按类型描述符的指针位图扫描，同时 VM 线程继续运行。标记期间新分配的对象直接标黑（同 Go）。
3. **STW②（标记结束）**：处理剩余的少量灰色对象，清理弱引用，关闭写屏障。
4. **清扫**：不需要暂停。分配器在用到某个 span 时先清扫它（惰性清扫），后台线程清扫其余 span。

**写屏障**：采用 Go 1.8 起使用的**混合写屏障**（Yuasa 删除屏障 + Dijkstra 插入屏障），对 `*slot = ptr` 同时标灰旧值和新值。它的好处是栈只需在 STW① 扫描一次，STW② 不必重新扫描栈，这正是 Go 能把暂停压到亚毫秒的关键。

- 只对**写入堆中的指针**加屏障：静态类型让编译器确切知道哪些写入是指针写入，`f64`、`i32` 等字段的写入没有屏障。写栈和寄存器也没有屏障。
- 对新分配对象的初始化写入不需要屏障（新对象已标黑），逃逸分析后的标量也没有屏障。
- 快路径是“load 全局 GC 阶段标志 + 一个预测正确的分支”。屏障在 MIR 层统一插入（`StoreField` 上的屏障标记），两个后端共享，优化 pass 可以合并或删除冗余屏障。

**`Value` 槽位**：16 字节的 `Value` 写入不是原子的，并发标记时可能读到 tag 与 payload 不一致的中间状态。处理方式是：写屏障已经标灰了新旧两个指针，标记线程对 `Value` 槽位里取出的指针再做一次校验（是否落在某个 span 内的合法对象起始位置），不合法则忽略。`DynObject` 按 Shape 扫描。

**没有线程或不想要后台线程的环境**（WASM、受限嵌入场景）：`mark_workers = 0` 时退化为**增量标记**，标记工作全部由分配时辅助（见 4.6）和安全点上的时间片完成，每片不超过设定的时长（默认 100µs）。算法与写屏障完全相同，只是执行者不同。

**后台线程的来源**：默认使用进程内共享的 GC 工作线程池（线程数可配置），多个 VM 共用，不会每个 VM 各开线程；宿主也可以提供自己的执行器。

### 4.6 GC 节奏控制（pacer）

参照 Go 的 `GOGC` + `GOMEMLIMIT` + mark assist：

- **`gc_percent`**（默认 100）：上一轮存活堆为 H 时，下一轮目标堆是 H ×（1 + gc_percent/100）。pacer 根据上一轮的标记速度和分配速度，**提前**启动标记，使标记恰好在堆达到目标时完成。
- **`memory_limit`**（软上限）：堆接近上限时，无论 `gc_percent` 是多少都提前回收、更积极地归还内存。为避免在上限附近反复 GC 导致卡死，GC 占用的 CPU 有上限（同 Go 的 50% 限制），超过就让堆暂时越过软上限。硬上限（6.7）超出时抛 `RangeError` 或中断执行。
- **分配时辅助（mark assist）**：标记进行中时，如果 VM 线程分配得比后台标记快，就按分配的字节数“欠债”，在分配慢路径上先替 GC 做一份相应的标记工作再继续。这样堆的超出量有上界，代价是分配密集的代码在标记期间会变慢一些，而不是出现长暂停。
- 嵌入 API 可以读取 GC 统计（暂停时间分布、堆大小、标记 CPU 占用），也可以在宿主空闲时主动调用 `vm.gc_hint_idle()`，让 GC 利用空闲时间完成标记。

### 4.7 安全点与根集合

- **安全点**：函数调用、分配慢路径、循环回边。回边上是一次标志位 load + 分支；与燃料计数、中断检查（6.7）共用同一个标志位，不额外增加开销。
- **当前实现（M1.1，解释器）**：STW 回收只会在“分配之后”的安全点发生（产生字符串的 `Conv`、`Concat`、宿主调用返回之后），因为只有分配会让堆增长；回边与调用处的安全点在并发 GC / 中断（6.7）实现时加入。每个函数的字节码带一张“引用寄存器表”（`ptr_regs`），回收时扫描所有帧的这些寄存器、引用类型的全局变量和字符串常量表。新帧入口会把非参数的引用寄存器清零，保证不会把之前帧遗留的值当作指针。寄存器的存活范围按整个帧保守计算（变量死亡后其引用仍会保留到函数返回），精确的存活分析在 M5 加入。宿主函数分配对象时不会触发回收，回收推迟到宿主调用返回后的安全点，所以宿主代码持有的原始引用在调用期间总是有效的。
- **根集合**：
  - 解释器：寄存器文件 + 帧中按字节码元数据标注的指针槽位；
  - JIT 代码：Cranelift 的 **user stack maps**（`declare_value_needs_stack_map`）在每个安全点记录存活指针所在的栈槽；
  - Rust 宿主：`Root<T>` 注册在根表中（见 6.4）；
  - 全局变量、模块常量、驻留字符串表。
- **正在执行宿主函数时**：VM 线程处于“VM 外”状态（类似 Go 的 syscall 状态），它在 TS 栈上的帧都停在调用边界，GC 可以直接扫描，不需要等宿主函数返回。长时间运行的 Rust 函数不会拖长 STW。

### 4.8 宿主对象的析构与弱引用

- 宿主对象（6.4）被回收时，其 Rust 数据的 `Drop` **不在清扫线程上执行**，而是放入析构队列，由 VM 线程在下一个安全点执行。这样宿主类型不需要满足 `Send`，`Drop` 里也可以安全地访问 VM。
- `WeakRef` / `WeakMap` 的清理在 STW② 中完成（只处理本轮发现失效的条目）。

### 4.9 减少分配（与 GC 同样重要）

Go 不分代也能有很好的表现，很大程度上是因为大量短命对象根本没有进堆。ts-lite 同样依赖编译器：

- **逃逸分析**：不逃逸的对象、元组、闭包环境做标量替换或栈分配。
- **值类型数组**：`number[]`、`i32[]` 等元素不装箱，一个数组只有一次分配。
- **字符串**：字面量驻留；拼接用 rope，避免循环中 `s += x` 反复复制；子串在合适时共享原字符串的内容（只引用、不拷贝，且仅在子串足够长时这样做，避免小子串拖住大字符串）。
- **闭包**：不捕获变量的箭头函数没有分配；内联后的 `map`/`filter` 回调不产生闭包对象。
- **接口值**：胖指针按值传递，不为接口转换额外分配。

### 4.10 调试与验证

- **`gc_stress`**：每次分配都触发一次完整 GC，暴露栈映射遗漏。
- **`gc_verify`**：每轮标记结束后，以 STW 方式重新做一次完整标记并比较结果，发现写屏障遗漏（并发 GC 最难查的一类 bug）。
- **堆转储**：按类型统计对象数量与字节数，用于排查内存占用。

### 4.11 演进路线

1. **v1（M1）**：最终的堆布局和分配器（span、size class、scan/noscan、侧位图）+ STW 标记-清除。布局一开始就定好，后续只加并发，不改布局。**已完成（M1.1，`tsl-gc`）**，与上文设计的差异：
   - arena 为 1 MiB，按自身大小对齐，第一页存放“页 → span”表，由对象地址经一次掩码和两次读取即可找到 span；arena 通过 Rust 全局分配器申请（Windows 上对齐分配会多占用提交额度，但未触碰的页不占物理内存），向操作系统归还时整块释放；“空闲页归还操作系统”（scavenger）尚未实现，但完全空闲的 arena 会被释放（保留一个以避免抖动）。
   - 32 个 size class（16 B ~ 8 KiB），8 KiB 以上为大对象，独占若干页；超过一个 arena 的对象使用专用的超大 arena。
   - 每个 VM 只有一个执行线程，因此没有 Go 的 mcache / mcentral 分层。
   - 节奏控制目前只有 `gc_percent` 与 `min_heap`（默认 100% 与 4 MiB）；`memory_limit`、mark assist 随并发 GC 实现。
   - 调试构建中，被回收的对象会被填充为 `0xdd`，配合 `gc_stress`（每次分配后都回收）让漏掉的根尽早暴露。
2. **v2（M3 之后）**：增量标记 + 混合写屏障 + pacer + mark assist。
3. **v3**：后台并发标记线程、并发清扫、内存上限、归还操作系统。
4. **v4（可选）**：指针压缩。

---

## 5. 执行引擎

### 5.1 两个后端共享 MIR

```
MIR（类型化 SSA，已完成单态化与优化）
 ├─▶ tsl-bytecode：寄存器分配（线性扫描到虚拟寄存器）→ 字节码
 └─▶ tsl-jit：逐指令翻译为 Cranelift IR → 机器码
```

由于没有推测优化，两个后端的**语义完全等价**，差异测试（differential testing）可以直接对比两者输出。

### 5.2 解释器（Tier 0）

- **寄存器式**字节码（而非栈式）：指令数少约 40%，更适合类型化代码。
- **类型特化指令**：没有通用 `ADD`，只有 `ADD_I32`、`ADD_F64`、`CONCAT_STR`……解释器无需检查类型 tag。
- 指令格式：定长 32 位（opcode 8 位 + 3×8 位寄存器）为主，宽操作数用扩展前缀。**当前实现（M0）**：指令是 Rust 的 `enum Op`（16 位寄存器号，每条约 8 字节），每个 MIR 变量对应一个寄存器，尚未做寄存器分配；紧凑编码与寄存器分配在 M5 优化阶段完成。实测（release，Windows x86_64）递归 `fib(32)`（约 700 万次调用）约 0.43 秒。
- 超级指令（superinstruction）：`LOAD_FIELD + ADD`、`CMP + JUMP_IF` 等常见组合合并。
- 分派方式：
  - 默认 `loop { match op { ... } }`，依赖 rustc 生成跳转表；
  - 可选 feature：基于 `become`（显式尾调用，Rust 稳定后）或函数指针表的 threaded dispatch。
- 帧：所有帧在一块连续的“寄存器栈”上，调用无堆分配。
- 预期性能：相比动态语言解释器有明显优势（无类型检查、无哈希查找），目标高于 Lua 5.4。

### 5.3 JIT（Tier 1）

- **不推测、不去优化**：JIT 只是把 MIR 编成机器码，所以它就是一个运行时内嵌的 AOT 编译器。
- 编译粒度：函数。
- 编译策略（可配置）：
  - `Eager`：模块加载时全部编译（服务器场景，启动慢一点，峰值最快）；
  - `Lazy`（默认）：函数首次调用时编译，调用存根（stub）指向编译器入口，编译完成后回填；
  - `Tiered`：先解释执行，调用计数 / 回边计数超过阈值后在后台线程编译，下次调用切换（不需要 OSR 的情况下实现简单；长循环通过回边计数触发 OSR 作为后续工作）。
- 解释器与 JIT 代码可以**互相调用**：统一调用约定通过一层小的转接桩（trampoline）处理，使混合执行成为可能。
- 代码缓存：可选将 Cranelift 生成的机器码按（源码哈希, 编译器版本, CPU 特性）缓存到磁盘，二次启动免编译。

### 5.4 JIT 可用性

```rust
pub enum ExecMode {
    Auto,         // 默认：能 JIT 就 JIT，否则解释
    Interpreter,  // 强制解释
    Jit(JitConfig),
}
```

- 编译期：`ts-lite` 的 `jit` feature 关闭时完全不链接 Cranelift（减小体积，适配 wasm32 / iOS）。
- 运行期：`Auto` 模式下尝试分配可执行内存（`mmap` + `mprotect` / `VirtualAlloc`），失败则回退解释器，并通过日志告知。
- 支持 W^X：代码先写入 RW 页，完成后切换为 RX；Apple Silicon 上使用 `pthread_jit_write_protect_np`。

### 5.5 异常

- 不使用平台栈展开（与 Cranelift、与 Rust 宿主的 panic 机制都难以配合）。
- 采用**返回值传播**：每个可能抛出的函数返回时带一个“挂起异常”标志（存放在 VM 上下文中），调用点检查标志后跳转到对应的 catch 块或继续向上返回。
- 编译器做“不会抛出”分析：纯数值函数、不调用可抛函数的叶子函数不生成检查，开销为零。
- 实测上这种方案在类型化代码中开销很小（一次 load + 预测正确的分支），且实现简单、两个后端统一。

### 5.6 async/await（第二阶段）

- `async` 函数在 MIR 层被转换为状态机（与 Rust 的 async 降级同理），帧数据在堆上。
- `Promise<T>` 是运行时内置类型。
- VM **不内置事件循环**：宿主实现 `Executor` trait 来驱动；同时提供 `ts_lite::tokio` 适配（feature 控制），使 TS 的 `Promise` 可以直接 `.await` 成 Rust `Future`，反之亦然。

---

## 6. Rust 互操作（嵌入 API）

这是本项目的一等公民。设计原则：**类型信息从 Rust 流向 TS（编译器直接读取宿主模块的签名），调用路径无序列化、无装箱。**

### 6.1 基本使用

```rust
use ts_lite::{Vm, VmConfig, TypedFunc};

fn main() -> ts_lite::Result<()> {
    let mut vm = Vm::new(VmConfig::default());

    // 静态链接的宿主模块（见 6.2）
    vm.register_module(host::math_ext())?;

    // 动态链接的原生模块（见 6.8）
    vm.load_native("plugins/libimage_ext.so")?;

    // 编译并加载
    let module = vm.load_file("scripts/main.ts")?;

    // 强类型获取 TS 导出函数：签名在加载时与 TS 声明对照校验
    let add: TypedFunc<(i32, i32), i32> = module.get_func(&vm, "add")?;
    let r = add.call(&mut vm, (1, 2))?;
    assert_eq!(r, 3);
    Ok(())
}
```

### 6.2 从 TS 调用 Rust 函数

```rust
use ts_lite::prelude::*;

#[ts_module(name = "host:math")]
mod math_ext {
    /// 自动生成 TS 声明：export function clamp(x: number, lo: number, hi: number): number;
    #[ts_fn]
    pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
        x.max(lo).min(hi)
    }

    /// 可访问 VM 上下文；返回 Result 时 Err 会变成 TS 侧的异常
    #[ts_fn]
    pub fn read_config(cx: &mut Cx, key: &str) -> Result<String, HostError> {
        cx.data::<AppState>().config.get(key).cloned().ok_or(HostError::not_found(key))
    }
}
```

```ts
// main.ts
import { clamp, readConfig } from "host:math";
export function add(a: i32, b: i32): i32 { return a + b; }
```

- 宏在编译期生成：参数 / 返回值的转换胶水代码 + 函数签名描述。模块注册到 VM 后，编译器直接用这份签名检查 `import` 它的 TS 代码，不需要任何声明文件。
- JIT 模式下，宿主函数通过**直接 native 调用**（Cranelift 按 SystemV/Win64 ABI 直接调用 `extern "C"` 胶水函数），没有解释器式的参数数组打包。
- 命名转换：Rust `snake_case` 自动映射为 TS `camelCase`（可用 `#[ts_fn(name = "...")]` 覆盖）。

### 6.3 类型映射表

| Rust | TS | 传递方式 |
|------|----|---------|
| `bool` | `boolean` | 值 |
| `i32` / `i64` / `u8` / `f32` | `i32` / `i64` / `u8` / `f32` | 值 |
| `f64` | `number` | 值 |
| `&str` | `string` | 借用，零拷贝（调用期间有效） |
| `String` | `string` | 返回时拷贝进 GC 堆 |
| `Option<T>` | `T \| null` | |
| `Vec<T>` / `&[T]` | `T[]` | `&[T]`（数值类型）零拷贝借用；`Vec` 拷贝 |
| `HashMap<K, V>` | `Map<K, V>` | 拷贝（`Map` 属于标准库，下一阶段提供） |
| `#[derive(TsValue)] struct` | 生成 `interface`（按值拷贝的数据对象） | 拷贝 |
| `#[derive(TsClass)] struct` | 生成 `class`（不透明宿主对象，方法回调 Rust） | 句柄 |
| `Result<T, E: Into<HostError>>` | `T`，错误变为抛出的 `Error` | |
| `Gc<T>` / `Root<T>` | 对应 TS 引用类型 | 句柄 |
| `ts_lite::Value` | `any` / `unknown` | 值（16 字节）；可用 `value.get("field")`、`value.call(...)` 动态访问 |
| `TsFunc<Args, Ret>` | 函数类型 `(…) => Ret` | 句柄，可在 Rust 中回调 |

### 6.4 宿主对象与句柄

```rust
#[derive(TsClass)]
#[ts(name = "Socket")]
pub struct Socket { inner: std::net::TcpStream }

#[ts_methods]
impl Socket {
    #[ts_constructor]
    pub fn connect(addr: &str) -> Result<Self, HostError> { ... }
    pub fn send(&mut self, data: &[u8]) -> Result<i32, HostError> { ... }
}
```

- 宿主对象在 GC 堆中存一个指向 Rust 数据的指针 + `TypeDesc`，被回收后由 VM 线程在安全点调用 `Drop`（见 4.8），因此宿主类型不需要 `Send`。
- Rust 侧持有 TS 对象：
  - `Local<'cx, T>`：生命周期绑定在一次调用作用域内，零开销（借用检查器保证不越界使用）；
  - `Root<T>`：跨调用持有，注册到 VM 的根表中，`Drop` 时注销；
  - 因 GC 非移动，`Local` 就是原始指针，无需句柄间接层。

### 6.5 类型声明导出

在宿主进程内编译时，编译器直接读取已注册模块的签名（6.2），不需要声明文件。只有在宿主进程**之外**检查脚本时才需要声明文件：

- `vm.emit_dts("types/")` 或 `tsl dts`：把已注册宿主模块的签名导出为 `.d.ts`（TS 声明语法），供 `tsl check` 与 `tsl-lsp` 在开发时使用。
- 反向：`tsl-bindgen` 可从 TS 导出生成 Rust 的强类型包装（`struct MainModule { add: TypedFunc<(i32,i32),i32>, ... }`），避免手写签名字符串。

### 6.6 VM 隔离与线程模型

- `Vm` 是 `Send` 但不是 `Sync`：一个 VM 同时只在一个线程中运行（与 V8 Isolate、Lua state 相同）。
- 多个 VM 之间完全独立，可在线程池中并行运行。
- 已编译的模块（`CompiledModule`，即 MIR + 机器码）是不可变的，可在多个 VM 之间 `Arc` 共享，避免重复编译。
- 宿主状态通过 `vm.set_data::<T>(...)` / `cx.data::<T>()` 注入（类型安全的 `AnyMap`）。

### 6.7 安全与资源限制

- 燃料（fuel）计数：在循环回边与调用处递减，耗尽时中断（可配置，关闭时零开销）。
- 内存上限：GC 堆大小上限，超出抛 `RangeError` 或中断执行。
- 中断句柄：`vm.interrupt_handle()` 可从其他线程请求中止（通过安全点轮询的标志位）。
- 宿主函数中的 Rust panic 在边界处被 `catch_unwind` 捕获并转为 VM 错误，不跨越 JIT 栈帧展开。

### 6.8 静态链接与动态链接

Rust 代码可以用两种方式提供给 TS 使用。两者共用同一套宏和同一种模块描述符格式。只使用 6.3 中可映射类型的模块，**同一份 Rust 源码不用修改就能以任一方式构建**（由 crate 的 feature 选择依赖 `ts-lite` 还是 `tsl-native`）。

| | 静态链接 | 动态链接 |
|---|---|---|
| 形式 | 宿主 crate 直接依赖 `ts-lite`，模块编译进同一个二进制 | 模块单独编译为 `cdylib`（`.so` / `.dll` / `.dylib`），运行时加载 |
| 注册 | `vm.register_module(math_ext())` | `vm.load_native("libmath_ext.so")`，或在 `VmConfig` 中把 `"native:math"` 映射到路径 |
| 依赖 | `ts-lite`（含 `tsl-host`） | 只依赖 `tsl-native`（不含 VM，体积小、编译快） |
| 访问 GC 对象 | `Local<'cx, T>` 直接持有指针，零开销 | 通过不透明句柄与函数表，每次访问多一次间接调用 |
| Rust 类型 | 不受限：可使用泛型、`cx.data::<AppState>()` 等任意 Rust 类型 | 跨边界的只能是 6.3 中的可映射类型；宿主状态通过不透明指针传递 |
| 调用开销 | JIT 直接调用 `extern "C"` 胶水函数 | 相同：同样是一次 `extern "C"` 直接调用 |
| 适用场景 | 应用自身的宿主 API、性能最敏感的路径 | 插件、可单独更新的扩展、不想重新编译宿主的场景 |
| 平台 | 全部 | 需要 `native-dylib` feature；WASM、iOS 等不支持动态加载的平台不可用 |

#### 稳定 ABI（`tsl-abi`）

Rust 自身的 ABI 不稳定，不同编译器版本编出的 Rust 类型布局可能不同，所以动态链接的边界上只使用 C ABI：

- 所有跨边界的结构体都是 `#[repr(C)]`，以 `size` 字段开头，方便以后向后兼容地追加字段；函数都是 `extern "C"`。
- **入口**：原生模块导出唯一的符号：

  ```rust
  #[no_mangle]
  pub extern "C" fn tsl_native_module_v1(api: &TslHostApi) -> *const TslModuleDesc;
  ```

  `TslHostApi` 是 VM 提供给模块的函数表：分配字符串、读写字段、调用 TS 函数、创建 / 释放根、抛出异常等。`TslModuleDesc` 描述模块：ABI 版本、模块名、导出的函数与类型签名表，以及内嵌的 `.d.ts` 文本。
- **数据传递**：数值按值传递；字符串为 UTF-8 的 `(ptr, len)`，调用期间借用；GC 对象一律是不透明句柄，模块永远不直接解引用 GC 内存（因此不受指针压缩、对象布局变化的影响）。
- **内存归属**：模块自己分配的内存由模块自己释放。宿主对象的描述符里带有 `drop` 函数指针，由模块提供，避免两边使用不同分配器。
- **panic**：宏生成的胶水在边界处用 `catch_unwind` 捕获 panic，转换为错误码，再由 VM 抛出 TS 异常，绝不让 unwind 穿过 `extern "C"` 边界。

#### 用法

```rust
// 原生模块 crate：Cargo.toml 中 crate-type = ["cdylib"]，只依赖 tsl-native
use tsl_native::prelude::*;

#[ts_module(name = "native:image")]
mod image_ext {
    #[ts_fn]
    pub fn blur(pixels: &mut [u8], width: i32, radius: f32) { ... }
}

tsl_native::export!(image_ext); // 生成 tsl_native_module_v1
```

```ts
import { blur } from "native:image";
```

#### 加载与校验

- **加载时机**：动态模块必须在编译引用它的 TS 之前加载，因为类型检查要用到它内嵌的签名表。
- **版本校验**：加载时校验 ABI 版本号和签名表的哈希，不匹配则报加载错误，而不是在调用时崩溃。
- **编辑器支持**：`tsl dts --native libimage_ext.so` 可以导出模块内嵌的声明，供 `tsl check` 与 `tsl-lsp` 使用。
- **卸载**：模块被加载后，一直保持加载到进程结束，不在 VM 销毁时卸载。卸载 Rust 动态库在线程局部存储析构等方面有已知风险，而常驻的代价很小。
- **信任边界**：加载原生模块等同于运行任意本地代码。`VmConfig` 默认不允许加载，宿主需显式给出允许的路径或目录。

ts-lite 本身对宿主程序始终以 Rust 库（rlib）的方式静态链接。`tsl-abi` 这一层也为将来提供 C API 或其他语言的绑定打下基础，但不在本阶段范围内。

---

## 7. MIR 设计

MIR 是整个系统的核心契约，两个后端都只依赖它。

### 7.1 特性

- SSA 形式，基本块 + 块参数（与 Cranelift 一致，方便直接翻译）。**当前实现（M0）**：MIR 是基本块上的**非 SSA** 形式，带类型的虚拟变量可以多次赋值；这种形式可以直接生成寄存器字节码，JIT 由 `cranelift-frontend` 的 `Variable` 构造 SSA。需要 SSA 的优化 pass（M5）再引入 SSA 构造。
- 每个值都有具体的机器类型：`I8/I32/I64/F32/F64/Ptr/Value16`（16 字节通用值拆为两个寄存器）。
- 高层操作仍保留语义，便于优化后再降级：
  - `NewObject(TypeDesc)`、`LoadField(obj, offset, ty)`、`StoreField(...)`（带写屏障标记）
  - `ArrayGet/ArraySet`（带边界检查标记，可被优化 pass 去除）
  - `CallStatic / CallVirtual(vtable_slot) / CallInterface(itable_slot) / CallHost / CallClosure`
  - `Throw`、`CheckException`、`Safepoint`
  - 动态层：`Box / Unbox / CheckedCast`、`DynGet(obj, name, ic) / DynSet / DynCall / DynOp(op, a, b)`
- 每个调用点 / 分配点携带“GC 存活引用”信息，供两个后端生成栈映射。

### 7.2 优化 pass（按优先级）

1. 内联（小函数、单调用点、getter/setter）
2. 常量折叠与传播、死代码消除
3. 去虚拟化（类层次分析 CHA：没有被覆盖的方法直接静态调用）
4. 边界检查消除
5. 逃逸分析 + 标量替换
6. 循环不变量外提（LICM）
7. 整数范围推断（把 `number` 循环变量降为整数）
8. 异常检查消除（不抛出分析）
9. 动态值局部化：`any` 变量如果只被赋过单一静态类型的值，就推断回该静态类型，消除装箱（同时撤销对应的性能警告）

Cranelift 自身还会做 GVN、寄存器分配、指令选择等底层优化。

---

## 8. 语言内建与标准库

### 8.1 本阶段：语言内建

语言语义直接依赖的部分，由编译器直接识别、随语言一起实现（在 `tsl-runtime` 中），不经过库的加载机制：

| 类别 | 内容 |
|------|------|
| 原始类型 | 算术、比较、位运算；`i32()`、`f64()` 等数值转换（1.3）；`String(x)` 格式化（字符串拼接的语义需要它） |
| 字符串 | 字面量、拼接、比较、`length`、下标、模板字符串、`for...of` 迭代 |
| 数组 | 字面量、下标、`length`、`push`、`pop`、展开、解构、`for...of` 迭代 |
| 其他内建类型 | 元组、`Dict<T>`（索引签名与 `Record` 的底层表示）、闭包、`Value`（`any` / `unknown`） |
| 迭代协议 | `Symbol.iterator`、`next()`，由编译器识别 |
| 异常 | `Error`、`TypeError`、`RangeError`（运行时自己会抛出它们），带 TS 调用栈 |
| 数学指令 | `Math` 中直接对应机器指令的函数：`sqrt`、`abs`、`floor`、`ceil`、`trunc`、`min`、`max`，编译为单条指令 |

本阶段的语言测试通过测试框架注册的宿主函数 `print` 输出结果，不依赖 `console.log`。这样也顺带验证了与 Rust 的交互。

### 8.2 下一阶段：标准库

标准库将作为独立的 crate `tsl-std` 提供。它使用与用户代码相同的两种机制：能用 TS 写的用 TS 写，与用户代码一同优化、内联；性能敏感或需要系统能力的用 Rust 写，以静态链接的宿主模块注册（6.8）。初步范围：

| 模块 | 内容 |
|------|------|
| 全局 | `Math` 其余函数、`parseInt`/`parseFloat`、`isNaN`、`console.log`（可由宿主重定向） |
| `String` | `slice`、`substring`、`indexOf`、`split`、`replace`（无正则版本）、`trim`、`startsWith`、`padStart`、`chars`、`charCount` |
| `Array<T>` | `shift/slice/splice/indexOf/includes/map/filter/reduce/forEach/find/sort/join/at`。高阶函数在 MIR 层内联回调后，与手写循环性能相同 |
| `Map/Set` | 基于 SwissTable（`hashbrown`），保持插入顺序（迭代结果确定，便于测试与复现） |
| `Object` | `keys/values/entries/assign`（1.2.2） |
| `JSON` | `JSON.stringify` / `JSON.parse<T>()`：由编译器按目标类型生成专用的序列化 / 反序列化代码，无反射，类似 Rust serde |
| 异步 | `Promise` 组合子（`all`、`race` 等），依赖 async/await 的语言支持 |
| 可选 | `RegExp`（feature，基于 `regex` crate，语法即 `regex` crate 的语法）、`Date` |

---

## 9. 错误与诊断

- 编译错误带源码位置与 ts-lite 自己的错误码（`TSLxxxx`），终端输出格式参考 rustc（见 1.2.3、1.2.4 的样例）；同一套诊断通过 `tsl-lsp` 显示在编辑器中。
- 使用不支持的特性（1.2.3）报 `TSL1xxx` 错误，说明不支持的原因并给出替代写法。
- 性能警告（`TSL-P` 系列）的格式、分级与开关见 1.2.4。每条警告都给出代价级别和静态替代写法。
- 运行时错误带 TS 调用栈：解释器从帧链获得，JIT 代码通过 Cranelift 的源码位置表 + 帧指针回溯得到。
- 提供 `tsl check` 命令行工具：类型检查加性能警告，`--perf-report` 输出动态用法汇总，可集成进 CI。

---

## 10. 测试与基准

### 10.1 测试

- **语言测试**：每个用例是一个 `.ts` 文件加期望输出快照。**当前实现**：`tests/run/*.ts` 配 `*.out`（程序通过宿主函数 `print(s: string)` 输出，未捕获的运行时错误追加一行 `uncaught ...`），`tests/check/*.ts` 配 `*.err`（渲染后的诊断）；测试入口是 `crates/ts-lite/tests/lang.rs`，设置环境变量 `TSL_BLESS=1` 会把当前结果写为期望结果（写入后必须人工核对）。嵌入 API 的测试在 `crates/ts-lite/tests/api.rs`。
- **诊断测试**：每个用例是一个 `.ts` 文件加期望的错误 / 警告快照（错误码、位置、信息），覆盖类型规则和 1.2 中的每一项支持 / 不支持特性。不依赖 tsc，类型规则的正确性完全由这些用例守护。
- **差异测试**：同一程序在解释器与 JIT 下运行结果必须一致；配合 fuzz 生成随机的类型正确程序（类似 Csmith 思路）。
- **GC 压力测试**：`gc_stress` 模式下每次分配都触发 GC，用于暴露栈映射遗漏；`gc_verify` 模式在每轮并发标记后用 STW 重新标记并比对，用于暴露写屏障遗漏（见 4.10）。
- Miri 覆盖运行时中的 unsafe 代码（解释器模式）。

### 10.2 基准

与 Go、Lua 5.4（解释模式的参照）对比，Node.js 仅作为参考数据：

| 基准 | 考察点 |
|------|--------|
| fib / 递归 | 调用开销 |
| nbody / spectral-norm / mandelbrot | 浮点与整数运算、字段访问 |
| binary-trees | 分配吞吐、GC 暂停分布（p50/p99/max）、峰值内存 |
| fannkuch | 数组与边界检查 |
| 大堆常驻 + 持续分配（如 1 GB 存活数据的缓存服务模拟） | 并发 GC 下的暂停时间与内存开销，与 Go 对比 |
| 宿主调用往返 | Rust ↔ TS 调用开销（目标：JIT 下 < 5ns） |

---

## 11. 路线图

| 阶段 | 内容 | 产出 |
|------|------|------|
| **M0 骨架**（约 1 个月） | oxc 解析 → 最小类型检查（数值、函数、if/while）→ MIR → 解释器 | 能跑 fib |
| **M1 核心语言**（约 2 个月） | 类、数组、字符串、闭包、泛型单态化、联合与收窄、异常；GC v1（最终的堆布局 + STW 标记-清除） | 能跑 binary-trees、nbody |
| **M2 JIT**（约 1.5 个月） | Cranelift 后端、栈映射、解释器/JIT 互调、Lazy 编译 | 基准达到 Go 的 0.5x |
| **M3 嵌入 API 与工具**（约 2 个月） | 宏、TypedFunc、宿主对象、声明导出、资源限制；`tsl-abi` 与动态链接的原生模块；`tsl-lsp` 基础功能（诊断、悬停、跳转） | 可在实际项目中试用 |
| **M4 动态层**（约 1.5 个月） | `Value`、`any`、`DynObject` 与隐藏类、IC、检查型转换、`Dict<T>`、性能警告框架与 `--perf-report` | 使用 `any`、`Record` 等常见动态写法的代码可运行 |
| **M5 优化**（持续） | 内联、去虚拟化、逃逸分析、边界检查消除、整数推断、动态值局部化 | 静态代码达到 Go 的 0.7~1.0x |
| **M6 扩展** | async/await、并发 GC（4.11 的 v2/v3）、指针压缩、代码缓存、Tiered 编译、`bigint` | GC 暂停 p99 < 200µs |

建议从 M0 开始就建立“解释器 vs JIT”差异测试与语言快照测试框架，否则后期调试成本会非常高。

### 11.1 实施方式

每个阶段（上表的每个里程碑，必要时再细分为更小的阶段）都按同样的步骤完成：

1. **实现**：只做本阶段范围内的功能。
2. **测试验证**：为本阶段的成果编写测试（语言快照测试、诊断测试、单元测试等），用 stable 工具链运行 `cargo test --workspace` 全部通过，`cargo clippy` 无警告。测试是判断阶段是否完成的唯一依据。
3. **格式化**：`cargo +nightly fmt --all`。
4. **更新文档**：阶段完成后更新本文档——标记阶段状态（见 11.2），并把实现中与设计不一致的地方（做了取舍、推迟或改变的设计）写回对应章节，保证文档始终反映实际实现。
5. **提交**：每个阶段单独提交（必要时多个提交），提交信息说明本阶段完成的内容和验证方式。

### 11.2 阶段状态

| 阶段 | 状态 | 验证方式 |
|------|------|----------|
| M0 骨架 | **已完成** | 30 个测试全部通过：语法降级与不支持特性检测（`tsl-syntax`）、类型规则（`tsl-types`）、数值格式化与转换（`tsl-runtime`）、语言快照测试 `tests/run`（fib、数值语义、控制流、全局变量、运行时错误）与诊断快照测试 `tests/check`、嵌入 API 测试；`cargo clippy -D warnings` 无警告 |
| M1 核心语言 | **进行中**：M1.1（GC v1 与字符串）、M1.2（数组与 `for...of`）、M1.3a（类）、M1.3b（接口与对象字面量）、M1.4（闭包）、M1.5（泛型）已完成 | M1.1：`tsl-gc` 单元测试（回收、复用、追踪、循环引用、大/超大对象、阈值、50 轮回收后数据完整）；所有 `tests/run` 程序在正常模式与 `gc_stress` 模式下输出一致；字符串语言测试与诊断测试；20 万次循环、约 120 万个临时字符串后堆的 arena 内存不超过 2 MiB。M1.2：运行时数组单元测试（读写、扩容、弹出、引用元素在回收后存活且存活字节数精确符合预期）；数组语言测试（排序、筛法、二维数组、字符串数组、带标签的 `for...of`、字符串按码点迭代、复合赋值只求值一次、引用相等）与错误测试，均在 `gc_stress` 下复测；数组诊断测试；嵌入 API 的数组运行时错误测试。性能参考：release 解释器对 1000 万规模的 `u8[]` 筛法约 0.96 秒。M1.3a：类的语言测试（抽象类与虚分派、`super` 调用、静态成员、`instanceof`、私有字段与初始化器、对象链表在 `gc_stress` 下存活、对象相等、不同大小字段的布局）与诊断测试（抽象类实例化、未实现抽象方法、访问控制、只读字段、字段未初始化、缺少 `super`、`this` 位置、非类基类、类型不兼容）。M1.3b：接口语言测试（经接口调用方法、接口间转换、对象字面量推断与按序求值、类实例按结构匹配对象类型、类型别名、嵌套对象赋值、引用相等、2000 个临时对象在 `gc_stress` 下运行）与诊断测试（`implements` 校验、缺少/多余/类型不符的属性、对象字面量赋给类、只读属性、自引用别名、类型当值使用）。M1.4：闭包语言测试（上下文推断参数类型、共享与独立的计数器、两层嵌套捕获、组合与高阶函数、顶层与宿主函数作为值、嵌套函数与具名函数表达式递归、箭头函数的 `this`、字段与对象字面量中的函数值、`for...of` 每次迭代独立的变量、500 个闭包在 `gc_stress` 下存活）与诊断测试。M1.5：泛型语言测试（显式与推断的类型实参、从 lambda 返回值推断、`map`/`reduce`、泛型递归、泛型栈、互相引用的 `Pair` 实例、继承泛型类与具体实例、泛型接口与别名、约束、嵌套实例）与诊断测试（类型实参个数、违反约束、无法推断、缺少类型实参、实例不兼容、非泛型类型） |
| M2 JIT | 未开始 | — |
| M3 嵌入 API 与工具 | 未开始 | — |
| M4 动态层 | 未开始 | — |
| M5 优化 | 未开始 | — |
| M6 扩展 | 未开始 | — |

M0~M6 完成后，进入下一阶段：**标准库**（8.2）。

### 11.3 M0 实现记录

M0 已实现的范围（其余语法会报 `TSL0900`“尚未实现”，不支持的特性报 `TSL1xxx`）：

- **crate**：`tsl-diagnostics`、`tsl-syntax`、`tsl-hir`、`tsl-types`、`tsl-mir`、`tsl-bytecode`、`tsl-interp`、`tsl-runtime`、`tsl-driver`、`ts-lite`、`tsl-cli`（命令 `tsl run` / `tsl check`）。其余 crate 在需要它们的阶段再创建。
- **语言**：顶层函数（可 `export`）、`let` / `const`（必须有初始值）、模块级变量、`if` / `while` / `do-while` / `for`、带标签的 `break` / `continue`、全部算术 / 位 / 比较 / 逻辑 / 条件运算符、复合赋值、`++` / `--`、模板字符串、函数调用（返回类型可省略并推断，递归函数需标注）。
- **类型**：`number`(`f64`)、`f32`、`i32`、`i64`、`u8`、`boolean`、`string`、`void`；内建转换函数见 1.3；`NaN`、`Infinity`。
- **不支持特性的检测**（1.2.3）：`eval`、`new Function`、`arguments`、修改原型（`X.prototype.y = ...`、`Object.setPrototypeOf`、`__proto__`）、`Proxy`、`Reflect`、`Object.defineProperty`、装饰器、隐式 `any`。
- **嵌入 API**：`Vm::register_fn`（以原始值传参，宏在 M3 提供）、`Vm::load`（每个 VM 一个模块）、`Vm::get_func::<Args, Ret>` 返回签名已校验的 `TypedFunc`，支持 `f64`/`f32`/`i32`/`i64`/`u8`/`bool`/`String`。
- **运行时错误**：整数除零 / 取余零抛 `RangeError`；调用深度上限 100 000 层；宿主函数返回的错误带 TS 调用栈。异常的 `try` / `catch` 在 M1 实现，目前运行时错误直接返回给宿主。

### 11.4 M1 实现记录

M1 拆成以下子阶段，每个子阶段单独测试、更新文档、提交：

| 子阶段 | 内容 | 状态 |
|--------|------|------|
| M1.1 | GC v1（`tsl-gc`）、字符串迁入 GC 堆、`length` / 下标、`gc_stress` 模式、`Vm::with_config` 与 `Vm::gc_stats` | 已完成 |
| M1.2 | 数组（字面量、下标读写、`length`、`push` / `pop`）、`for...of`；`Ty` 改为驻留的类型句柄（为复合类型做准备） | 已完成 |
| M1.3a | 类（字段、方法、构造函数与参数属性、单继承、`super`、vtable 与静态分派优化、`instanceof`、静态成员、抽象类、访问修饰符、`readonly`） | 已完成 |
| M1.3b | 接口（含 `extends`、`implements`）、对象类型字面量、类型别名、对象字面量、结构化兼容与 itable | 已完成 |
| M1.4 | 闭包、箭头函数、函数表达式、嵌套函数声明、函数类型与函数值 | 已完成 |
| M1.5 | 泛型函数、类、接口与类型别名（检查阶段单态化）、类型实参推断、约束 | 已完成 |
| M1.6 | 联合类型与 `null`、类型收窄；异常（`throw` / `try` / `catch` / `finally`、`Error`） | 未开始 |


---

## 12. 主要风险与对策

| 风险 | 对策 |
|------|------|
| 类型检查器工作量被低估（收窄、推断、条件类型规则都很复杂） | 不复刻 tsc，规则以本文档为准并尽量简化；分阶段：先做静态核心，遇到暂未实现的类型特性时，把相关值降级为 `any` 并给出 P2 警告，程序照常运行，而不是报错；以诊断测试驱动逐步补齐 |
| 没有 tsc 后，编辑器支持要自己做 | `tsl-lsp` 与编译器共用前端，基础功能（诊断、悬停、跳转）放在 M3；在此之前用 `tsl check` 命令行 |
| 习惯 JS 的写法在 ts-lite 中行为不同（字符串按字节、越界抛错） | 能在编译期发现的给出警告而不是静默改变行为；运行时差异集中在 1.5 一张表里 |
| GC 栈映射错误导致难以复现的崩溃 | gc_stress 模式 + 解释器/JIT 差异测试 + 调试构建中对每个 GcRef 做有效性校验 |
| 并发 GC 的写屏障遗漏（最难复现的一类 bug） | 先做单线程的增量标记（屏障相同、无数据竞争），稳定后再上后台线程；`gc_verify` 模式长期跑在 CI 中；屏障只在 MIR 一处插入 |
| 单态化导致代码膨胀、JIT 编译时间长 | 按表示去重（3.5）；Lazy 编译；磁盘代码缓存 |
| 动态特性范围大，拖慢核心进度 | 只做 1.2.2 列出的常用特性，按级别分批实现（P0/P1 随核心语言，P2 在 M4）；静态层先稳定 |
| 动态层影响静态代码的性能 | 两层之间只有 `Box`/`Unbox`/`CheckedCast` 三个连接点；基准套件中有纯静态组，任何回归都会被发现 |
| 用户不知不觉写出大量动态代码 | 性能警告默认开启；`--perf-report` 标出循环中的动态用法；可按目录设置 `--deny-dynamic` |
| 动态链接的 ABI 演进导致插件与 VM 版本不兼容 | 描述符以 `size` 开头、只追加字段；入口符号带版本号（`_v1`），大版本变化时新增入口而不是修改旧入口；加载时校验，失败给出明确错误 |
| Cranelift 代码质量不足以到达 Go 水平 | 关键在 MIR 层优化（内联、逃逸分析、去虚拟化），这些 Cranelift 不做；必要时加可选 LLVM AOT 后端 |

---

## 附录 A：示例——一段 ts-lite 代码的编译结果示意

```ts
class Vec2 {
  constructor(public x: number, public y: number) {}
  len(): number { return Math.sqrt(this.x * this.x + this.y * this.y); }
}

export function total(vs: Vec2[]): number {
  let s = 0;
  for (const v of vs) s += v.len();
  return s;
}
```

MIR（简化，已内联 `len` 与 `Math.sqrt`，消除边界检查）：

```
fn total(vs: Ptr) -> F64 {
bb0:
    n = load.i32 [vs + LEN]
    data = load.ptr [vs + DATA]
    jump bb1(0, 0.0)
bb1(i: I32, s: F64):
    c = icmp.slt i, n
    br c, bb2, bb3
bb2:
    v  = load.ptr [data + i*8]
    x  = load.f64 [v + 8]
    y  = load.f64 [v + 16]
    l  = fsqrt(fadd(fmul(x, x), fmul(y, y)))
    s2 = fadd s, l
    i2 = iadd i, 1
    safepoint                       ; 回边 GC / 中断检查
    jump bb1(i2, s2)
bb3:
    return s
}
```

这与 Go 编译器对等价代码生成的结果在结构上基本相同——这正是 ts-lite 能接近 Go 性能的原因。
