/**
 * High-resolution performance measurement APIs (`perf_hooks`).
 *
 * Exposes a Web/Node.js-compatible `performance` singleton along with the
 * `Performance` and `PerformanceEntry` classes for timing marks and measures.
 *
 * @module
 * @example
 * ```ts
 * import { performance } from "perf_hooks";
 *
 * performance.mark("start");
 * // ... work ...
 * performance.mark("end");
 * const m = performance.measure("work", "start", "end");
 * console.log(m.duration);
 * ```
 */

import * as _proc from "native:process";

/**
 * Represents a single recorded performance metric such as a mark or measure.
 */
export class PerformanceEntry {
  /** User-supplied name identifying this performance entry. */
  name: string;
  /** Category of entry, such as `"mark"` or `"measure"`. */
  entryType: string;
  /** High-resolution timestamp (in milliseconds) when the entry started. */
  startTime: number;
  /** Elapsed duration of the entry in milliseconds (`0` for marks). */
  duration: number;

  /**
   * Creates a new performance entry.
   *
   * @param name - Entry name.
   * @param entryType - Entry type (e.g. `"mark"` or `"measure"`).
   * @param startTime - Start timestamp in milliseconds relative to {@link Performance.timeOrigin}.
   * @param duration - Duration in milliseconds.
   */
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

/**
 * Provides high-resolution monotonic timestamps and User Timing API marks and measures.
 *
 * Most callers should use the shared {@link performance} singleton rather than
 * constructing a new `Performance` instance directly.
 */
export class Performance {
  /** Unix epoch timestamp (in milliseconds) corresponding to the start of the process timeline. */
  readonly timeOrigin: number = _proc.timeOrigin();
  _entries: PerformanceEntry[] = [];

  /**
   * Returns the current high-resolution monotonic timestamp in milliseconds
   * elapsed since {@link timeOrigin}.
   *
   * Unlike `Date.now()`, the returned clock is monotonic and unaffected by
   * wall-clock adjustments, making it suitable for benchmarking and elapsed-time
   * calculations with sub-millisecond precision.
   *
   * @returns Monotonic milliseconds elapsed since process start.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * const t0 = performance.now();
   * // ... work ...
   * const elapsedMs = performance.now() - t0;
   * console.log(`Elapsed: ${elapsedMs.toFixed(3)} ms`);
   * ```
   */
  now(): number {
    return _proc.perfNow();
  }

  /**
   * Records a named timestamp (`"mark"`) in the performance timeline.
   *
   * The created {@link PerformanceEntry} has `entryType: "mark"`, `startTime` set
   * to the current {@link now} value, and `duration: 0`. Multiple marks may share
   * the same name; {@link measure} resolves the most recently recorded mark with
   * that name.
   *
   * @param name - Identifier for the mark.
   * @returns The newly created mark {@link PerformanceEntry}.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * const m = performance.mark("parse:start");
   * console.log(m.name, m.startTime);
   * ```
   */
  mark(name: string): PerformanceEntry {
    const entry = new PerformanceEntry(name, "mark", this.now(), 0);
    this._entries.push(entry);
    return entry;
  }

  /**
   * Records a named duration (`"measure"`) between two marks or timestamps.
   *
   * When `startMark` is omitted, measurement starts at `0` (i.e. {@link timeOrigin}).
   * When `endMark` is omitted, measurement ends at the current {@link now} timestamp.
   * If multiple marks share a name, the most recently recorded mark is used.
   *
   * @param name - Identifier for the measure entry.
   * @param startMark - Optional name of the starting mark (defaults to `0`).
   * @param endMark - Optional name of the ending mark (defaults to {@link now}).
   * @returns The newly created measure {@link PerformanceEntry} with `duration = end - start`.
   * @throws {Error} If `startMark` or `endMark` is provided but no mark with that name exists.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * performance.mark("begin");
   * // ... work ...
   * performance.mark("finish");
   * const entry = performance.measure("total", "begin", "finish");
   * console.log(`${entry.name}: ${entry.duration.toFixed(2)} ms`);
   * ```
   */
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

  /**
   * Returns a shallow copy of all recorded entries in the performance timeline,
   * in the order they were recorded.
   *
   * @returns Array of all {@link PerformanceEntry} instances.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * performance.mark("a");
   * performance.measure("since-start", undefined, "a");
   * console.log(performance.getEntries().length);
   * ```
   */
  getEntries(): PerformanceEntry[] {
    const out: PerformanceEntry[] = [];
    for (let i = 0; i < this._entries.length; i++) {
      out.push(this._entries[i]);
    }
    return out;
  }

  /**
   * Returns all performance entries matching `name` and optionally `type`.
   *
   * @param name - Entry name to filter by.
   * @param type - Optional entry type filter (e.g. `"mark"` or `"measure"`).
   * @returns Array of matching {@link PerformanceEntry} instances.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * performance.mark("step");
   * performance.measure("step");
   * const marks = performance.getEntriesByName("step", "mark");
   * ```
   */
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

  /**
   * Returns all performance entries whose {@link PerformanceEntry.entryType} equals `type`.
   *
   * @param type - Entry type to filter by (e.g. `"mark"` or `"measure"`).
   * @returns Array of matching {@link PerformanceEntry} instances.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * const allMeasures = performance.getEntriesByType("measure");
   * ```
   */
  getEntriesByType(type: string): PerformanceEntry[] {
    const out: PerformanceEntry[] = [];
    for (let i = 0; i < this._entries.length; i++) {
      if (this._entries[i].entryType === type) {
        out.push(this._entries[i]);
      }
    }
    return out;
  }

  /**
   * Removes recorded `"mark"` entries from the performance timeline.
   *
   * Existing `"measure"` entries are left untouched.
   *
   * @param name - If provided, removes only marks with this exact name; otherwise clears all marks.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * performance.clearMarks("begin"); // remove only "begin" marks
   * performance.clearMarks();        // remove all remaining marks
   * ```
   */
  clearMarks(name?: string): void {
    this._entries = this._entries.filter(
      (e: PerformanceEntry) =>
        !(e.entryType === "mark" && (name === undefined || e.name === name))
    );
  }

  /**
   * Removes recorded `"measure"` entries from the performance timeline.
   *
   * Existing `"mark"` entries are left untouched.
   *
   * @param name - If provided, removes only measures with this exact name; otherwise clears all measures.
   * @example
   * ```ts
   * import { performance } from "perf_hooks";
   *
   * performance.clearMeasures("total"); // remove only "total" measures
   * performance.clearMeasures();        // remove all remaining measures
   * ```
   */
  clearMeasures(name?: string): void {
    this._entries = this._entries.filter(
      (e: PerformanceEntry) =>
        !(e.entryType === "measure" && (name === undefined || e.name === name))
    );
  }
}

/** Shared default {@link Performance} instance for the current process. */
export const performance = new Performance();

/** Default export containing {@link performance}, {@link Performance}, and {@link PerformanceEntry}. */
export default {
  performance,
  Performance,
  PerformanceEntry,
};
