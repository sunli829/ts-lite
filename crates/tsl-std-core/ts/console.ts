import * as _core from "host:tsl_std_core";
import { format, inspect } from "node:util";

export interface ConsoleOutputStream {
  write(chunk: string): boolean;
}

export class Console {
  _stdout: ConsoleOutputStream | null;
  _stderr: ConsoleOutputStream | null;
  _timers: Map<string, number> = new Map<string, number>();
  _counts: Map<string, number> = new Map<string, number>();

  constructor(stdout?: ConsoleOutputStream, stderr?: ConsoleOutputStream) {
    this._stdout = stdout !== undefined ? stdout : null;
    this._stderr = stderr !== undefined ? stderr : this._stdout;
  }

  _writeOut(line: string): void {
    const s = line + "\n";
    if (this._stdout !== null) {
      this._stdout.write(s);
    } else {
      _core.writeStdout(s);
    }
  }

  _writeErr(line: string): void {
    const s = line + "\n";
    if (this._stderr !== null) {
      this._stderr.write(s);
    } else {
      _core.writeStderr(s);
    }
  }

  log(first?: any, ...rest: any[]): void {
    if (first === undefined && rest.length === 0) {
      this._writeOut("");
      return;
    }
    this._writeOut(format(first, ...rest));
  }

  info(first?: any, ...rest: any[]): void {
    this.log(first, ...rest);
  }

  debug(first?: any, ...rest: any[]): void {
    this.log(first, ...rest);
  }

  warn(first?: any, ...rest: any[]): void {
    if (first === undefined && rest.length === 0) {
      this._writeErr("");
      return;
    }
    this._writeErr(format(first, ...rest));
  }

  error(first?: any, ...rest: any[]): void {
    this.warn(first, ...rest);
  }

  dir(obj: any): void {
    this._writeOut(inspect(obj));
  }

  assert(value: boolean, message?: string): void {
    if (!value) {
      this._writeErr(
        message !== undefined ? `Assertion failed: ${message}` : "Assertion failed"
      );
    }
  }

  time(label?: string): void {
    const key = label !== undefined ? label : "default";
    this._timers.set(key, Date.now());
  }

  timeEnd(label?: string): void {
    const key = label !== undefined ? label : "default";
    const start = this._timers.get(key);
    if (start !== undefined) {
      this._timers.delete(key);
      const elapsed = Date.now() - start;
      this._writeOut(`${key}: ${elapsed}ms`);
    }
  }

  count(label?: string): void {
    const key = label !== undefined ? label : "default";
    const cur = this._counts.get(key);
    const next = cur !== undefined ? cur + 1 : 1;
    this._counts.set(key, next);
    this._writeOut(`${key}: ${next}`);
  }

  countReset(label?: string): void {
    const key = label !== undefined ? label : "default";
    this._counts.delete(key);
  }
}

const defaultConsole = new Console();

export function log(first?: any, ...rest: any[]): void {
  defaultConsole.log(first, ...rest);
}
export function info(first?: any, ...rest: any[]): void {
  defaultConsole.info(first, ...rest);
}
export function debug(first?: any, ...rest: any[]): void {
  defaultConsole.debug(first, ...rest);
}
export function warn(first?: any, ...rest: any[]): void {
  defaultConsole.warn(first, ...rest);
}
export function error(first?: any, ...rest: any[]): void {
  defaultConsole.error(first, ...rest);
}
export function dir(obj: any): void {
  defaultConsole.dir(obj);
}
export function assert(value: boolean, message?: string): void {
  defaultConsole.assert(value, message);
}
export function time(label?: string): void {
  defaultConsole.time(label);
}
export function timeEnd(label?: string): void {
  defaultConsole.timeEnd(label);
}
export function count(label?: string): void {
  defaultConsole.count(label);
}
export function countReset(label?: string): void {
  defaultConsole.countReset(label);
}

class ConsoleModule {
  Console = Console;
  log(first?: any, ...rest: any[]): void {
    log(first, ...rest);
  }
  info(first?: any, ...rest: any[]): void {
    info(first, ...rest);
  }
  debug(first?: any, ...rest: any[]): void {
    debug(first, ...rest);
  }
  warn(first?: any, ...rest: any[]): void {
    warn(first, ...rest);
  }
  error(first?: any, ...rest: any[]): void {
    error(first, ...rest);
  }
  dir(obj: any): void {
    dir(obj);
  }
  assert(value: boolean, message?: string): void {
    assert(value, message);
  }
  time(label?: string): void {
    time(label);
  }
  timeEnd(label?: string): void {
    timeEnd(label);
  }
  count(label?: string): void {
    count(label);
  }
  countReset(label?: string): void {
    countReset(label);
  }
}

export default new ConsoleModule();
