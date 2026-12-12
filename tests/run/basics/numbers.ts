// Number semantics: formatting, integer wrapping, conversions.
print(`${0.1 + 0.2}`);
print(`${1 / 0} ${-1 / 0} ${0 / 0}`);
print(`${1e21} ${123456789012} ${-0}`);
print(`${2 ** 10} ${7 % 3} ${-7 % 3} ${7.5 % 2}`);

let big: i32 = 2147483647;
big += 1;
print("i32 wraps: " + big);

const q: i32 = -7;
print(`i32 division truncates: ${q / 2} ${q % 2}`);

let byte: u8 = 250;
byte += 10;
print("u8 wraps: " + byte);

print(`f64 -> i32: ${i32(3.99)} ${i32(-3.99)} ${i32(4294967297)} ${i32(NaN)}`);
print(`i64 -> i32: ${i32(i64(4294967296) + 5)}`);
print(`f32: ${f32(0.1)} ${f64(f32(0.1))}`);
print(`bitwise on number: ${5 | 2} ${-1 >>> 0} ${1 << 31} ${~5}`);
print(`bitwise on i64: ${i64(1) << 40}`);
print(`Number(): ${Number("  42 ")} ${Number("0x10")} ${Number("12px")} ${+"3.5"}`);
print(`String(): ${String(true)} ${String(i64(-9007199254740993))}`);
