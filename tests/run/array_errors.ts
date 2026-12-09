// Array runtime errors: a number index must be an integer, and writing
// beyond the end (other than appending) is a RangeError.
const a = [1, 2, 3];
print("a[1.0] = " + a[1.0]);
a[3] = 4;
print("appended, length " + a.length);
a[5] = 1;
print("not reached");
