# nshs 与官方 TypeScript 的差异

本文档集中记录 nshs 与官方 TypeScript（编译器 tsc 的类型规则，以及 TS 编译成 JS 后在 JS 引擎中的运行行为）**不一致**的地方。每个实现阶段完成时同步更新（见 `design.md` 11.1）。

- **当前状态**：C7f、M5.10、M6（含分代粘滞标记 GC、`WeakRef`/`WeakMap`/`WeakSet`、`gc_verify`/`HeapDump`）、自研 `regex`、嵌入与生态（`ExecMode`/`SendVm`/`#[derive(TsValue)]`/`nshs bindgen`/`nshs.json`/`nshs doc`）、H1（裸名标准库 + 默认私有 `native:*`）与 TS 特性 1-3 梯队全部完成，以及 js-compat 第 1、2 步（每种槽都能容纳 `undefined` / `null`、去掉为“类型如实”设的运行时检查）之后（对照基准：官方 tsc `--strict` 编译后由 node v22.12.0 运行）。
- 设计依据见 `design.md` 第 1 节；本文档只列差异，不重复设计理由。
- 记号：⛔ 按设计不支持；🚧 计划中、尚未实现；⚠️ 语义与 TS/JS 不同；🔒 比 TS 更严格；🔓 比 TS 更宽松；➕ TS 没有的扩展。

---

## 1. 按设计不支持的特性 ⛔

使用时编译报错（错误码 `NSHS1xxx`），并给出替代写法。

| 特性 | 错误码 | 替代写法 |
|------|--------|----------|
| `eval` | NSHS1002 | 写成普通函数；运行时加载脚本由宿主加载新模块 |
| `new Function(...)` | NSHS1003 | 同上 |
| `arguments` | NSHS1004 | 剩余参数（`...args: T[]`） |
| 装饰器 | NSHS1006 | 显式调用包装函数 |
| `Proxy` | NSHS1007 | getter/setter 或显式包装类（`Object.defineProperty` / `defineProperties` 已支持，见 3.6a 的 `x as T` 一行） |
| 隐式 `any`（参数、属性未标注类型） | NSHS1008 | 写出类型 |
| Changing a prototype at run time: `Object.setPrototypeOf`, `Reflect.setPrototypeOf` (except `Object.setPrototypeOf(this, new.target.prototype)` and `(this, C.prototype)` in a constructor, which change nothing), `__proto__`, and `X.prototype.y = ...` other than replacing a method that class `X` itself declares (`Store.prototype.save = function (name) { ... }`, of a class of the program or of a library): not a new method, nor one of a generic class, a generic or overloaded one, or one of a built-in type such as `String` or `Array` | NSHS1010 | Inheritance, composition or a field of function type; for a built-in type, a function that takes the value |
| 交叉类型中带方法的类型与类、带构造签名的接口（`C & Greets`） | NSHS1012 | 与联合的交叉按成员分配（同 tsc：`A & (B \| C)` 即 `(A & B) \| (A & C)`，对象类型与 `null` / `undefined` 的交叉为 `never`），各部分的判别属性（字面量类型的属性）保留，可按它收窄；类与只含属性的对象类型 / 接口的交叉（`Error & { code?: string }`）已支持：即该类加上类未声明的属性，这些属性在运行时按名字读取并按类型检查（`NSHS-P2003`，design.md 11.17），值可当作该类使用，类的值在额外属性都可选时可直接赋给它；对象类型与接口的交叉已支持（合并成员，只有属性时为对象类型，有方法时为接口）；原始类型与对象类型的交叉（品牌类型 `string & { __brand: "Id" }`）即该原始类型（读品牌属性不支持）；不同原始类型的交叉为 `never` |
| `with` | （语法错误） | — |

## 2. 尚未实现的特性 🚧

除另有说明外，使用时在编译期报错（多为 `NSHS0900`）并指出位置。

| 类别 | 尚未实现 |
|------|----------|
| 模块 | 从 npm 包名导入 TS 源码（标准库、已注册的扩展虚拟模块与声明文件除外）；给不存在的模块写 `declare module "x" { ... }` 后导入它的值 |
| 类 | `extends (c ? A : B)` 这类要到运行时才知道的基类；`extends M.A`，`M` 是块内的对象 `const M = { A: class { ... } }`（模块顶层的可以）；成员名是运行时的值（TS 同样报 TS1166）；另一模块导出的 mixin 在函数内调用、且要用到该函数的变量；把 `x.constructor` 当作类使用（`new (x.constructor as typeof A)()`）；`Symbol.species`、`Symbol.match`、`Symbol.unscopables` 等影响内建类的符号 |
| 接口 | 同名多个带类型参数的方法签名（非泛型的重载支持，泛型的单个签名支持） |
| 函数 | 类型引用自身的函数属性（`f.helper = f`）；从函数类型的上下文得到 `this` 的类型（`const f: (this: P) => void = function () { this.x }`，写出 `this` 参数即可）与 `ThisType<T>`；互相递归、都没有返回类型注解、又用到局部类的局部函数（写出返回类型即可） |
| 类型 | 以不同实参递归实例化自身的泛型（`f<T>` 调用 `f<T[]>`，超过 64 层报错）；映射类型的键是 `string` 加 `as` 子句（``{ [K in string as `x${K}`]: V }``） |
| 表达式 | 对类型中必有的属性 `delete`（数组元素可以，删除后为 `undefined`，不是空位；TS 同样报 TS2790；经 `any`、以变量为键（泛型函数里的 `delete r[k]`）可以）；字典（`Record<string, V>`）的字面量中的 getter / setter（给对象写 `any` 或写出该属性的对象类型即可；`Object.defineProperty` 给字典定义访问器时抛 `TypeError`） |
| 其他 | 标准库按裸模块名（`path`、`fs`、`crypto` 等）提供，底层私有 `native:*` 模块仅限所属扩展内部引入（外部引入报 `NSHS2022`） |

已支持而写法较特别的：命名空间别名（`import B = A.B`）；函数与方法的 `this` 参数（由 `call` / `apply` / `bind` 与方法调用给出）；内建类型、类与接口的方法当作值（`Array.prototype.slice.call(x)`、`const f = xs.map`、`o.m.call(other)`）；泛型函数与泛型类当作值（`typeof id` 保留泛型签名）；mixin，包括在函数内调用的；捕获外层变量的局部类的静态成员；类与同名接口的声明合并（接口中没有由类实现的方法调用时抛 `TypeError`，没有赋过值的字段不是对象的属性，同 `declare` 字段）；`new.target`；`Record<symbol, V>`；`for...in` / 展开作用于接口的方法；按运行时的键写对象。

## 3. 运行时语义差异 ⚠️

与“TS 编译成 JS 后在 JS 引擎中运行”的行为不同之处。

### 3.1 数值

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| 数值类型 | 只有 `number`（双精度浮点） | 相同：用户代码只有 `number`，`/`、`%`、溢出、除零与位运算均同 JS。原有的 `i32` / `i64` / `u8` / `f32` / `f64` 类型与同名转换函数（2026-12-22 起）只在前导库与扩展模块内部可用，用户代码中是“找不到类型 / 函数”；编译器可在内部用整数表示可证明为整数的值，不改变结果 |
| 宿主函数的整数参数 | — | Rust 侧的 `i32` / `i64` / `f32` 在边界上即 `number`（传入时按 `ToInt32` 等截断回绕）；`u8` 仍是字节类型，`u8[]` / `&[u8]` 参数可以直接传数值数组字面量，`number[]` 变量不能传给它 |

### 3.2 字符串

与 JS 相同，字符串是 UTF-16 码元序列：`length`、下标、`s[i]`（长度为 1 的字符串）、`<` / `>` 比较都按码元，可以含孤立代理项；`for (const ch of s)` 按码点迭代。不同之处：

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| 字面量中的孤立代理项转义（`"\ud83d"`） | 允许 | 支持（类型为 `string`，不是字面量类型）；作属性名与模块名时报 `NSHS0900` |
| 与对象、数组拼接（`"" + obj`、`` `${xs}` ``、`String(xs)`） | `"[object Object]"`、`"1,2"`，有 `toString()` 的调用它 | 相同（C6a 起）：类型为 `unknown` / `any` / `object` 的值（如 `catch (e)` 的 `e`）在运行时检查是否有 `toString(): string` 并调用（`Error` 得到 `"TypeError: boom"`）；数组按元素的静态类型转换后以 `,` 连接（`null` / `undefined` 为空）。不同：`unknown` 中的数组按运行时表示格式化，其中的对象元素为 `"[object Object]"` |
| 宿主函数的 `&str` 参数、原生模块的 `str_get` | — | 孤立代理项变为 U+FFFD |

### 3.2a 字符串与数字的方法（标准库 S2）

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| `replace` / `replaceAll` | 支持正则与函数替换 | 相同（C6b 起支持正则与替换函数，替换模式 `$$`、`$&`、`` $` ``、`$'`、`$n`、`$<name>` 与 JS 相同）；替换函数最多 6 个参数、不能用剩余参数，除第一个参数（`string`）外参数类型为 `any`（同 TS） |

### 3.2b 正则表达式（C6b / `regex`）

引擎为完全自研的 `regex`（完整 ECMAScript 正则解析 + Thompson NFA / 带记忆化回溯 VM + 字符类/前缀加速，不依赖 JIT，天然适配 iOS 等无 JIT 环境，按 ECMAScript 语义匹配 UTF-16 码元，支持 `dgimsuvy` 标志、命名分组、前后查找、反向引用、Unicode 属性转义 `\p{...}` 与 `v` 集合运算）。

| 场景 | JS / TS 的行为 | nshs 的行为 |
|------|----------------|----------------|
| 匹配结果 `RegExpMatchArray` / `RegExpExecArray` 的元素 | TS 声明为 `string`，未参与匹配的分组运行时为 `undefined` | 相同（只在需要字符串处检查：把缺少的分组当字符串用抛 `TypeError`；作 `string[]` 传递时有缺少的分组也抛） |
| `s.match(/.../g)`（标志在字面量或 `new RegExp(p, "g")` 中写明） | `RegExpMatchArray \| null` | `string[] \| null`（全局匹配的结果只有匹配到的字符串）；写明不带 `g` 时为 `RegExpExecArray \| null`；标志在编译期未知时同 TS |
| `m.groups` | 原型为 `null` 的对象，`console.log` 显示 `[Object: null prototype] {...}` | 字典 `Record<string, string \| undefined>`；单独 `console.log(m.groups)` 时没有 `[Object: null prototype]` 前缀（打印整个匹配结果时有） |
| 无效的正则 | `SyntaxError`，消息由 V8 给出 | 字面量在编译期报错；`new RegExp(s)` 抛 `SyntaxError`，消息措辞来自 `regex` |
| `Symbol.match` / `Symbol.replace` 等自定义协议 | 支持 | 不支持（`d` 标志的 `hasIndices` / `m.indices` / `m.indices.groups` 与 `replace` 对 `y` / `gy` 标志的 `lastIndex` 均已支持） |
| `match` / `search` / `matchAll` 的字符串参数 | 按正则解释 | 相同 |
| `toUpperCase` / `toLowerCase` | 默认区域的完整大小写映射 | 相同（Unicode 默认映射，含 `ß` → `SS`、词尾 `ς`） |
| `localeCompare` | 依赖区域设置（ICU 排序） | 按 UTF-16 码元比较 |
| `console.log(obj)` | Node 的 `util.inspect` 格式 | 相同格式（深度 2、单行 / 换行规则、超过 6 项的数组分列、`Map(n) {...}`、`[Circular *1]`），函数显示名字；类值总是 `[class Name]`（不含 `extends` 与静态属性），无原型对象（`Object.groupBy` 的结果等）不带 `[Object: null prototype]` 前缀，错误对象显示 nshs 的 `stack`（抛出前为 `Name: message`） |
| `console.log(N)` of a namespace or a module (`import * as N`) with variables (`export let`) | Shows their values | Shows them as `[Getter/Setter]`: they are read from the variables each time |
| `console.log` of an iterator of a `Map` or `Set` | Shows what is left: `[Set Iterator] { 1, 2 }` | As it shows those of arrays: `Object [Set Iterator] {}` |

