// Writing beyond the end appends, filling the gap with `undefined` (as
// holes read in JavaScript); a negative or non-integer index is a
// RangeError (it would be a plain property in JavaScript).
const a = [1, 2, 3];
print("a[1.0] = " + a[1.0]);
a[3] = 4;
print("appended, length " + a.length);
a[5] = 1;
print("length " + a.length + ", a[4] = " + a[4]);
a[-1] = 1;
print("not reached");
