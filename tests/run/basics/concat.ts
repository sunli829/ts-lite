// Numbers and booleans formatted inside string concatenation.

const i: i32 = -2147483648;
const j: i32 = 2147483647;
const k: i64 = i64(-9007199254740993);
const u: u8 = u8(255);
const f: f32 = f32(1.5);
const b = true;
print("i32: " + i + " " + j + " " + i32(0) + " " + i32(-7));
print("i64: " + k + " " + i64(0));
print("u8: " + u);
print("f32: " + f + " " + f32(0.1) + " " + f32(-0.0));
print("bool: " + b + " " + !b);
const nums: number[] = [0, -0, 1, -1, 0.5, 1e21, 123456789012345680000, 9007199254740992, 1 / 3, NaN, 1 / 0, -1 / 0, 1e-7, 2.5e-5];
for (const n of nums) {
  print("" + n + "|" + `${n}`);
}

// Compound assignment and templates.
let s = "x";
s += 1;
s += 2.5;
s += false;
print(s);
const t = `${i}/${k}/${f}/${b}/${u}`;
print(t);

// More operands than one concatenation formats itself.
const a: i32 = 1;
print("" + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + "!");

// Numbers and strings mixed in a loop.
let line = "";
for (let n: i32 = 0; n < 5; n++) {
  line = line + n + ",";
}
print(line);