### 3.3 数组

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| 写在 `length` 处 | 追加 | 追加（相同） |
| 写在 `length` 之后 | 产生空洞 | 中间的位置填 `undefined`（按元素的表示），读到的与 JS 相同；但 nshs 不区分空洞与 `undefined`：`map` / `forEach` / `filter` 等对这些位置照常调用回调（JS 跳过空洞），`in` 为真。下标达到 2^24 时抛 `RangeError`（JS 引擎在那里改用字典存储） |
| 给 `length` 赋值（`xs.length = n`，含经接口） | 变小截断；变大产生空洞 | 变小截断（相同）；变大时新位置为 `undefined`（同上，超过 2^24 抛 `RangeError`）；非法长度 `RangeError: Invalid array length`（相同）。经接口给字符串的 `length` 赋值抛 `TypeError`（同严格模式） |
| 写入非整数下标（`xs[0.5] = v`） | 成为数组的普通属性 | 抛 `RangeError`（读与 JS 相同，得到 `undefined`）；消息中的下标显示为 `-1` |
| 最大长度 | 2^32 - 1 | 2^30；超出（`push`、写在 `length` 处、给 `length` 赋值等）抛 `RangeError: Invalid array length` |
| `==` 比较 | 按引用 | 按引用（相同） |
| `new Array<T>(n)`（C6a 起） | `n` 个空洞（读到 `undefined`） | 长度为 `n`，元素都是 `undefined`（按元素的表示），读到的与 JS 相同；与空洞的区别同上。`new Array(n).fill(v)` 的元素类型取自期望类型 |

数组方法（标准库 S3）：

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| 回调参数比回调类型少 | 任何函数值都允许 | 箭头函数、函数表达式、具名函数与 `const` 函数可以（后两者由编译器包一层适配闭包）；其他表达式（如 `cond ? f : g`）不行 |
| `concat` 的参数 | 数组或单个值 | 相同（支持混合传入单个 `T`、数组 `T[]` 以及 `T \| T[]` 联合）；前导库按每个实参的静态类型展开（剩余参数推断为元组），只有 `T \| T[]` 联合的实参在运行时判断是否数组 |
| `sort()` 不带比较函数时的对象元素 | 按 `toString()` 结果 | 编译错误（对象不能转成字符串），需传比较函数 |

回调中修改数组时与 JS 相同：`forEach` / `map` / `filter` / `find` / `some` / `every` / `reduce` 等只访问开始时 `length` 以内、此刻仍存在的下标（回调中 `push` 的元素不访问，截短后提前结束）；`at` / `slice` / `fill` 等的相对下标先截断小数（`at(-0.5)` 为第 0 个）。

`Map` / `Set` / `WeakRef` / `WeakMap` / `WeakSet`（标准库 S4 + GC 弱引用）：`Map`、`Set`、`WeakRef`、`WeakMap`、`WeakSet` 均是前导库中的类，用户代码不能再声明同名的类；`Map` / `Set` 构造函数接受数组及任意可迭代对象（`Set`、`Map`、`Generator`、`string`、自定义 `[Symbol.iterator]()` 等）；迭代期间删除、添加元素或 `clear()` 的行为与 JS 相同（按条目顺序继续，新加的会访问到）。`WeakRef<T>` / `WeakMap<K, V>` / `WeakSet<T>` 由 GC 原生支持（含 ephemeron 不动点追踪，键与值互引不泄露），目标/键仅接受堆引用对象（传入原始类型或 `null`/`undefined` 抛 `TypeError`）。

`JSON` / `Object`（标准库 S5）：`JSON.stringify` 支持 `replacer`（回调 `(key, value) => unknown` 或 `string[]` 白名单）、`space` 缩进以及对象的 `toJSON(key?)` 方法（含 `Date`、`URL`、`Buffer` 与用户类/对象字面量）；类实例的属性顺序是 nshs 的字段顺序（参数属性在前，见 3.5）；`JSON.parse` 支持 `reviver`（结果是 `any`），否则按期望类型或类型参数 `JSON.parse<T>(text)` 直接强类型解析；`Object.keys` / `values` / `entries` / `hasOwn` / `is` / `fromEntries` / `freeze` 等写在前导库的 `namespace Object` 中，按实参的静态类型实现：字典逐键，字段静态已知的对象逐字段（`for...in` 展开）；`values` 的元素类型为 `O[keyof O]`（属性类型的联合；TypeScript 对非字典对象为 `any[]`）。`Object.freeze` / `seal` / `preventExtensions` 见 3.8；`Object.create(null)` 得到字典（按期望的类型）；`Object.create(C.prototype)`、`Object.create(Object.getPrototypeOf(x))` 得到该类的对象，不运行构造函数，没有自有属性（写入的才有；声明过的字段用 `in` 判断恒为真）；不接受其他对象作原型。

`Object.defineProperty` keeps what the descriptor says (`writable`, `enumerable`, `configurable`), and `Object.getOwnPropertyDescriptor`, `Reflect` and `delete` go by it, as in JavaScript; so does an assignment through `any` to a property that is not of the object's type. An assignment to a property its type declares, to an element of an array or to an entry of a dictionary is done even when it was defined as not writable. Elements of arrays cannot be accessors or not enumerable, nor can the properties a class or an object literal declares: both throw a `TypeError`. The entries of a dictionary (`Record<string, V>`) are always enumerable.

The methods and accessors of the prototypes of built-in classes can be read (`Object.getPrototypeOf(map.values()).next`, `Object.getOwnPropertyDescriptor(Map.prototype, "size")?.get`) and called on objects of the class; `Object.create` does not take these prototypes. The methods of `Array.prototype` that do not change what they are called on take anything like an array (`Array.prototype.slice.call(bytes)`) and give arrays.

`Reflect` has all its functions but `setPrototypeOf`, and no `receiver` (`get`, `set`) nor `newTarget` (`construct`): these are of use with `Proxy` and changed prototypes only, and are compile errors. `Reflect.set` returns `false` for a getter without a setter and for objects that are frozen or get no more properties, as in JavaScript, though an assignment to those is done (see `Object.freeze`). It throws a `TypeError` for a value that is not of the type of the property.

`Promise` 组合子与 `Date`（标准库 S6）：`Promise.all` / `race` / `any` / `allSettled` 的签名与 TypeScript 相同（`T extends readonly unknown[] | []`，数组字面量推断为元组，普通值按已兑现处理），`all` 的结果为 `{ -readonly [P in keyof T]: Awaited<T[P]> }`，`race` / `any` 为 `Awaited<T[number]>`；`allSettled` 为 `{ -readonly [P in keyof T]: PromiseSettledResult<Awaited<T[P]>> }`（元组逐位，与 tsc 相同；前导库用值层面的映射表达式实现，不用 `as`）。`allSettled` 的结果是标准可辨识联合 `PromiseSettledResult<T> = PromiseFulfilledResult<T> | PromiseRejectedResult`（支持按 `r.status === "fulfilled"` 收窄）。`Date` 没有时区：本地时间即 UTC（`getHours() === getUTCHours()`，`getTimezoneOffset()` 为 0，`toString()` 总是 `GMT+0000 (Coordinated Universal Time)`）；`Date.parse` 只认 ISO 格式，且不带时区的日期时间按 UTC 解释；不能对 `Date` 做算术或比较（`d2 - d1`），要用 `getTime()`；`Date(...)` 不带 `new` 的调用不支持（`JSON.stringify(date)` 已自动调用 `toJSON()`）；`Intl` 只有 `DateTimeFormat`（`format`、`resolvedOptions`），与 `toLocaleDateString` / `toLocaleTimeString` / `toLocaleString(locales?, options?)` 一样总是按 `en-US` 格式化（忽略 `locales`；支持 `weekday` / `year` / `month` / `day` / `hour` / `minute` / `second` / `hour12` 等常用选项），本地时间即 UTC。

### 3.4 `null` / `undefined`、比较与真值

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| `any` 上的 `bigint` 运算 | 可用 | `+` 与比较可用（经 `any` 的加法结果仍是 `bigint`）；其他运算抛 `TypeError`，先收窄类型再算 |
| 联合类型的 `===` | 按值或引用 | 类型相同且值相同才相等（字符串比较内容，对象比较引用） |
| JSX `ref={x}`（`x` 为可赋值的变量或字段，类型中没有函数） | 作为普通属性传入 | 同 nsh 的 JSX 改写：传入 `(node) => { x = node; }`，元素把节点赋给 `x`；`x` 为函数（回调 ref、转发的 ref 属性）时原样传入 |
| 类型为 `number` 的槽里泄漏进 `null`（经 `as` 等绕过类型检查得到），参与算术或比较 | `null` 按 `0` 计算（`null + 1` 为 `1`，`null < 1` 为 true） | 按 `NaN` 计算（`NaN`、false）；打印、`typeof`、`=== null` 仍为 `null`。泄漏的 `undefined` 与 JS 相同（按 `NaN`）。为此在每次浮点运算上多做一次判断会让数值密集的代码慢 50% 以上，故不对齐 |

### 3.4a 字面量类型

| 场景 | TS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| 字面量类型 `"a" \| "b"`、`1`、`true` | 只接受这些值；`const` 保留、`let` 拓宽；按 `===` / `switch` 收窄 | 相同（2c 起；运行时表示即 `string` / `number` / `boolean`）；类型显示时值按排序列出（`"down" \| "up"`） |
| A property that tells the classes of a union apart (`shape.kind === "circle"`), written through a wider type (`(c as { kind: string }).kind = "square"`, `any`, `Object.assign`) | Allowed; what is read after narrowing is then missing | Throws a `TypeError` unless the value is one of the literals of the property's type. Objects of object types (`{ kind: "circle"; … }`) take it, as in JavaScript |
| Rest parameter of a union of tuples (`...args: [string] \| [string, number]`) | Allowed | A compile error |
| `keyof T` | 键的字面量联合 | 只有属性的对象类型（含泛型实例化后的 `T`）为键的字面量联合；类、接口、有方法的类型等为 `string` |
| 模板字面量类型 | 匹配模式的字符串 | 期望字面量类型时，插值都是有限字面量类型（字符串、整数、布尔）的模板字符串得到这些组合的字符串字面量联合（`` `h${level}` `` 对 `level: 1 \| 2` 为 `"h1" \| "h2"`，最多 64 种，同 TS）；类型层面的模板字面量类型为 `string` |

### 3.4b 生成器

| 场景 | JS / TS 的行为 | nshs 的行为 |
|------|----------------|----------------|
| `yield` 表达式的值与 `TNext`（C7c 起支持 `next(v)`） | `Generator<T, TReturn, TNext>` / `AsyncGenerator<...>` 的 `TNext` 缺省为 `any` / `unknown`；恢复时省略 `next()` 实参得到 `undefined` | `TNext` 缺省为 `undefined`（未写出 `TNext` 时 `yield` 类型为 `undefined`，`const x: number = yield 1` 编译报错）；省略实参同样得到 `undefined` |
| `Generator`、`AsyncGenerator`、`IteratorResult` | 内置类型；`IteratorResult<T, TReturn = any>` | 前导库中的类、接口与类型别名（`IteratorYieldResult` / `IteratorReturnResult` 的可辨识联合）；用户代码不能再声明同名的类型；`IteratorResult` 的 `TReturn` 缺省为 `undefined` |
| 数组、`Map`、`Set`、字符串的迭代器 | 没有 `return()`：`break` 或解构之后可以接着用 | 相同。直接调用它的 `return()` 不报错，也不结束它 |
| `Generator.prototype.return()` / `throw()` | 支持从外部提前结束或向生成器抛入异常 | 相同（执行 `try / catch / finally` 清理，`for...of` 提前 `break` / `return` / 抛异常也会自动关闭生成器） |

