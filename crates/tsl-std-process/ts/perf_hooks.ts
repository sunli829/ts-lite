import * as _proc from "host:tsl_std_process";

export class PerformanceEntry {
  name: string;
  entryType: string;
  startTime: number;
  duration: number;

  constructor(
    name: string,
    entryType: string,
    startTime: number,
    duration: number
  ) {
    this.name = name;
    this.entryType = entryType;
    this.startTime = startTime;
    this.duration = duration;
  }
}

export class Performance {
  readonly timeOrigin: number = _proc.timeOrigin();
  _entries: PerformanceEntry[] = [];

  now(): number {
    return _proc.perfNow();
  }

  mark(name: string): PerformanceEntry {
    const entry = new PerformanceEntry(name, "mark", this.now(), 0);
    this._entries.push(entry);
    return entry;
  }

  measure(name: string, startMark?: string, endMark?: string): PerformanceEntry {
    let start = 0;
    let end = this.now();
    if (startMark !== undefined) {
      let found = false;
      for (let i = this._entries.length - 1; i >= 0; i--) {
        if (this._entries[i].entryType === "mark" && this._entries[i].name === startMark) {
          start = this._entries[i].startTime;
          found = true;
          break;
        }
      }
      if (!found) {
        throw new Error(`The "${startMark}" performance mark has not been set`);
      }
    }
    if (endMark !== undefined) {
      let found = false;
      for (let i = this._entries.length - 1; i >= 0; i--) {
        if (this._entries[i].entryType === "mark" && this._entries[i].name === endMark) {
          end = this._entries[i].startTime;
          found = true;
          break;
        }
      }
      if (!found) {
        throw new Error(`The "${endMark}" performance mark has not been set`);
      }
    }
    const entry = new PerformanceEntry(name, "measure", start, end - start);
    this._entries.push(entry);
    return entry;
  }

  getEntries(): PerformanceEntry[] {
    const out: PerformanceEntry[] = [];
    for (let i = 0; i < this._entries.length; i++) {
      out.push(this._entries[i]);
    }
    return out;
  }

  getEntriesByName(name: string, type?: string): PerformanceEntry[] {
    const out: PerformanceEntry[] = [];
    for (let i = 0; i < this._entries.length; i++) {
      const e = this._entries[i];
      if (e.name === name && (type === undefined || e.entryType === type)) {
        out.push(e);
      }
    }
    return out;
  }

  getEntriesByType(type: string): PerformanceEntry[] {
    const out: PerformanceEntry[] = [];
    for (let i = 0; i < this._entries.length; i++) {
      if (this._entries[i].entryType === type) {
        out.push(this._entries[i]);
      }
    }
    return out;
  }

  clearMarks(name?: string): void {
    this._entries = this._entries.filter(
      (e: PerformanceEntry) =>
        !(e.entryType === "mark" && (name === undefined || e.name === name))
    );
  }

  clearMeasures(name?: string): void {
    this._entries = this._entries.filter(
      (e: PerformanceEntry) =>
        !(e.entryType === "measure" && (name === undefined || e.name === name))
    );
  }
}

export const performance = new Performance();

export default {
  performance,
  Performance,
  PerformanceEntry,
};
