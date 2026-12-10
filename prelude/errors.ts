// Built-in error classes (design doc 8.1). This file is compiled together
// with every module. The VM creates `RangeError` / `TypeError` objects for
// runtime errors and fills in `stack` when an error is thrown.

class Error {
  name: string = "Error";
  message: string;
  stack: string = "";
  constructor(message?: string) {
    this.message = message ?? "";
  }
}

class TypeError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "TypeError";
  }
}

/** The result of `Generator.next()`. */
interface IteratorResult<T> {
  value: T;
  done: boolean;
}

/**
 * A running generator function (design doc, M7.9): `step` runs it to the
 * next `yield` (storing the value) and returns false when it has finished.
 */
class Generator<T> {
  value!: T;
  done: boolean = false;
  constructor(private step: (g: Generator<T>) => boolean) {}
  /** Runs to the next value; false once finished. */
  advance(): boolean {
    if (this.done) {
      return false;
    }
    if (this.step(this)) {
      return true;
    }
    this.done = true;
    return false;
  }
  next(): IteratorResult<T> {
    const more = this.advance();
    return { value: this.value, done: !more };
  }
}

class RangeError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "RangeError";
  }
}