### 3.4c 异步

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| `process.argv`、`process.exit` | 参数来自命令行 | `process.argv` 由宿主给出（`Vm::set_args`）。`process.exit(code)` 与 Node 一样不可捕获（`catch` / `finally` 都不执行）；程序正常结束时以 `process.exitCode` 退出（POSIX 下退出码按 8 位截断） |
| 事件循环 | 宿主（浏览器 / Node）自动运行微任务、定时器与 I/O 回调 | `Vm::load` 结束时运行一次微任务；之后由宿主调用 `Vm::run_microtasks`，或用 `Vm::block_on_idle`（自建 tokio 运行时）/ 在 tokio 运行时中 `await vm.run_until_idle()` 驱动异步宿主函数与定时器（`nshs run` 会这样做）；不驱动时定时器不会触发 |
| `setTimeout` / `setInterval`（C6a 起） | 额外参数传给回调，返回值在 Node 中是 `Timeout` 对象 | 额外参数同样传给回调（回调为 `(...args: any[]) => void`）；返回 `number`；小于 1 ms 的延迟按 1 ms（同 Node）；同时到期的定时器按到期时间、再按创建顺序执行，每个回调之后运行其微任务 |
| 拒绝异步宿主函数 | — | TS 收到 `Error`，`message` 为宿主错误的消息 |
| An `any` of another type given to a function of a module the host registered | Passed as it is | A `TypeError`, as by a function of the program. Modules the host says are the web's (`Project::web_modules`) and its global files convert it, as the language's functions do |
| 顶层 `await`（C7b 起） | 只在 ES 模块中允许；被拒绝时进程以未处理的拒绝结束 | 任何文件的顶层都允许（`nshs` 的文件都按模块处理）；之后的顶层代码在微任务中继续，被拒绝时错误从微任务中抛出，程序以 `uncaught` 错误结束 |
| `Promise` 的方法 | 只有 `then` / `catch` / `finally` 与静态方法 | 另有 `fulfill` / `fail`（直接兑现、拒绝）、`onSettled`、`isSettled`、`unwrap` |
| `then` 的签名 | `then<TResult1, TResult2>(onfulfilled?, onrejected?)` | 相同（两个回调都可省略；回调返回 promise 时自动展开，按声明的 `Awaited` 类型）；`onrejected` 的参数类型是 `Error` |
| `await x` / `Promise.resolve(x)`，`x` 为 `unknown` / `any` | 值是 promise 时跟随它（`Promise.resolve(p)` 就是 `p`） | 同样跟随（任何类型参数的 `Promise<X>`，经前导库的 `__AnyPromise` 以 `unknown` 传出值），但得到的是新的 promise，比 Node 晚两个微任务 |
| `Promise<any>` 与 `Promise<T>` 互相赋值、`any` / `unknown` 赋给 `Promise<T>` | 只改静态类型，同一个 promise | `Promise<unknown>` 与 `Promise<any>` 之间相同；其余为新的 promise，跟随原来的（`Promise.retype`），兑现值按 `T` 检查，不符时该 promise 以 `TypeError` 拒绝；多一个 promise、晚两个微任务 |
| 接口 / 对象类型中返回不同 promise 的重载方法（`readdir(p, { withFileTypes: true }): Promise<Dirent[]>` 与 `readdir(p): Promise<string[]>`） | 各重载独立 | 合并为一个分派签名（参数为各重载对应参数的联合，结果为 `Promise<unknown>`，调用处再按所选重载转换）；由实现为 `...args: any[]` 的重载函数提供时，缺省的可选参数以 `undefined` 传入（`args.length` 为分派签名的参数个数） |
| 接口 / 对象类型中一个返回 `void`、一个返回值的重载（`bind(k, f): void` 与 `bind(k): string \| undefined`） | 各重载独立 | 合并为一个分派签名，结果为 `unknown`，调用处按所选重载转换（视同 `any`） |
| `reject`（执行器的与 `Promise.withResolvers<T>()` 的） | `reject(reason?: any)` | 只收 `Error`；`resolve` 收 `T` 或 `Promise<T>`（同 JS，跟随它；不收只有 `then` 的 `PromiseLike<T>`），以自身兑现时以 `TypeError` 拒绝 |
| 微任务的先后 | 规范规定的次数 | `then` / `catch` / `finally`、`await` 原生 promise、以 promise 兑现（晚两个）与 node 相同。不同：`async` 函数返回 promise 时晚 2 个而不是 3 个；`await` 自定义的 thenable 晚 1 个而不是 2 个；`for await` 遍历异步生成器与同步可迭代对象、`generator.return()` 的次数较少。只影响互不等待的几条异步链之间的先后 |

### 3.4d bigint 与 symbol

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| `bigint` 的性能 | 引擎内置 | 前导库中的 TS 实现（10^7 进制），大数除法较慢 |
| A symbol made text without `String` or `toString` (`` `${s}` ``, `"" + s`, `[s].join()`) | A `TypeError` (tsc rejects the first two for the type `symbol`) | The text `Symbol(description)` |
| `number` 的 `toLocaleString(locales?, options?)` | 按区域设置与 `Intl` 选项格式化 | 总是按 `en-US` 格式（千位 `,` 分组，小数点后至多 `maximumFractionDigits`（默认 3）、至少 `minimumFractionDigits`（默认 0）位）；`locales` 接受但不使用，`options` 只支持这两项 |
| `bigint` 值的方法 | 只有 `toString` / `toLocaleString` / `valueOf` | 另有实现运算符的 `add`、`sub`、`cmp`、`eq`、`inc` 等（前导库用 `@operator` 声明，不对用户开放该装饰器） |

### 3.4e 二进制数据（`ArrayBuffer`、`DataView`、类型化数组）

| 场景 | JS / TS 的行为 | nshs 的行为 |
|------|----------------|----------------|
| 可变长度的 `ArrayBuffer`（`resize`、`maxByteLength`） | 支持 | 不支持（编译错误）；`SharedArrayBuffer` 与 `Atomics` 支持（一个程序只有一个线程，`Atomics.wait` 抛 `TypeError`）；`transfer` / `transferToFixedLength` / `detached` 支持 |
| `ArrayBuffer` 的最大长度 | 由引擎决定（V8 约 2^53 - 1 内的可分配值） | 2^31 - 1 字节，更大为 `RangeError: Invalid array buffer length` |
| `ArrayBufferView` | 只是接口类型 | 前导库视图基类的类型别名（不能作值使用，与 TS 相同） |
| `ArrayBuffer` 的成员 | 只有标准成员 | 另有内部字段 `__bytes`（视图共享的字节数组） |
| `BigInt64Array` / `BigUint64Array` 与 `DataView` 的 `getBigInt64` 等的性能 | 引擎内置 | 经前导库的 `bigint`（10^7 进制）转换，每个元素读写都要构造 `bigint`，比数值类型化数组慢得多 |
| 类型化数组的类型参数（TS 5.7 起 `Uint8Array<ArrayBuffer>`） | 有 | 不是泛型 |
| 类型化数组的构造参数与 `set` 的来源 | 数组样对象（`ArrayLike`）、可迭代对象 | 数组或任意 `Iterable<number>`（含 `Set`、生成器），不收只有 `length` 与下标的普通对象 |
| 类型化数组的 `keys` / `values` / `entries` 与迭代器 | `ArrayIterator` | `Generator`（同数组） |
| `Buffer`（模块 `buffer`） | `Uint8Array` 的子类，有内存池（`Buffer.from` 的小缓冲区共用一个 8 KB 的 `ArrayBuffer`，`byteOffset` 非 0） | 同为 `Uint8Array` 的子类，`slice` / `subarray` 共享内存；没有内存池，每个 `Buffer` 有自己的 `ArrayBuffer` |
| `new Buffer(...)` | 已弃用的构造（字符串、长度、数组） | 只收 `u8[]`（直接接管，不复制）或 `ArrayBuffer` 视图参数；请用 `Buffer.from` / `alloc` |
| `Buffer` 的内部成员 | 无 | 另有 `toBytes()`（复制为 `u8[]`）、`Buffer.fromBytes(u8[])` 与内部的 `_raw()`（供宿主函数） |

### 3.5 类与对象

| 场景 | JS / TS 的行为 | nshs 的行为 |
|------|----------------|----------------|
| 字段初始化的顺序 | 取决于 `useDefineForClassFields`；ES2022 语义下字段初始化器先于参数属性 | 参数属性先于字段初始化器（与 `useDefineForClassFields: false` 相同）；派生类在 `super(...)` 之后执行 |
| 把方法取出当值（`const set = obj.set`、`then(signal.set)`） | 得到未绑定的函数，调用时 `this` 为 `undefined` | 得到绑定了 `obj` 的函数（相当于 `obj.set.bind(obj)`；`obj` 只求值一次）；接口方法与类方法相同；方法值的 `call` / `apply` / `bind` 照给出的 `this` 执行，`this` 须是同一个类的对象（用到 `this` 的方法给了别的对象时抛 `TypeError`；没有用到的照常执行）；`o = { f: a.f }; o.f()` 同此。例外：经参数转手再存进属性的方法（`this.cb = cb; this.cb()`）仍以 `obj` 为 `this`。每次读到的是同一个函数：同一个类的方法不论从哪个实例、经哪种类型（类、接口、`any`）读取都 `===`，作 `Map` / `Set` 的键也相同；对象字面量的方法是它自己的函数；`name` 与 `length` 是方法的 |
| 给对象或类的方法赋值（`this.f = this.f.bind(this)`、`o.f = g`、`C.make = g`、`(o as any).f = g`、`delete (o as any).f`） | 对象从此有自己的函数 | 相同：程序里写到过的方法名编译成可替换的（见 `driver/methods.rs`）。例外都明确报错：泛型、重载、带装饰器、用 `this` 的静态方法，以及库的类的方法赋值是编译错误；程序里没有写明的名字（`(o as any)[name] = g`）、不可枚举的 `Object.defineProperty(o, "f", …)`、替换访问器、经 `x.constructor` 写属性抛 `TypeError`（经 `C.prototype` 见“Changing a prototype at run time”） |
| A field with the name of a method of the base class (`class B extends A { save = () => … }`) | Hides the method | The same, also where code knows the object as an `A`; printed and listed, it comes before the fields `B` adds. A method, field or accessor in place of one of another kind that `tsc` rejects (TS2423–TS2426, TS2610, TS2611) is a compile error |
| 方法调用 | 原型链查找 | 编译期确定：无子类覆盖时静态调用，否则查 vtable（行为相同，只是不能在运行时改原型） |
| 覆盖的方法签名不同（参数更宽或更多、返回类型更窄、`async` 方法的 promise 兑现另一类型的值） | 直接调用子类的方法 | 相同，经父类调用时在中间转换参数与结果；promise 是新的一个，随原来的完成，晚一个微任务。结果不能转换时（`Map<string, Dog>` 作 `Map<string, Animal>`、`Generator<string>` 作 `Generator<string \| number>`）是编译错误 |
| 枚举 | 运行时存在枚举对象（数字枚举有反向映射） | 成员是编译期常量；把枚举当作值（`Object.values(E)`、`keyof typeof E`、`E[k as keyof typeof E]`、`const e = E`）时才有枚举对象（同 JS 含反向映射的名字，只生成一次；它的类型不含反向映射，对 `e` 写 `e[0]` 是编译错误）；枚举类型即 `number` / `string`，字符串枚举也接受普通字符串。数字枚举的反向映射 `E[n]`（C5b 起）读一个按值排列的常量名字数组：没有对应成员的值得到 `undefined`（同 JS；`E[n]` 的类型是 `string`） ；`{ ...E }` 展开数字枚举时没有反向映射的名字 |
| 命名空间 | 运行时是对象；未导出的成员在外部不可见 | 编译期展开为带限定名的声明；未导出的成员在外部也可以通过 `N.x` 访问 |
| 命名空间与同名函数 / 类 / 枚举合并 | 命名空间的成员成为函数（类、枚举）对象的属性，经别名也能访问（`const g = f; g.x`） | 只能经声明的名字（或导入的名字）访问（`f.x`）；`f` 作为值仍是函数本身 |
| 命名空间作为值（`const m = N`、`const m = Math`） | 始终是同一个对象，`let` 成员的变化实时可见，可以经对象修改 | 每次用到时生成一个新对象，内容是导出的函数、变量、类与嵌套命名空间的当前值（`N === N` 为 `false`，经对象的修改不影响命名空间，之后的变化也不反映到已生成的对象）；传给期望对象类型的地方只含该类型有的成员。`Math` 在标准库中是命名空间 |
| `import.meta` | 宿主提供的对象（`url` 等） | 只有 `url`：模块文件的 `file:` URL（编译时确定） |
| 动态导入 `import("./m")`（源为字符串字面量）、把 `import * as m` 的 `m` 当值 | 按需异步加载模块，得到模块命名空间对象的 promise | 模块随程序一起编译；只由 `import()` 到达的模块（及只由它们静态导入的模块）在第一次 `import()` 时才运行，其余在启动时按静态导入的顺序运行，同 JS（出错的模块每次 `import()` 都以同一错误拒绝）；可被后续程序接续的程序（`Vm::replace`：热更新、扩展）在启动时运行全部模块；命名空间对象是一个新对象，含模块当时的顶层值（变量、函数、类）、导出别名与默认导出（泛型函数除外） |
| 模块（TS 文件之间的导入） | 只能导入 `export` 的声明 | 被导入文件的所有自身顶层声明都可以导入（不检查 `export`），仅 `import` 引入而未再导出的名字不会泄露；别名导出与再导出（`export { a as b }`、`export ... from`、`export * [as ns] from`）及匿名 `export default` 均受支持 |
| 顶层声明与标准库全局同名（`class Map`、`function isNaN`、`const Math`） | 模块文件中遮蔽全局；脚本文件（无 `import` / `export`）中报重复声明，或与全局的 `interface` 合并 | 所有文件都按模块处理：用户声明遮蔽标准库的同名全局，标准库内部仍用自己的定义；不能用同名 `interface` 扩充内建类型；同一名字在用户代码中声明两次仍报错 |
| 对象字面量的属性顺序（`JSON.stringify`、`Object.keys`、`for...in`、`console.log`） | 每个对象按自己创建时的属性顺序 | 相同；在编译期按字段展开的 `for...in`、`Object.values` / `entries` 按类型的属性顺序；展开（`{ ...a, x }`）中被后写的同名可选属性排在最后，运行时才知道的属性排在已知属性之后 |
| `Object.values` / `entries` of an object with optional properties | `T` for `{ x?: T }` | The same where the type of the argument is declared (a variable, parameter or property with a type, through aliases and mapped types); otherwise `T \| undefined`, as for a variable without a type. |
| `row[0]` of a `[string, ...number[]]`, after the array was changed so that something else is there (`row.reverse()`, a write through another reference) | The value that is there | Throws a `TypeError` where the element is read |
| 省略的可选属性（`const o: { a?: number } = {}`） | 对象没有这个属性 | 相同：`Object.keys`、`in`、`console.log`、展开都没有它；可用 `delete` 去掉。之后赋值（也包括 `o.a = undefined`）时才成为它的属性，排在已有属性之后 |
| 类的静态字段（`Object.keys(C)`、`values`、`entries`、`{ ...C }`、`Object.assign({}, C)`） | 类自己的可枚举属性，按声明顺序 | 相同（含 `private` 的，不含 `#x`）；`for...in` 不列出继承的静态字段，`console.log(C)` 不显示它们 |
| `console.log` of a class | Its static fields too: `[class N] { x: 1 }`; for `Error`, Node.js's `stackTraceLimit` | The class only: `[class N]`, `[class P extends N]`, `[Function: Error]` |
| `length` of a built-in class (`Map.length`) | How many arguments it takes | A compile error, and `undefined` of an `any`. That of the program's classes is the same |
| The type `Function` | Any function or class. Calling one gives `any` | The same. An `any` that is neither is a `TypeError` where it becomes a `Function` |
| The order of a field that sets a method of the base class (`class B extends A { k = 4; a = () => 1 }`, `a` a method of `A`) | In the order the fields are declared: `k`, `a` | Before the other fields of the class: `a`, `k` (`console.log`, `Object.keys`); compiled to JavaScript as in JavaScript |
| `Object.entries(o)` / `values(o)` where `o` has a value of another type than its properties (`Record<string, string>` from `JSON.parse` with a number in it) | Gives the value as it is | `TypeError`, as the result would not be of its type; `Object.entries(o as any)` gives all. An object of an interface type has values of type `any` there, as in TypeScript |
| 函数或块内声明的类 | 每次执行到声明时创建新的类（静态成员各自独立） | 相同：静态成员每次执行到声明时初始化，可以读函数的变量。不同：在函数内用局部的 `const k = Symbol()` 命名成员时，该符号每个声明只有一个，不是每次执行各一个 |

