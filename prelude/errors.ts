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

class RangeError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "RangeError";
  }
}
