// Built-in error classes (design doc 8.1). The VM creates `RangeError` /
// `TypeError` objects for runtime errors and fills in `stack` when an error is
// thrown.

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

class AggregateError extends Error {
  errors: Error[];
  constructor(errors: Error[], message?: string) {
    super(message);
    this.name = "AggregateError";
    this.errors = errors;
  }
}

class RangeError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "RangeError";
  }
}

class SyntaxError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "SyntaxError";
  }
}

class ReferenceError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "ReferenceError";
  }
}

class EvalError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "EvalError";
  }
}

class URIError extends Error {
  constructor(message?: string) {
    super(message);
    this.name = "URIError";
  }
}