### 3.6 函数与闭包

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| 函数体内的函数声明 | 提升到作用域开头，可以先调用后声明 | 同样提升（C5a 起）；引用了同一块中 `let` / `const` / 类声明的函数提升到第一个引用它的语句之前（它引用的这些声明都在该语句之前时；其捕获的变量在创建闭包时必须已存在），否则留在原处：在它之前的闭包可以引用它，但在声明执行前调用时它是 `undefined`，抛 `TypeError`（`f is not a function`；JS 中为所引用变量的 `ReferenceError`） |
| 闭包引用同一块中后声明的 `const` / `let` | 允许（`const run = () => shell(); const shell = ...`），声明执行前调用抛 `ReferenceError` | 同样允许：变量在引用处之前按其声明的类型（注解，或探查初始化式得到）先行声明，在声明处赋值；声明执行前读到 `undefined`（JS 中抛 `ReferenceError`）。类型在引用处推断不出（初始化式用到更后面才声明且无法同样先行声明的名字）时报错 |
| 展开实参的求值顺序（`f(a(), ...b())`） | 从左到右 | 展开的操作数先于其他实参求值 |
| `数组 as [A, B]` | 只在编译期起作用 | 同一个数组；运行时检查各元素的类型，不符抛 `TypeError` |
| 对象类型 `{ 0: A; 1: B }` | 与元组不同的普通对象类型 | 元组即以 `0..n-1` 为字段的对象类型，二者是同一类型（诊断中显示为 `[A, B]`） |
| 声明后给函数加属性（`const read = () => v; read.set = (x) => ...`、`function f() {}` 之后 `f.count = 1`，TS 3.1 的 expando 函数） | 函数对象上的属性 | 支持（值不限于函数；模块顶层与函数内都可以）：`f` 的类型与 tsc 相同（`{ (): T; set: ... }`），`typeof f` 为 `"function"`，经 `any` 调用、读属性照常。泛型与重载的函数、`const f = ((x) => …) as F` 之后按 `F` 加的属性同样支持；不支持类型引用自身的属性（`f.helper = f`） |
| 闭包的默认参数（`(x, y = 2) => ...`） | — | 行为相同；数值等值类型的默认参数在调用者一侧的类型是 `T \| undefined`，传入时装箱 |
| 函数属性签名不同的对象赋给对象类型（`{ g: () => boolean }` 作 `{ g?: (x: number) => boolean \| void }`） | 同一个对象；读到、写入的都是原函数 | 可选属性同样允许（参数更少、返回更宽；接口与按名读取的对象类型都是）：经目标类型读该属性得到一个转换后的新函数（每次读都新建，`p.g === p.g` 为 `false`）；经目标类型写入时把值转换为字段的签名，返回值按 `as` 收窄（`undefined` 照常通过），无法转换的写入抛 `TypeError`（JS 中照常写入）。必选属性（按字段直接读）只允许返回更宽，参数更少仍报 NSHS2001 |

### 3.6a `any`、`unknown` 与其他

