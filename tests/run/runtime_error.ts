// Integer division by zero is a RangeError with a call stack.
function divide(a: i32, b: i32): i32 {
  return a / b;
}

function compute(): i32 {
  return divide(10, 0);
}

print("before");
print("result " + compute());
print("not reached");