| 场景 | TS / JS 的行为 | nshs 的行为 |
|------|----------------|----------------|
| `globalThis` | 全局对象 | 名字已知时 `globalThis.x`、`globalThis["x"]` 即全局名字 `x`（含标准库、全局文件与宿主的声明；TS 中 `let` / `const` 不是 `globalThis` 的属性；被局部变量或模块自己的声明遮蔽时仍是全局的那个），程序加的属性（`declare global { var x }`、`(globalThis as any).x = …`）存于一个对象。作为值使用时（`const g = globalThis as any; g[name]`）运行时按名字读到各全局名字；为了不让程序带上整个标准库，程序文本中没有出现过的内建名字读取时抛 `TypeError`（`in`、`Object.getOwnPropertyNames` 照常）。`typeof globalThis` 类型为 `any`；内建的类不能替换：`globalThis.Date = Fake` 执行到时抛 `TypeError`，`globalThis.Map ??= Polyfill` 保留原有的类 |
| 替换标准库的函数（`Math.random = () => 0.5`、`Date.now = …`、`console.log = …`、`globalThis.setTimeout = …`，包括经 `any` 的 `obj[name] = f` 与 `Object.assign` / `defineProperty`） | 函数是可写的属性 | 相同：程序可能赋值的函数编译为变量，所有调用看到新值；标准库自己的代码仍用原来的函数（`new Date()` 不受 `Date.now` 影响，与 JS 相同）。泛型或有重载的函数（`Object.keys`、`JSON.stringify`、`Promise.resolve`）与类不能替换：`Object.keys = f` 编译出错，经 `any` 或 `globalThis` 写入抛 `TypeError` |
| 对象字面量方法中的 `this` | 调用时的接收者 | 方法所在的对象；复制到别的对象后调用（`{ ...o }.m()`）、经 `o.m.call(other)` 调用时是接收者。不同：方法取出后单独调用（`const f = o.m; f()`）时 `this` 仍是原对象（JS 中为 `undefined`） |
| `Error` 的 `name`、`message` | `new Error()` 自己没有 `message`，`name` 在原型上 | 总是自己的属性（`Object.hasOwn(err, "name")` 为 true）；不可枚举，`Object.keys(err)`、`{ ...err }`、`JSON.stringify(err)` 没有它们，与 JS 相同 |
| 对象字面量中的 getter / setter | 对象自身的访问器属性 | 读写照常调用（支持赋给接口 / 对象类型）；有 getter 的属性按源码顺序出现在 `Object.keys` 与 `for...in` 中（同 JS；`Object.defineProperty` 定义的访问器同样按名字列出，不可枚举的不列出），`console.log` 显示为 `[Getter]` / `[Setter]`（同 node），`JSON.stringify` 读出 getter 的值；展开（`{ ...o }`）时与 JS 相同地读取 getter 的值、复制方法。只有 getter 的属性（类或字面量）与 `readonly` 字段可以当作对象类型 / 接口的可写属性（TS 同样允许），经它写入只有 getter 的属性抛 `TypeError`（同 JS 严格模式），写 `readonly` 字段则照常修改 ；名字是运行时的值（`get [key]() { … }`）时对象为 `any`，访问器在运行时定义，这样命名的函数没有 `name` |
| 展开对象的联合或可空值（`{ ...(c ? a : b) }`、`{ ...opt }`） | 结果是各成员展开的联合 | 结果是一个对象类型：只在部分成员上的属性按运行时是否存在读取（不在时为 `undefined`），可能缺少的属性读到 `undefined` 时保留前面同名属性的值；是否存在（`"p" in 结果`）与属性的顺序同运行时的对象 |
| 展开属性未知的值（`{ ...o }`，`o` 为 `object` / `unknown` / `any`、字典（`Record<string, V>`、索引签名）、数组、字符串，或含它们的联合：`Headers \| Record<string, string> \| undefined`） | 复制运行时的自有可枚举属性；结果类型不含这些属性，后写的同名属性不检查类型 | 同样在运行时复制（design.md 11.17，`NSHS-P2005` 警告）：只由字典组成的字面量（`{ ...r1, ...r2 }`、`{ ...r, [k]: v }`）或期望类型是字典时，结果是字典；否则是写出的属性已知的对象，其余属性进入它的动态区（`Object.values` / `entries` 的元素因此为 `any`）；展开之后再写的同名属性优先。写出的属性被展开的值改成其他类型（`{ a: 1, ...r }`，`r.a` 为字符串）时，对象照常有这个值（打印、`JSON.stringify`、`Object.keys` 同 JS），按声明的类型读它抛 `TypeError`；期望类型是字典而值不符时，展开时就抛 `TypeError`。 |
| 展开到有期望类型的对象字面量（`f({ ...props })`，参数类型没有 `props` 的某些属性），或展开类型没有写全属性的值（接口的值背后的对象有更多属性） | 多出的属性照样复制到新对象，顺序按运行时的对象 | 相同：按类型静态复制后，运行时的属性与类型所说的不一致时再按名字补上（多出的进入动态区）、按实际顺序排列；类的方法不是自有属性，不复制 |
| 属性不同的对象字面量作条件表达式的两个分支（可以嵌套：`a ? (b ? { x: 1 } : { y: 2 }) : {}`；一边是 `{}` 时另一边可以是任何对象：`c ? opts : {}`）、或作函数的多个返回值（`c ? { x: 1 } : {}`） | 各字面量类型的联合，经“对象字面量归一化”读取缺少的属性为 `undefined` | 一个对象类型：两边的属性，只在一边的为 `T \| undefined`（两个分支都按该布局创建）；因此与 TS 不同，展开这类值得到的对象也能读这些属性（TS 中展开结果是联合，读只在一边的属性报错）；属性顺序按合并后的对象类型（按名字排序），`JSON.stringify` 等看到的顺序可能与 node 不同 |
| 函数内的类使用外层变量 | 闭包，共享变量 | 相同（不可变变量按值捕获，被重新赋值的外层变量通过共享堆单元读写） |
| 标签模板 ``tag`...` `` | 字符串数组按调用点缓存且冻结，带 `raw` | 相同（同一处调用总是同一个数组，带 `raw`；未冻结：不检查写入），支持类型参数 ``tag<T>`...` ``；``String.raw`...` `` 直接作为标签也支持 |
| 字典的键类型 | `string`、`number`、`symbol` | 相同（`number` 与 `string \| number` 在运行时统一转为字符串键；`Record<symbol, V>` 的键是符号） |
| `in` 运算符 | 任何对象 | 字典按键查找；字段静态已知的对象（类实例、对象类型、接口）按字段名比较（字面量键在编译期得出结果）；类未声明的属性（`"code" in error`）在运行时按名字查找（子类的字段、访问器与对象的动态区，`NSHS-P2003`），为真的分支把值收窄为 `C & { code: unknown }`（同 TS）；`any` 与 `object` 的值在运行时按名字查找（字段、方法、访问器、动态区，数组的下标与 `length`；数组的方法名为假，JS 经原型为真）；对象的联合只支持字面量键 |
| Members of `Object.prototype` in `in` | `"toString" in o` is `true` for every object | Only the object's own properties and its class's members count: `false` |
| An object literal looked up where it is written (`({ a: 1 })[key]`) with the name of a member of `Object.prototype` | `({ a: 1 })["toString"]` is the inherited function | Only the properties written in the literal are found: `undefined` |
| A built-in method of an array replaced through `any` (`(xs as any).push = f`) | Every call uses `f` | The assignment throws a `TypeError`, as for the methods of classes: calls were compiled for the built-in one. (A value that is no function becomes a property.) |
| Objects without a prototype (`Object.groupBy(…)`, `m.groups`) in `console.log` | `[Object: null prototype] { … }` | Without that prefix |
| `any` 类型 | 关闭类型检查 | 支持（design.md 11.17，E2 起）：读写属性、索引、调用方法与函数、运算符（`+` 按运行时种类拼接或相加，比较按 JS 规则，其余按数值）、`+=` / `++`、`for...of`、`??` / 条件表达式与其他类型混合（结果为 `any`）都在运行时进行，每处给出 `NSHS-P2001`…`NSHS-P2006` 警告（`// @nshs-allow` 可放行）。不同：`any` 赋给具体类型时在运行时检查，不符抛 `TypeError`（TS 不检查；`undefined` / `null` 照常通过，同 TS）；`any` 赋给 `void` / `undefined`（如 `Promise<void>` 的 `resolve(v)`、重载返回 `void` 而实现返回 `any`）时不检查，值被丢弃为 `undefined`（TS 中保留原值）；经 `any` 写类的字段时按字段的类型检查，不符抛 `TypeError`（如把字符串写入 `number` 字段）；不存在的属性写入对象的动态区。`any` 赋给或转为接口、对象类型（含其数组、嵌套对象、可为 `undefined` / `null` 的类型，如 `JSON.parse` 或 `res.json()` 得到的对象）时原对象照用，属性在运行时按名字读取、按属性类型检查（开放接口）；其中表示不同的属性（`Record<string, V>`、`number[]` / `boolean[]` 等）在第一次读出时转换为新的字典或数组并写回该属性，之后读到的是同一个对象，修改得以保留；直接把 `any` 赋给 `Record<string, V>` 或 `number[]` 得到的是副本（之后的修改不影响原对象，TS 中是同一个对象）。数值或布尔数组转为 `any[]` / `unknown[]` 时同样得到副本（元素装箱的新数组）。声明文件（`.d.ts`）中的 `any` 也是 `any`（同 TS；`fetch` 的 `res.json()` 为 `Promise<any>`，结果可直接赋给具体类型，运行时检查）。经 `any` 调用函数时实参多于形参则丢弃多余的、少于则补 `undefined`（同 JS）。形参是函数类型时，闭包实参按调用约定检查（各形参与返回值的机器表示相同即可，`void` 返回不限），不按类型：`(s: string) => …` 传给 `(x: number) => …` 抛 `TypeError`，未标注的 `(x) => …` 形参为 `any`，传给 `number` 形参同样抛错。实参转为形参类型；形参是接口或对象类型时，动态对象（如 `JSON.parse` 得到的）照样可以传入，属性按名字读取（函数一旦转为 `any`，其形参中的接口即为开放接口）。`for...in` / `Object.keys` 作用于 `any` 时在运行时列出自有键（类声明的字段、动态区里的属性、字典的键、数组的下标；数组的下标字符串经 `any` 索引读到元素）。经 `any` 调用字符串与数组的方法（`v.map(...)`、`v.push(...)`、`s.toUpperCase()`）时在运行时判断值的种类，调用字符串或 `any[]` 的方法（数值、布尔数组按 `any[]` 读的是副本：会修改数组的方法 `push` / `sort` 等只用于元素按引用存放的数组，数值数组经 `any` 调用这些方法抛 `TypeError`）；期望 `any` 形参的回调可声明具体类型的形参（`xs.map((x: number) => …)`，`xs: any[]`，同 tsc），进入函数时检查转换。展开实参（`f(...xs)`）与 `for...of` 遍历 `Map` / `Set` / 迭代器同 JS |
| `unknown` 的值 | 可以 `as` 成任何类型，或收窄后使用 | 只能经 `typeof`、`instanceof`、`=== null` / `=== undefined` 等收窄后使用（`===` / `!==` 可直接与其他值比较）；不收窄而读取属性、长度，调用方法与函数，比较或打印，用公开模块 `reflect`（`getField`、`lengthOf`、`fieldNames`、`hasField`、`callMethod0`…`callMethod4`、`call0`…`call6`、`deepEqual`、`inspect`），方法名可以是任意字符串，在运行时查找 |
| `path.format(parsed)` 传入 `ParsedPath` | 允许 | 参数类型只是 `FormatInputPathObject`：接口联合上类型不同的公共字段不能读，`ParsedPath` 的字段类型又与之不同；写 `path.format({ ...parsed })` |
| `fs.readFileSync` / `readdirSync` / `promises.readFile` / `readdir`、`child_process.execSync` / `execFileSync`、`dns.resolve` 的结果 | 按重载得到 `string` / `Buffer` 等 | 相同（按选项与记录类型的重载）；选项不是字面量、类型只知道是 `EncodingOptions` 等时得到 `string \| Buffer`（异步版本为 `Promise<string> \| Promise<Buffer>`） |
| 经 `reflect` 的 `call*` / `callMethod*` 调用函数 | — | 实参按被调函数的参数类型在运行时转换；参数是对象类型、接口或字典时不能经反射调用（`TypeError`），这类监听器的参数写 `unknown` 并用 `getField` 读取 |
| `x as T` / `<T>x` | 只在编译期起作用，运行时不检查；可以向下转型 | 不改变值的转换不生成指令（design.md 11.14），允许：恒等、类的向上转型、对象到接口、字面量到其基础类型或更宽的字面量联合、引用值放入引用的联合，以及与 TypeScript 相同、不检查值的到字面量的收窄（`str as "a" | "b"`、`Object.keys(o) as K[]`，含数组元素）。类实例转为带有类未声明的可选属性的对象类型（`(err as { code?: string }).code`，与 TS 相同地允许）时，这些属性在运行时按名字读写（对象的动态区，design.md 11.17），给出 `NSHS-P2003` 警告；读出的值按声明的类型检查，不符抛 `TypeError`（TS 不检查；`undefined` 照常通过）；经这类对象使用的接口不再按唯一实现类直接调用。缺少的是类实例的必有属性时仍是编译错误。对象（含 `{}`）转为缺少某些属性的对象类型（`const out = {} as T`、`o as { x: number }`，TS 允许）时，缺少的属性同样在运行时按名字读写（`NSHS-P2005`），通常由 `Object.defineProperty` / `defineProperties` 补上：它们把数据属性或 getter / setter 放入对象的动态区（类声明的字段不能重新定义，抛 `TypeError`；TS 中可以），读出的值按类型检查，从未定义的属性读到 `undefined`（同 JS）。不经 `as` 时同理：对象、接口值或它们的联合（含属性里嵌套的对象）赋给或传给带有它缺少的可选属性的对象类型或接口（`const b: { x: number; y?: number } = a`、`Finish` 当作 `ViewStyle`，TS 允许），或目标是含这类成员的联合时，原值照用，目标的属性在运行时按名字读取（`NSHS-P2005`），因此属性的类型可以更窄（`number` 读作 `number \| string`）；读出的值按目标属性的类型检查（含联合与字符串字面量类型，`"a" \| "b"` 的属性读到别的字符串抛 `TypeError`）。字典（`Record<string, V>`）转为属性类型为 `V`（或可由它转换）的对象类型（`Object.fromEntries(...) as Record<Id, string>`，TS 允许）时，所有属性同样按名字从字典读写（`NSHS-P2005`），缺少的键读到 `undefined`。接口与对象类型的联合读各成员都有、但类型不同的属性（`(c ? finish : { backgroundColor: "red" }).backgroundColor`）时同样按名字读取（`NSHS-P2005`）。属性类型是递归的数组类型（`type R<T> = readonly (T \| R<T>)[]`）时按递归结构逐层检查。属性类型是函数类型（`onSelect?: () => void`）时无法在运行时检查：只有源对象没有这个属性、或其字段类型与目标相符时才允许这类转换（静态可证），按名字读取时只从字段类型相符的类的对象读出函数；其他对象（如经 `any` 构造的动态对象）上的函数在开放接口中读出时包装为该函数类型（调用时实参转为 `any`、结果按返回类型检查，不符抛 `TypeError`；TS 不检查），非开放接口中只能是 `undefined` / `null`，否则抛 `TypeError`；源对象完全没有的可选属性，即使其类型无法在运行时检查（如含函数的联合 `JSX.Element`），也允许这类转换，读到 `undefined`；源是类的访问器时仍是编译错误。字典（`Record<string, V>`、`{ ...style }` 中展开的字典）可当作属性全部可选、值可检查的对象类型（含只有 getter / setter 的样式接口），各属性按名字读取。向下转型（联合到成员或更小的联合、父类到子类、`unknown` 到可在运行时检查的类型：`style.height as number`、`data as string`、`animal as Dog`）在运行时检查，值不属于目标类型时抛 `TypeError`（如 ``cannot convert a string to `number` ``；TS 不检查）；`undefined` / `null` 照常通过（`undefined as number` 得到 `undefined`，同 TS）；函数转为返回更窄类型的函数（`item as () => User`，`User` 是 `() => Row` 返回值联合的成员）得到包装函数，每次调用检查返回值，不符抛 `TypeError`（TS 不检查）；对象类型转为属性类型更窄的同名属性对象类型（含其数组：`items as Item<"bold" \| "italic">[]`，`items: Item<Mark>[]`）时原值照用，目标的属性按名字读取（`NSHS-P2005`），读出的值按目标类型检查，不符抛 `TypeError`（TS 不检查）；源对象可以有目标没有的属性、缺少目标的可选属性（读到 `undefined`），属性类型可以是更窄的联合（`string | undefined` 对 `string | null | undefined`）或递归地如此的对象类型及其数组（`node as DocNode | null`，`node: RichNodeJSON | null`）；对象类型的联合转为其中某些成员可转换的对象类型（`row as { title: string }`，`row: { week: number } | { title: string; detail: string }`，TS 允许）时同样按名字读取，不含这些属性的成员读到 `undefined`；`unknown` 到对象类型或接口仍是编译错误（见下文）；改变表示的转换（原始值装箱为 `unknown` 或含原始值的联合）也是编译错误，赋给对应类型的变量即可 |
| 函数传给 `(...args: any[]) => void`（`setTimeout(resolve, ms)`） | 参数类型不检查，`(v: undefined) => void` 收到什么都照用 | 允许（目标返回 `unknown` / `any`、或在与 `null` / `undefined` 的联合中也一样）；剩余实参按函数各参数的类型在运行时检查后传入，不符抛 `TypeError`（`undefined` 与缺少的实参照常传入，同 JS） |
| 有方法的值（类实例、接口值、`Signal<T>`）当作只含函数属性的对象类型（`{ set: (v: boolean) => void }`） | 原值照用 | 允许；转换为新对象，属性为原值的方法（已绑定 `this`），因此与原值不是同一个对象（`===` 为 `false`），之后给属性赋值也不影响原值 |
| 函数类型的属性当作接口的方法（`{ set: (v: number) => void }` 赋给 `{ set(v: number): void }`） | 原值照用 | 相同（原对象照用，方法调用其属性中的函数） |
| 抛出非 `Error` 的值 | 原样抛出，`catch` 得到原值 | 相同（`throw "x"`、`Promise.reject(1)`、`gen.throw(v)` 都可以）。`catch (e)` 的变量是 `any`，写明 `unknown` 时按 `unknown` 收窄 |
| `Error` 子类中的 `get name()` / `get message()` | 每次读取时调用 | 对象造好时（构造函数结束处）求一次值；此后访问器所读的字段再变，`name` / `message` 不变。`message` 的访问器只在没有给出消息时起作用（同 JS） |
| `const u: U = JSON.parse(s)`（期望类型为 `U`） | 返回 `any`，不检查 | `JSON.parse` 是前导库中的泛型 `parse<T>(text): T`，`T` 由期望类型推断（通用的泛型推断规则），按 `U` 直接解析并检查，类型不符抛 `TypeError`（缺少的属性为 `undefined`）；推断不出时 `T` 为其缺省类型 `any`（`parse<T = any>`，同 TS 的推断规则与返回类型），得到的值经 `any` 在运行时读取 |
| An array in parsed data where the type is an object (`[]`, which some JSON encoders write for an empty table) | Used as it is | Used as it is when all properties of the type are optional, each of which then reads as `undefined`; else a `TypeError`. In a union with an array type it is of that one |
| `JSON.parse` 的 `reviver` 参数 | 支持 | 不支持（design.md 11.14） |
| `JSON.parse<T>(s)` | 没有类型参数（返回 `any`） | 见 4.4 |
| 重载函数的调用结果 | 类型为所选签名的返回类型，运行时不检查 | 实现的返回值按所选签名的返回类型在运行时检查，不符抛 `TypeError`（`undefined` 照常通过） |

### 3.7 异常

| 场景 | JS 的行为 | nshs 的行为 |
|------|-----------|----------------|
| 运行时错误 | 各引擎自己的错误类型与消息 | 读取或调用 `null` / `undefined` 的消息同 V8（`Cannot read properties of undefined (reading 'x')`、`f is not a function`）；其余（如数组越界写 `index 5 is out of range for an array of length 2`）由 nshs 定义 |
| `error.stack` 的格式 | 各引擎不同 | `"Name: message"` 后接每行 `    at 函数名 (文件名:行号:列号)`（文件名不含目录；模块顶层显示为 `<module>`），与 V8 一样在创建时填写 |
| `new Error(msg, { cause })`（ES2022） | 只有传了 `cause` 才有该属性 | `cause` 字段总在，未传时为 `undefined`；`console.log` 打印为 `Error: msg {` / `  [cause]: …` / `}`（同 node，未抛出的错误没有调用栈） |
| 调用栈溢出 | `RangeError: Maximum call stack size exceeded` | `RangeError: maximum call stack size exceeded`。解释执行时上限 100 000 层；JIT 编译的函数按线程剩余的机器栈（留出 128 KiB；`nshs` 命令的线程栈为 256 MiB，嵌入时取决于宿主线程）、存放引用变量的影子栈和记录帧的帧栈（各 65 536 个槽位）判断，原生代码与解释执行的函数交替递归时最多嵌套 10 000 次重入，所以同一个程序的最大递归深度在两种模式下不同。溢出时 `stack` 只保留最内层 64 个原生帧 |
| 模块顶层在声明前使用 `let` 变量 | 运行时 `ReferenceError`（TDZ） | 编译错误 |
| 函数在模块顶层的 `let` / `const` 声明执行之前读取它 | `ReferenceError`（TDZ） | 得到 `undefined`；值在编译期已知的 `const`（字符串除外）得到它的值（尚无 TDZ 检查） |

### 3.8 标准库中没有的部分

编译时报“没有这个成员 / 名字”：`Error.prepareStackTrace`、`Iterator.zip` / `zipKeyed`、`Math.sumPrecise`、`JSON.rawJSON` / `isRawJSON`、`Symbol.match` / `species` / `unscopables` 等的值、`RegExp#compile`、`structuredClone`。`Object.freeze` / `seal` / `preventExtensions` 记下对象的状态（`isFrozen` 等的结果与 JS 相同），但不阻止修改：严格模式下本应抛 `TypeError` 的写入照常生效。

### 3.8a 宿主模块（`path`、`url`、`crypto` 等）

行为以 LLRT（nsh 的 QuickJS 一侧所用的标准库）为准，与 Node 不同的约定也相同：`path.normalize` / `path.join` 去掉末尾的分隔符、空路径得到 `""`（Node 为 `"."`），`path.parse("/").dir` 为 `""`，`urlToHttpOptions` 的 `hash` 不带 `#`。

以下是 LLRT 自身的错误，nshs 不照搬，结果同 Node：

| 场景 | LLRT | nshs |
|------|------|------|
| `path.normalize("../a")`、`path.join("..", "a")` | `"a"`（丢掉开头的 `..`） | `"../a"` |
| `path.extname(".x.y")` | `""` | `".y"` |
| `path.basename("a.b.c", ".b")`（后缀不在末尾） | `"a"` | `"a.b.c"` |
| `url.format(new URL("mailto:a@b.c"))` | `"mailto://a@b.c"` | `"mailto:a@b.c"` |

## 4. 类型规则差异

### 4.1 比 TS 更严格 🔒

| 场景 | TS | nshs |
|------|----|---------|
| 类的兼容性 | 结构化：形状相同的两个类互相兼容，对象字面量可以赋给类类型 | 类之间是**名义**的：只有子类可以赋给父类。成员全为公有（且没有泛型方法）的类，其类型的位置可以写对象字面量（含展开、`Object.assign({}, x)`、`JSON.parse`）：与 JS 相同，它不是实例（`instanceof` 为假，打印为普通对象），缺少的方法调用时抛 `TypeError`；已有的对象变量、`any` 中的普通对象仍不能当作类类型 |
| Property types in structural assignments and `implements` | Allows subtypes | A typed property can stand for an `unknown` property. Reads and writes use the same object. Writing a value the original field cannot hold throws `TypeError` and leaves the field unchanged. Not all other property subtypes are accepted. |
| 对象赋给可选属性更多或更宽的接口 / 对象类型（`const o = { width: 1 }; open(o)`，`width?: number \| null`） | 结构化兼容 | 兼容，与 TS 相同（不给警告）：对象缺少的可选属性、以及类型只是可选属性类型一部分的属性（`number` 当 `number \| null \| undefined`，`"small"` 当 `"small" \| "big" \| undefined`），经接口在运行时按名字读写（对象的动态区，design.md 11.17；缺少时读到 `undefined`，写入放进动态区）。经接口给这类字段写入它的类型放不下的值（`"small"` 字段写 `"big"`）抛 `TypeError`（JS 照常写入）。数组元素仍走下文的 P2005 规则 |
| 函数类型的兼容性 | 参数双变/逆变、返回值协变，可以少写参数 | 可以少写参数（包装为接受全部参数的函数）；参数可以是期望参数的同表示超类型（`(e: Error & { code?: string }) => void` 当作 `(e: Error) => void`），返回值可以是同表示子类型，期望返回 `void` 时任意；期望参数为 `any` 时可以是任意类型（包装为在运行时检查实参的函数，不符抛 `TypeError`）；其余须完全相同 |
| 数组下标的类型 | 任意 `number` | 读取同 JS（非整数下标得到 `undefined`）；写入须为非负整数，否则抛 `RangeError`（见 3.3） |
| 递归函数 | 可以推断返回类型 | 同样推断（C5a 起，第一遍把递归调用当作 `never`，由其他 `return` 得出类型）；每个 `return` 都是递归调用时须写出返回类型 （tsc 对在自身返回表达式中引用自己的函数报 TS7023，nshs 照样推断；`const f = (…) => …` 在嵌套回调中调用自己同样适用） |
| 引用自身的类型别名 | 支持（对象类型、联合、数组等） | 对象类型的别名（`type Tree = { kids: Tree[] }`）按同名接口处理，结构兼容性不变；联合别名（`type Json = string \| … \| Json[] \| { [k: string]: Json }`、`type List = null \| { tail: List }`）是递归类型，错误信息中写作别名名字，上下文类型、收窄、泛型推断与 `JSON.parse<Json>` 均同 TS。别名本身是数组（`type A = A[]`、`type R<T> = readonly (T | R<T>)[]`）也支持。尚不支持：别名本身是函数或元组（`type F = (x: number) => F \| null`）、以不同类型参数引用自身的泛型别名（`type T<A> = A \| T<A[]>`，NSHS2023；以相同参数引用自身的 `type Tree<T> = T \| Tree<T>[]` 支持，按实例各是一个递归类型，写作 `Tree<number>`）；`type A = string \| A` 同 TS 报错。与其他类型合成新联合时展开成员（`Json \| undefined` 显示为成员列表） |
| 没有写入的空数组（`const a = [];` 之后没有 `push` 等） | 只在读取它的值时报错（`a.length` 可以） | 总是报错，需写出类型；推断返回类型时 `return []` 按其他 `return` 的类型定型（同 tsc 的 `never[]` 被吸收），只有 `return []` 时报错 |
| `unknown` 转为接口或对象类型（C7a 起；含 `U[]`、`U \| null`、元组等含有它们的类型，赋值、传参、`as` 都算） | 允许（用 `as`） | 编译错误：装箱的值没有固定布局，不复制就无法成为结构体。JSON 用 `JSON.parse<U>(s)` 或写在期望 `U` 的位置；类实例用 `instanceof` 收窄后使用 |
| 数字、布尔数组当作元素类型更多的数组（`number[]` 赋给 `any[]`、`unknown[]`、`(number \| string)[]`，含 `readonly` 的） | 允许，是同一个数组 | 相同，是同一个数组。但经它写入数组存不下的值（给 `number[]` 写字符串）抛 `TypeError`（JS 照常写入，原数组的类型从此不对） |
| 对象、字典当作（值类型更宽的）字典（赋给 `Record<string, V>`，`V` 含其属性的类型；含 `implements Record<string, V>` 的类、函数为值的字典） | 允许，是同一个对象 | 相同，是同一个对象：经字典写入、删除的属性在原对象上可见，反之亦然。经它写入原对象存不下的值（给字段为 `number` 的对象写字符串、给 `Record<string, string>` 写数字）抛 `TypeError`（JS 照常写入，原对象的类型从此不对） |
| `any`、`unknown` 中的数组转为数组类型（`a as any[]`、`const xs: number[] = json.list`） | 不检查，是同一个数组 | 是同一个数组；元素在转换时检查，不符抛 `TypeError`（转为 `any[]` / `unknown[]` 不检查）。 From then on the array is one of that type for everybody who has it: `const xs: any[] = []; const names = xs as string[]; xs.push(1)` is a `TypeError` (JavaScript stores the number, and `names` holds something that is no string). An array used as several types takes what all of them take; an empty one used both as an array of numbers and as one of strings or objects (a shared `const EMPTY: any[] = []`) stays empty |
| 把元组当作数组（赋给 `T[]`、传给数组参数，或调用 `push` / `sort` 等修改它的方法）、当作元素类型更宽的元组（`[string, number]` 当 `[string, unknown]`） | 允许（元组就是数组） | 相同：同一个数组，经任一方的修改另一方可见。写入的值在运行时按元组各位置的类型检查（见下条“数组的协变”），类型不符抛 `TypeError` |

### 4.2 比 TS 更宽松 🔓

| 场景 | TS | nshs |
|------|----|---------|
| 省略参数 | 只能省略 `x?: T` 参数 | 末尾任何可空类型（`T \| null`、`T \| undefined`）的参数都可以省略，省略时为 `undefined` |
| 字段初始化 | 开启 `strictPropertyInitialization` 时，类型为 `T \| null` 的字段也要初始化 | 可空类型的字段不要求初始化（默认 `undefined`） |
| 泛型函数体 | 按约束检查一次：对 `T` 的操作必须被约束允许 | **按每个实例的具体类型检查**：只要对实际类型合法即可；从未被调用的泛型函数中的错误不会报告 |

### 4.3 类型收窄的差异

收窄的总体规则与 TS 相近，以下情况不同：

- 闭包里会被赋值的变量（在所属函数中，或作为捕获变量在闭包中）照常收窄（同 TS）：其他闭包在检查之后把它改成了 `null` / `undefined` 时，按收窄后的类型继续，读到的就是那个值。未被重新赋值的外层 `const` / 不可变变量与模块变量的收窄结果会保留到闭包内部。
- 字段支持任意层属性路径收窄（`a.b.c`、`this.x.y`）；对前缀路径赋值会自动失效其子路径的收窄。
- 演变数组（`const a = [];` 之后 `a.push(x)`）：元素类型是整个块中所有写入的类型的公共类型，在写入之前的读取也是这个类型（TS 在每一处取此前写入的类型）；只识别同一块（含嵌套的块）中对该变量的 `push`、`unshift`、`a[i] = x` 与整体赋值，闭包中的写入不算。没有类型也没有初值的 `let x;` 同理：类型是同一块中所有赋给它的值的公共类型，赋值之前读到 `undefined`（同 TS）。
- 进入循环时，循环中被赋值的路径一律视为未收窄（TS 用更精确的控制流分析）。
- 循环体内有 `break` 时，不应用“循环条件为假”的收窄。
- 识别与 `null` / `undefined` 的比较（`===` / `!==` / `==` / `!=`）、`typeof x === "..."`、`instanceof`、`"prop" in x`、自定义类型谓词（`x is T` / `this is T`）、断言函数（`asserts x is T` / `asserts cond`）、可辨识联合的判别字段（`x.kind === "a"`、`switch (x.kind)`）、真值判断及其 `!`、`&&`、`||` 组合。`switch (x)` 对 `string` / `number` 的 `x` 同样收窄为各 `case` 的字面量；判别式是调用（`switch (phase())`）且各 `case` 覆盖了它的字面量联合时，`switch` 之后不可达（同 tsc）。别名条件（同 tsc 4.4）：`const ok = node && node.type === "li"; if (ok) ...` 中测试 `ok` 即应用其初值的收窄，只作用于 `const` 局部变量与函数中从未赋值的参数，最多 5 层。复合赋值（`x += 1`）读取 `x` 收窄后的类型（`let x: number | null` 在 `x != null` 之后）。
- `Array.isArray(x)` 是前导库的泛型类型谓词 `x is (unknown extends T ? T : Extract<T, readonly unknown[]>)`：`x` 的类型中没有数组成员时，为真的分支里 `x` 为 `never`（TS 为 `any[]`）；`unknown` / `object` / `any` 收窄为 `any[]`（同 TS）。类型谓词判定整个类型都满足时，为假的分支为 `never`。`instanceof` 同理（泛型实例中原始类型的值 `instanceof C` 为 `false`，而非报错，同 tsc 对类型参数的处理）。`for...of` 遍历 `never` 不执行循环体。
- `for (const k in d)` 遍历字典变量 `d` 时，循环体中的 `d[k]` 为值类型 `V`（同 tsc）。
- `for (const k in o)` 遍历字段静态已知的对象变量（循环体中没有 `break` / `continue`）时，循环体按字段逐个展开，`k` 为字段名的字面量类型，`o[k]` 是字段访问（tsc 中 `k` 为 `Extract<keyof O, string>`，`o[k]` 为 `O[Extract<keyof O, string>]`）。
- A generic parameter such as `entries: [string, V][]` gives array literals their tuple shape, including in `groups.map(g => [g.id, g.label])` and `groups.flatMap(g => g.visible ? [[g.id, g.label]] : [])`. As in TypeScript, only the second position gives `V`, and a declared union of literal types there stays a union.
- 箭头函数的期望类型是含多个函数类型的联合（如 JSX 子元素 `Element | ((value: () => T) => Element)`，`Element` 中有 `() => Element`）时，同 tsc，只保留参数个数不少于箭头函数必需参数个数的签名，剩一个时按它给参数定型。
- 剩余参数推断为元组时，实参 `[]` 推断为 `never[]`（同 tsc）。
- 推断类型谓词（同 TS 5.5）：没有返回类型注解、体为单个表达式（或单个 `return`）的箭头函数，若为真的分支把参数收窄为 `T`、为假的分支恰好收窄为其余部分，则它是 `x is T` 谓词（`xs.filter((x) => x !== null)`、`find((n) => n.kind === "a")`）；`find` / `findLast` 有谓词重载，返回 `S | undefined`。
- `a ?? { ... }` 没有期望类型且对象字面量不符合 `a` 的类型时，结果为两者的联合（同 tsc）。
- 期望类型为 `() => void` 的箭头函数（没有返回类型注解）可以返回值（同 tsc 的上下文 `void`）。
- 条件表达式两个分支都是函数、一个可转换为另一个时，结果为后者（同 tsc 的子类型约简）。
- 对象类型联合上调用各成员共有的函数属性（`(c ? a : b).onPress()`）按属性读取再调用。
- 泛型接口方法的可选参数可省略（`m(x, y?)` 只传 `x`）。
- `typeof a.b.c`（类型查询中的属性路径）同 tsc。
- 继承类的接口（`interface Buffer extends Uint8Array`）的值可当作该类或其父类使用（含联合中的该类），转换时在运行时检查值是该类的实例（TS 按结构不检查）。
- 实参展开（`f(...x)`）可展开数组以外的可迭代对象（`...bytes`、`...set`），按其元素传给剩余参数（同 JS）。
- 与其他成员混合的索引签名（`{ input?: R; [key: string]: R | undefined }`、接口、`Record<string, V> & { size: number }`）：声明的属性照常按布局读写，其余属性按名字在运行时读写（`NSHS-P2003`），值按索引签名的类型检查；映射类型、展开、剩余解构、`JSON.parse<T>` 都保留它们。转换为 `Record<string, V>` 时复制（同其他对象）。
- `x.constructor` is the class itself, as in JavaScript: it can be compared, be a key of a `Map`, and be called with `new`. It is an object with only `name` and `prototype` instead for a class that nothing uses as a value (which nothing can tell from the class, unless it reads static members or calls it: the program's classes are values once it does that with the constructor of an `any`). A class declared in a function is the same class in each run of that when it uses none of its variables, where JavaScript makes another one each time. Of one that does use them, `C.prototype.constructor` is not `C` (`new C().constructor` is).
- `C.prototype`、`Object.getPrototypeOf(x)`：每个类一个对象，可以互相比较（`Object.getPrototypeOf(x) === C.prototype`）。`C.prototype.m` 可以当作值，经 `call` / `apply` / `bind` 使用；用在类上时在编译期绑定到 `C` 的 `m`（不查子类的覆盖），`x` 须是 `C` 的实例。
- `Object.assign` 修改并返回目标本身，至多四个来源；目标类型未声明的属性放入对象的动态区。
- `Error(...)`、`TypeError(...)` 等、`Array(n)`、`RegExp(...)` 不带 `new` 与带 `new` 相同，`Date()` 得到字符串。`catch (e: any)` / `catch (e: unknown)` 的注解照用。
- `Object.prototype` 有 `hasOwnProperty`、`propertyIsEnumerable`、`isPrototypeOf`、`valueOf` 与 `toString`，可以当作值，经 `call` / `apply` 使用；`hasOwnProperty` 判断自有可枚举属性（声明的字段与动态区），`toString` 得到 `[object Array]` 等，按自定义的 `Symbol.toStringTag` 得到 `[object Tag]`（同 JS）。`Object.getPrototypeOf(Derived)` 不是 `Base`，`Derived.prototype instanceof Base` 为 `false`。
- 导入失败（找不到模块或导出）只报一次，导入的名字作为错误类型，之后的使用（含作为类型、`new`、回调参数与解构）不再报错（同 tsc 把它们当 `any`）。
- 对象类型联合的剩余解构（`const { tag, ...rest } = el`）与 `for...in`（含前导库的 `Object.keys` / `values` / `entries`）按值实际属于的成员进行：有判别字段时按它（`el.tag === "path"`），否则在运行时检查值属于哪个成员的对象类型（属性多的成员先查，`{ a; b }` 不会被当作 `{ a }`）。结果是各成员剩余部分的联合（同 tsc）。JS 复制对象实际的自有属性，nshs 只取所选成员声明的属性（与单个对象类型的剩余解构相同）。`O[keyof O]` 在 `O` 为对象类型联合时是所有成员全部属性类型的联合（tsc 的 `keyof` 只取共有键；`Object.values` / `entries` 的结果与 tsc 的 `{ [k: string]: T }` 重载推断出的相同）。
- 元组实参对应数组形参（`readonly T[]`、`Array<T>`）时，`T` 推断为元素类型的联合（同 tsc：`each(["a", "b"] as const)` 中 `T` 为 `"a" | "b"`）。元素表示相同的数组或元组的联合（`["a", "b"] | ["c", "d"]`）可调用不修改数组的方法，按元素联合的只读数组处理（同 tsc）。
- 函数参数逆变（同 tsc）：参数为对象类型的函数可用作参数类型属性更多的函数（`(e: { size: number }) => void` 用作 `(e: ScrollEvent) => void`，也包括可能为 `undefined` 的函数），是同一个函数；需要按开放接口读属性时（如嵌套对象属性类型不完全相同）给出 P2005 性能警告。参数类型的表示不同（`(a: string | number) => void` 用作 `(a: string) => void`）时仍报错。
- 期望类型是含元组成员的联合时（`[number, number] | undefined`、可辨识联合中某成员的属性），数组字面量按该元组构造；有多个同长度的元组成员时（`["stock", "In stock"] | ["sale", "On sale"]`）取第一个能匹配的（同 tsc）。元素表示相同、按数组存储的元组的联合可以下标读取，已知下标处的类型为各成员该位置元素的联合（同 tsc）。
- 缺少可选属性的对象组成的数组可用作对象类型的数组（`{ value: string }[]` 当 `readonly { value: string; count?: number }[]`，数组字面量或变量），缺的属性按名字读取为 `undefined`，给出 P2005 性能警告（与单个对象相同）。同理：`object` 可当作属性全部可选的对象类型（`() => object` 当 `() => InputStyle`，TS 允许），所有属性按名字读取；对象类型的联合或元组可当作对象类型联合的数组（`[{ translateX: v }, { rotate: v }]` 当 `TransformStep[]`），每个成员按它唯一适合的那个对象类型读取；`false | { borderWidth: 3 }` 当 `StyleProp<ViewStyle>`。
- 条件表达式有期望类型、两个分支分别可转换为它而它们的联合不行时（`c ? 0 : tip` 当 `number | { topLeft?: number; … }`），各分支分别转换（同 tsc 按上下文类型检查各分支）。`let d: number | { topLeft?: number } = tip` 之后 `d` 收窄为联合中的对象类型（同 tsc 收窄到声明的成员），而非 `tip` 自己的类型。
- 没有类型注解的 `const a = []`（演变数组）若被当作某个它转换不了的数组类型使用（传给 `D[]` 参数），元素类型取那个类型，推入的对象字面量按它创建（TS 按结构检查数组类型）。
- `T | Promise<T>` 形参对 `Promise<X>` 实参推断 `T = X`（同 tsc，如 `resource(src, async () => ...)`）。`Promise.resolve(p)` 对 promise 实参返回它本身（同 JS）；实参类型为 `unknown` / `any` 时跟随其中的 promise（新的 promise，见 3.4c）。
- 递归联合别名在自身定义中与其他类型组成的联合（`type M = … | { submenu?: (M | null)[] }` 中的 `M | null`）作期望类型与转换目标时展开为成员，嵌套的对象字面量照常按成员检查。
- `number | string` 之间的 `<` / `>` / `<=` / `>=`（`a[key] < b[key]`，`key: keyof Person`，TS 允许可比较的类型）在运行时按 JS 规则比较：都是字符串时按码元，否则按数值。
- 带 getter 的对象字面量（`{ get value() { ... } }`）作泛型实参时，按 getter 的返回类型推断类型参数（同 tsc）。
- 数组类型的联合（`RecursiveArray<T> | T[]`）可以展开、`for...of` 遍历，元素类型为各元素类型的联合（同 tsc）；要求元素表示相同（引用、或联合中装箱的值），不复制。`number[] | string[]` 这类元素表示不同的联合不能直接遍历或展开（tsc 允许），需先转换。
- 条件表达式一个分支为空数组字面量时（`wide ? xs.map(f) : []`），空数组取另一分支的数组类型（同 tsc 的 `never[]` 合并）。
- 期望类型为 `unknown` / `any` 时（含嵌在这样的数组、对象字面量中，如 `expect(x).toEqual({ files: [] })`），空数组字面量为 `unknown[]`（tsc 为 `never[]`）。
- 数组字面量（含其中展开的数组）的期望类型是只有一个数组成员的联合时（`style={[a, ...(Array.isArray(s) ? s : [s])]}`，`StyleProp` 为 `T | RecursiveArray<T> | ...`），按该数组成员检查。

- `Iterable<T>`：前导库接口 `{ [Symbol.iterator](): Generator<T> }`（TS 返回 `Iterator<T>`）；数组、字符串、元组、`Map` / `Set`、生成器与带 `[Symbol.iterator]` 的类都满足它（作泛型约束、`extends` 与 `infer`）。既可作泛型约束（`<I extends Iterable<T>>`，按实际类型单态化，零开销），也可作普通类型（参数、字段、返回值、函数类型、数组元素；经接口动态分派，`for...of` 走生成器）。字符串与数组是接口值：按前导库给它们原型的方法（`X.prototype.m = ...`，含 `[Symbol.iterator]`）结构匹配接口，转换不分配；接口值为字符串时 `typeof` 为 `"string"`、`===` 比较内容，同 JS。`length` 可经接口读写（如 `{ length: number }`）；每种数组类型各有一张接口表（`Dog[]` 与 `Cat[]` 可用作同一接口，各用各的 `join`；`readonly T[]` 与 `T[]` 共用）。与 TS 不同：`number` / `boolean` 不是接口值；编译器直接实现的数组方法（如 `push`）不参与匹配。条件类型中数组按元素判断（`number[] extends readonly unknown[]` 为真）。
- `ReadonlyArray<T>` 是 `readonly T[]` 的别名（TS 中是接口），类型 `Array<T>` 即 `T[]`（同名的用户类型优先）；不加成员、只继承 `Array<T>` 的接口（`interface ArrayElement extends Array<Element> {}`，递归数组类型的写法）即 `T[]` 的别名。`any[K]` 为 `any`（同 tsc）。泛型调用中由实参推断为 `null` / `undefined` 或字面量的类型参数，在期望类型更宽时取期望类型（`Promise.resolve(null)` 用于 `Promise<T | null>`；TS 推断为 `Promise<null>`，再靠协变赋值，结果相同）。`readonly T[]` 是独立的类型（运行时与数组相同）：下标写入、`length` 赋值与会修改数组的方法（`push` / `pop` / `shift` / `unshift` / `splice` / `sort` / `reverse` / `fill` / `copyWithin`）报错，`T[]` 可赋给它，反之不行（同 TS）。**数组的协变**：同 TS，`Dog[]` 可赋给 `Animal[]`（元素为同表示的超类型：基类、接口/对象类型、联合、`unknown` / `object`），是同一个数组。TS 在此不严密（之后可经 `Animal[]` 放进一只 `Cat`，再按 `Dog` 读出）；nshs 的数组记得自己的真实类型，经别的类型写入（下标赋值、`push`、`splice`、`unshift`、`fill` 等）时检查值是否属于真实元素类型（元组逐位置），不属于则抛 `TypeError`（如 ``cannot store a `Cat` in a `Dog[]` (used as `Animal[]`)``），TS 中则静默写入。字符串字面量数组同样可当作更宽的字符串数组（`"tabular-nums"[]` 当作 `("tabular-nums" | "small-caps")[]` 或 `string[]`），经宽类型写入不在字面量内的字符串时抛 `TypeError`（``cannot store "x" in a `"tabular-nums"[]` (used as `string[]`)``）。只有元素类型可能有更窄的真实类型（基类、接口/对象类型、联合、`unknown` / `object`、字符串）的写入处才检查，真实类型相同或是普通数组时只多一次整数比较（JIT 内联）；数值、布尔、叶子类数组的写入不检查。表示不同的元素（`number[]` 当 `(string | number)[]`：联合中的数值装箱）仍报错；`string[]` 当 `(string | number)[]` 可以（字符串在联合中按原样存放）。泛型调用中回调返回的类型参数在推断时参考期望类型：`const xs: Animal[] = dogs.map((d) => d)` 推断 `U` 为 `Animal`（TS 推断为 `Dog`，再靠数组协变赋值），结果相同。前导库数组方法中不修改数组的都收 `readonly T[]`，回调的第三个参数为 `readonly T[]`（TS 对可变数组为 `T[]`）。`ReadonlyMap<K, V>` / `ReadonlySet<T>` 是前导库接口，`Map` / `Set` 按结构满足；迭代方法返回 `Generator`（TS 为 `MapIterator` 等），`forEach` 回调的第三个参数是 `Map` / `Set`（TS 为 `ReadonlyMap` / `ReadonlySet`：接口方法须与类的方法签名一致）。接口值可以 `for...of`、展开与 `Array.from`（经 `[Symbol.iterator]()` 或 `next()`）。`Set` 补上 `entries()`。`any[]` 与 `unknown[]` 互相可用（同一个数组）。联合中引用类型的值按原样存放（数值、布尔装箱），因此对象数组也可当作含 `false` / `null` 等成员的联合的数组（`MenuItem[]` 当 `readonly (MenuItem | false | null)[]`）；同 TS 的数组协变，经宽类型写入不属于真实元素类型的值抛 `TypeError`。
- `Iterator<T, TReturn, TNext>` / `IterableIterator` / `AsyncIterator` / `AsyncIterableIterator` / `AsyncIterable<T>` 是前导库接口；`TReturn` / `TNext` 的缺省值与 `Generator` 相同（`void` / `undefined`，TS 为 `any`），内建类型的 `[Symbol.iterator]()` / `[Symbol.asyncIterator]()` 返回 `Generator` / `AsyncGenerator`（TS 为 `Iterator` 等）；自己写的 `[Symbol.iterator](): Iterator<T>`（`{ next() }` 对象）可用于 `for...of`、展开与解构，提前退出时调用 `return`（同 JS）。`AsyncIterable<T>` 与 `Iterable<T>` 一样按迭代协议匹配（作约束、`extends` 与 `infer`）。数组的 `keys()` / `values()` / `entries()` 返回 `Generator`（TS 为 `ArrayIterator`）。类方法的参数可以比所实现接口的方法少（与 TS 相同，如 `next(): IteratorResult<T>` 实现 `Iterator<T>`）。
- `object` 类型（非原始值：对象、数组、函数，不含 `null` / `undefined`、`bigint`、`symbol`）：表示与 `unknown` 相同，读成员前须先收窄（`instanceof` 等）；`Array.isArray(x: object)` 把 `x` 收窄为 `any[]`（同 TS）。作约束 `T extends object` 与条件类型 `T extends object ? … : …` 同 TS。`NoInfer<T>` 同 TS。
- `Array.from` / `of` / `isArray` 写在前导库中：`from(src, f?)` 接受任意可迭代值或类数组 `{ length: n }`（后者传给 `f` 的值为 `undefined`）；结果的元素类型由 `f` 或源的元素类型决定（类数组且无 `f` 时为 `undefined[]`，TS 为 `unknown[]`）。

### 4.4 TS 中没有的扩展 ➕

- `JSON.parse<T>(s)`：按类型 `T` 直接解析成结构体（数值、布尔、字符串、字符串字面量类型（`"a" | "b"`，不在其中抛 `TypeError`）、数组、无方法的对象类型与接口、它们的联合（含 `null` / `undefined`）、`unknown`（只能经 `reflect` 读取），可以递归）；类型不符抛 `TypeError: JSON.parse: expected ..., got ... at $.path`，缺少的属性为 `undefined`（同 JS），未知属性忽略。不写类型参数时由期望类型推断（`const u: U = JSON.parse(s)`），推断不出时 `T` 为 `unknown`。也支持 `Record<string, T>`（按出现顺序逐键）与一般联合（按 JSON 值的种类取第一个同类成员：数值、布尔、字符串、数组、对象；两个对象成员时取前者，不按属性挑选）。其他目标类型（带方法的接口、函数等）调用时抛 `TypeError`（消息为 ``JSON.parse: cannot parse into `T`: …``，与 Go 的 `json.Unmarshal` 一样在运行时报告，原先是编译错误）：`JSON.parse<T>` 是前导库中的普通函数，经通用的类型反射原语取得 `T` 的运行时描述，解析由运行时库完成，编译器不认识它。
- 值层面的映射表达式 `{ [P in keyof x]: e }`（可带 `as` 子句，如 `{ [K in keyof o as Exclude<K, "id">]: o[K] }`）：结果类型即对应的映射类型——`x` 为对象时得对象，为元组时得元组（`P` 是下标），为数组时得数组；`x` 须为变量，数组不能带 `as`。用于不经 `as` 写出元组精确的函数（如 `Promise.all`）。TypeScript 没有这种语法（`tsc` 报语法错误）。
- 每个模块自动包含 prelude 中的 `Error`、`TypeError`、`RangeError`、`SyntaxError`、`ReferenceError`、`EvalError`、`URIError`（可以用同名声明遮蔽，见 3.5）。

## 5. 工具与环境

- 不使用 tsc 与 Node.js；类型检查、诊断由 nshs 自己完成，错误码为 `NSHSxxxx`（不是 tsc 的 `TSxxxx`）。
- 没有命令行，也不读 `tsconfig.json`：路径映射、JSX 导入源、`skipLibCheck` 等由宿主经 `Vm::set_project`（`Project`）给出，其余按 `--strict` 处理。`skip_lib_check` 只作用于 `Vm::check`（不报告声明文件里的错误），`Vm::load` 仍报告并拒绝运行。相对导入的 `.json` 文件即模块（同 `resolveJsonModule`）。
- 有 `console`（`log` / `info` / `debug` 写标准输出，`error` / `warn` 写标准错误，可由宿主重定向），有 `setTimeout` / `setInterval` / `clearTimeout` / `clearInterval` 与 `globalThis`（C6a 起），没有其他宿主全局 API；宿主通过 Rust 注册函数提供能力（测试另提供 `print(s: string)`）。
- `any` 与对象的动态区走动态路径（design.md 11.17），每处给出 `NSHS-P2xxx` 警告；反射用 `reflect` 模块。字典操作有 `NSHS-P1xxx` 信息（`Severity::Info`）；TS 没有这类警告。可用注释 `// @nshs-allow CODE`（下一行）或 `// @nshs-allow-file CODE`（整个文件）放行。
- 标准库（内置核心模块 + 可选 `std-*` feature crate）采用强类型接口与显式方法重载（没有 `any`）：例如 `crypto` 的 `Hash.digest()` / `Hmac.digest()` / `Sign.sign()` / `ECDH.*` 已通过类方法重载区分无编码（`Buffer`）与带编码（`string`）返回，`generateKeyPairSync`/`generateKeyPair` 固定返回 `{ publicKey: KeyObject; privateKey: KeyObject }`（导出 PEM 使用 `generateKeyPairPemSync` 或 `KeyObject.exportPem`/`exportDer`），`Cipheriv`/`Decipheriv` 的 `update`/`final` 固定返回 `Buffer`；`dns/promises` 的 `lookup` 固定返回 `Promise<LookupAddress>`（查询全部地址用 `lookupAll`），`resolveMx`/`Srv`/`Soa`/`Caa` 返回具名记录接口；`http` 的 `ServerResponse.writeHead` 通过方法重载支持 `(status, headers?)` 与 `(status, statusMessage, headers?)`；`stream/web` 的 `UnderlyingSink` 用 `write`/`writeAsync` 区分同步与异步回调（联合不允许包含 `void`）。

## 6. 编译到 JavaScript（`Vm::compile_js`）

类型检查与原生相同，运行时语义则是 JS 引擎的语义：输出是擦除类型后的源码。下面这些在原生上由 nshs 保证，在 JS 输出中没有：

| 原生 | JS 输出 |
|------|---------|
| `any` 转成具体类型、`as` 向下转换、开放接口的属性读取在运行时检查，不符抛 `TypeError` | 不检查，值原样通过 |
| `JSON.parse<T>` 按 `T` 校验 | 不校验 |
| 经更宽的数组类型写入不符的元素时抛错 | 不检查 |
| 数组下标越界抛 `RangeError`；数组没有空洞 | 读到 `undefined`；可以有空洞 |
| `obj.method` 作为值读取时绑定 `this` | 不绑定（与 JS 相同） |
| 字典的 `in` 只看自己的键 | 也看 `Object.prototype` 的成员 |
| 错误消息、栈与 `console.log` 的格式由 nshs 决定 | 引擎自己的文字 |

不能表达的写法在编译时报错并指出位置。JSX 默认原样保留，给框架的编译器处理。
