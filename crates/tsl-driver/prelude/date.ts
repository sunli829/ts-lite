/**
 * Built-in {@link Date} class representing a point in time as milliseconds
 * since the Unix epoch (`1970-01-01T00:00:00.000Z`), or `NaN` for an invalid
 * date.
 *
 * @remarks
 * - **Valid range**: Timestamps are clipped to `±8.64e15` ms (`±100,000,000`
 *   days around `1970-01-01T00:00:00.000Z`). Any value outside this range or
 *   non-finite becomes an invalid date (`getTime()` returns `NaN`).
 * - **UTC-only environment**: Because ts-lite does not bundle a local time
 *   zone database, local time is always UTC: `getHours()` equals
 *   `getUTCHours()`, `setHours()` equals `setUTCHours()`, and
 *   `getTimezoneOffset()` returns `0` for valid dates.
 * - **Zero-based months**: Month arguments and return values use `0` for
 *   January through `11` for December, while days of the month are `1`-based.
 *
 * @example
 * ```ts
 * const d = new Date("2026-12-10T08:30:00.000Z");
 * console.log(d.getUTCFullYear(), d.toISOString());
 * // 2026 "2026-12-10T08:30:00.000Z"
 * ```
 *
 * @module
 */

import { now as __dateNow } from "native:date";

const __MS_PER_DAY = 86400000;
const __DAY_NAMES = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const __MONTH_NAMES = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** Days from 1970-01-01 to year `y`, month `m` (0-11, any integer), day 1. */
function __daysFromCivil(y: number, m: number): number {
  y += Math.floor(m / 12);
  m = m - Math.floor(m / 12) * 12 + 1;
  if (m <= 2) {
    y -= 1;
  }
  const era = Math.floor(y / 400);
  const yoe = y - era * 400;
  const doy = Math.floor((153 * (m > 2 ? m - 3 : m + 9) + 2) / 5);
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
  return era * 146097 + doe - 719468;
}

/** The time value of a date and time (each part any number), or NaN. */
function __makeTime(y: number, mon: number, d: number, h: number, min: number, s: number, ms: number): number {
  if (!isFinite(y) || !isFinite(mon) || !isFinite(d) || !isFinite(h) || !isFinite(min) || !isFinite(s) || !isFinite(ms)) {
    return NaN;
  }
  const day = __daysFromCivil(Math.trunc(y), Math.trunc(mon)) + Math.trunc(d) - 1;
  return __timeClip(
    day * __MS_PER_DAY + Math.trunc(h) * 3600000 + Math.trunc(min) * 60000 + Math.trunc(s) * 1000 + Math.trunc(ms),
  );
}

function __timeClip(t: number): number {
  if (!isFinite(t) || Math.abs(t) > 8.64e15) {
    return NaN;
  }
  return Math.trunc(t) + 0;
}

/** The parts of a time value: [year, month (0-11), day (1-31), weekday, ms in the day]. */
function __civil(t: number): number[] {
  const days = Math.floor(t / __MS_PER_DAY);
  const z = days + 719468;
  const era = Math.floor(z / 146097);
  const doe = z - era * 146097;
  const yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365);
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
  const mp = Math.floor((5 * doy + 2) / 153);
  const d = doy - Math.floor((153 * mp + 2) / 5) + 1;
  const m = mp < 10 ? mp + 3 : mp - 9;
  const y = yoe + era * 400 + (m <= 2 ? 1 : 0);
  const wd = days - Math.floor((days + 4) / 7) * 7 + 4;
  return [y, m - 1, d, wd >= 7 ? wd - 7 : wd, t - days * __MS_PER_DAY];
}

const __DAY_LONG = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const __MONTH_LONG = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];

/**
 * The options of `toLocaleDateString`, `toLocaleTimeString` and
 * `toLocaleString`: which parts of the date and time are written, and how
 * (those of `Intl.DateTimeFormat`; see the differences document).
 */
interface DateTimeFormatOptions {
  localeMatcher?: "lookup" | "best fit";
  weekday?: "long" | "short" | "narrow";
  era?: "long" | "short" | "narrow";
  year?: "numeric" | "2-digit";
  month?: "numeric" | "2-digit" | "long" | "short" | "narrow";
  day?: "numeric" | "2-digit";
  hour?: "numeric" | "2-digit";
  minute?: "numeric" | "2-digit";
  second?: "numeric" | "2-digit";
  timeZoneName?: "short" | "long" | "shortOffset" | "longOffset" | "shortGeneric" | "longGeneric";
  formatMatcher?: "basic" | "best fit";
  hour12?: boolean;
  timeZone?: string;
}

/**
 * `t` (a valid time) written as `en-US` does with options `o`, the date
 * and time parts defaulted as `which` (`"date"`, `"time"` or `"any"`)
 * says when `o` names none of them.
 */
function __localeFormat(t: number, o: DateTimeFormatOptions | undefined, which: string): string {
  let weekday = o?.weekday;
  let year = o?.year;
  let month = o?.month;
  let day = o?.day;
  let hour = o?.hour;
  let minute = o?.minute;
  let second = o?.second;
  const hasDate = weekday !== undefined || year !== undefined || month !== undefined || day !== undefined;
  const hasTime = hour !== undefined || minute !== undefined || second !== undefined;
  if (which !== "time" && !hasDate && (which === "date" || !hasTime)) {
    year = "numeric";
    month = "numeric";
    day = "numeric";
  }
  if (which !== "date" && !hasTime && (which === "time" || !hasDate)) {
    hour = "numeric";
    minute = "numeric";
    second = "numeric";
  }
  const p = __civil(t);
  const y = p[0];
  const yearText = year === undefined ? "" : year === "2-digit" ? __pad(((y % 100) + 100) % 100, 2) : "" + y;
  const dayText = day === undefined ? "" : day === "2-digit" ? __pad(p[2], 2) : "" + p[2];
  const weekdayText =
    weekday === undefined
      ? ""
      : weekday === "long"
        ? __DAY_LONG[p[3]]
        : weekday === "short"
          ? __DAY_NAMES[p[3]]
          : __DAY_LONG[p[3]].substring(0, 1);
  const textual = month === "long" || month === "short" || month === "narrow";
  let date = "";
  if (textual) {
    const m = month === "long" ? __MONTH_LONG[p[1]] : month === "short" ? __MONTH_NAMES[p[1]] : __MONTH_LONG[p[1]].substring(0, 1);
    date = dayText !== "" ? m + " " + dayText : m;
    if (yearText !== "") {
      date = dayText !== "" ? date + ", " + yearText : date + " " + yearText;
    }
  } else {
    const parts: string[] = [];
    if (month !== undefined) {
      parts.push(month === "2-digit" ? __pad(p[1] + 1, 2) : "" + (p[1] + 1));
    }
    if (dayText !== "") {
      parts.push(dayText);
    }
    if (yearText !== "") {
      parts.push(yearText);
    }
    date = parts.join("/");
  }
  if (weekdayText !== "") {
    date = date === "" ? weekdayText : weekdayText + ", " + date;
  }
  let time = "";
  if (hour !== undefined || minute !== undefined || second !== undefined) {
    const ms = ((t % __MS_PER_DAY) + __MS_PER_DAY) % __MS_PER_DAY;
    const h = Math.floor(ms / 3600000);
    const mi = Math.floor(ms / 60000) % 60;
    const se = Math.floor(ms / 1000) % 60;
    const h12 = o?.hour12 !== false;
    const parts: string[] = [];
    if (hour !== undefined) {
      const hv = h12 ? (h % 12 === 0 ? 12 : h % 12) : h;
      parts.push(hour === "2-digit" || (!h12 && minute !== undefined) ? __pad(hv, 2) : "" + hv);
    }
    if (minute !== undefined) {
      parts.push(hour !== undefined || minute === "2-digit" ? __pad(mi, 2) : "" + mi);
    }
    if (second !== undefined) {
      parts.push(hour !== undefined || minute !== undefined || second === "2-digit" ? __pad(se, 2) : "" + se);
    }
    time = parts.join(":");
    if (hour !== undefined && h12) {
      time = time + (h < 12 ? " AM" : " PM");
    }
  }
  if (date === "") {
    return time;
  }
  if (time === "") {
    return date;
  }
  return date + (textual ? " at " : ", ") + time;
}

function __pad(n: number, width: number): string {
  let s = "" + n;
  while (s.length < width) {
    s = "0" + s;
  }
  return s;
}

/** Reads `count` digits of `s` at `at`; -1 if they are not all digits. */
function __digits(s: string, at: number, count: number): number {
  if (at + count > s.length) {
    return -1;
  }
  let n = 0;
  for (let i = at; i < at + count; i++) {
    const c = s.charCodeAt(i);
    if (c < 48 || c > 57) {
      return -1;
    }
    n = n * 10 + (c - 48);
  }
  return n;
}

/**
 * Parses the ISO format `Date.parse` accepts (`YYYY`, `YYYY-MM`,
 * `YYYY-MM-DD`, each optionally followed by `THH:mm`, `:ss`, `.sss` and
 * `Z` or `±HH:mm`; years may be `±YYYYYY`), or returns NaN.
 */
function __parseDate(s: string): number {
  let i = 0;
  let year = 0;
  const c0 = s.length > 0 ? s.charCodeAt(0) : 0;
  if (c0 === 43 || c0 === 45) {
    year = __digits(s, 1, 6);
    if (year < 0 || (c0 === 45 && year === 0)) {
      return NaN;
    }
    if (c0 === 45) {
      year = -year;
    }
    i = 7;
  } else {
    year = __digits(s, 0, 4);
    if (year < 0) {
      return NaN;
    }
    i = 4;
  }
  let month = 1;
  let day = 1;
  if (i < s.length && s.charAt(i) === "-") {
    month = __digits(s, i + 1, 2);
    i += 3;
    if (i < s.length && s.charAt(i) === "-") {
      day = __digits(s, i + 1, 2);
      i += 3;
    }
  }
  if (month < 1 || month > 12 || day < 1 || day > 31) {
    return NaN;
  }
  let h = 0;
  let min = 0;
  let sec = 0;
  let ms = 0;
  if (i < s.length && (s.charAt(i) === "T" || s.charAt(i) === " ")) {
    h = __digits(s, i + 1, 2);
    if (h < 0 || s.charAt(i + 3) !== ":") {
      return NaN;
    }
    min = __digits(s, i + 4, 2);
    i += 6;
    if (i < s.length && s.charAt(i) === ":") {
      sec = __digits(s, i + 1, 2);
      i += 3;
      if (i < s.length && s.charAt(i) === ".") {
        i++;
        let scale = 100;
        const from = i;
        while (i < s.length && s.charCodeAt(i) >= 48 && s.charCodeAt(i) <= 57) {
          ms += (s.charCodeAt(i) - 48) * scale;
          scale /= 10;
          i++;
        }
        ms = Math.floor(ms);
        if (i === from) {
          return NaN;
        }
      }
    }
    if (min < 0 || sec < 0 || h > 24 || min > 59 || sec > 59 || (h === 24 && min + sec + ms > 0)) {
      return NaN;
    }
  }
  let offset = 0;
  if (i < s.length) {
    const c = s.charAt(i);
    if (c === "Z") {
      i++;
    } else if (c === "+" || c === "-") {
      const oh = __digits(s, i + 1, 2);
      const om = __digits(s, i + 4, 2);
      if (oh < 0 || om < 0 || s.charAt(i + 3) !== ":") {
        return NaN;
      }
      offset = (oh * 60 + om) * (c === "-" ? -1 : 1);
      i += 6;
    }
  }
  if (i !== s.length) {
    return NaN;
  }
  return __makeTime(year, month - 1, day, h, min - offset, sec, ms);
}

/**
 * Represents a single moment in time as milliseconds since the Unix epoch
 * (`1970-01-01T00:00:00.000Z`), or `NaN` if the date is invalid.
 *
 * @remarks
 * All local-time getters and setters operate in UTC in ts-lite. Setter methods
 * mutate the `Date` instance in place and return the updated epoch timestamp
 * (or `NaN` if the resulting date is invalid).
 *
 * @example
 * Constructing, mutating, and formatting a `Date`:
 * ```ts
 * const d = new Date(Date.UTC(2026, 0, 15, 12, 0, 0));
 * d.setUTCDate(d.getUTCDate() + 10);
 * console.log(d.toISOString()); // "2026-01-25T12:00:00.000Z"
 * ```
 */
class Date {
  private t: number = 0;
  /**
   * Creates a new `Date` instance.
   *
   * - `new Date()` — current timestamp from the host clock.
   * - `new Date(ms)` — timestamp in milliseconds since the Unix epoch.
   * - `new Date(isoString)` — parsed via {@link Date.parse}.
   * - `new Date(year, month, day?, hours?, minutes?, seconds?, ms?)` — date/time components in UTC (two-digit years `0..99` map to `1900..1999`).
   *
   * @remarks
   * Out-of-range component values roll over naturally (e.g. `new Date(2026, 1, 0)`
   * is `2026-01-31`). Invalid strings, non-finite numbers, or timestamps
   * exceeding `±8.64e15` ms construct an invalid date whose {@link getTime}
   * returns `NaN`.
   *
   * @param value - Epoch milliseconds, an ISO 8601 date string, a `Date` (copied), or the year component when `month` is provided.
   * @param month - Zero-based month (`0` = January through `11` = December).
   * @param day - Day of the month (`1..31`, defaults to `1`).
   * @param hours - Hours (`0..23`, defaults to `0`).
   * @param minutes - Minutes (`0..59`, defaults to `0`).
   * @param seconds - Seconds (`0..59`, defaults to `0`).
   * @param ms - Milliseconds (`0..999`, defaults to `0`).
   *
   * @example
   * Creating dates from timestamps, ISO strings, and components:
   * ```ts
   * const now = new Date();
   * const epoch = new Date(0);
   * const parsed = new Date("2026-12-10T08:30:00Z");
   * const parts = new Date(2026, 11, 10, 8, 30, 0);
   * console.log(parsed.getTime() === parts.getTime()); // true
   * ```
   */
  constructor(
    value?: number | string | Date,
    month?: number,
    day?: number,
    hours?: number,
    minutes?: number,
    seconds?: number,
    ms?: number,
  ) {
    if (value === undefined) {
      this.t = __dateNow();
    } else if (typeof value === "string") {
      this.t = __parseDate(value);
    } else if (value instanceof Date) {
      this.t = value.t;
    } else if (month === undefined) {
      this.t = __timeClip(value);
    } else {
      this.t = Date.UTC(value, month, day, hours, minutes, seconds, ms);
    }
  }
  /**
   * Returns the current timestamp in milliseconds since the Unix epoch.
   *
   * @returns Current epoch time in milliseconds.
   *
   * @example
   * Measuring elapsed wall-clock time:
   * ```ts
   * const start = Date.now();
   * // ... work ...
   * const elapsedMs = Date.now() - start;
   * console.log(elapsedMs);
   * ```
   */
  static now(): number {
    return __dateNow();
  }
  /**
   * Parses an ISO 8601 date/time string into epoch milliseconds.
   *
   * @remarks
   * Accepted format:
   * - Date part: `YYYY`, `YYYY-MM`, or `YYYY-MM-DD`, with optional expanded
   *   signed 6-digit years `±YYYYYY` (excluding `-000000`). Omitted month or day
   *   defaults to `01`.
   * - Optional time part: separated by `T` or a single space, formatted as
   *   `HH:mm`, `HH:mm:ss`, or `HH:mm:ss.sss...` (sub-millisecond digits are
   *   truncated toward zero). `24:00:00.000` is accepted as midnight of the next
   *   day.
   * - Optional time zone suffix: `Z` or `±HH:mm`. When omitted, the timestamp
   *   is interpreted in UTC.
   *
   * Any trailing characters or malformed fields return `NaN`.
   *
   * @param s - ISO 8601 date string to parse.
   * @returns Milliseconds since the Unix epoch, or `NaN` if `s` cannot be parsed.
   *
   * @example
   * ```ts
   * console.log(Date.parse("1970-01-01T00:00:00.000Z")); // 0
   * console.log(Date.parse("2026-06-15T10:00:00+02:00")); // 2026-06-15T08:00:00.000Z
   * console.log(isNaN(Date.parse("not-a-date")));         // true
   * ```
   */
  static parse(s: string): number {
    return __parseDate(s);
  }
  /**
   * Computes epoch milliseconds from UTC date and time components.
   *
   * @remarks
   * Years whose truncated integer value is in `0..99` are interpreted as
   * `1900..1999` (to represent years `0..99` CE directly, create a `Date` and
   * call {@link setUTCFullYear}). Out-of-range component values roll over
   * naturally: for example, `month = 12` rolls into January of the following
   * year and `day = 0` yields the last day of the previous month.
   *
   * @param year - Year component (values `0..99` map to `1900..1999`).
   * @param month - Zero-based month (`0..11`, defaults to `0`).
   * @param day - Day of the month (`1..31`, defaults to `1`).
   * @param hours - Hours (`0..23`, defaults to `0`).
   * @param minutes - Minutes (`0..59`, defaults to `0`).
   * @param seconds - Seconds (`0..59`, defaults to `0`).
   * @param ms - Milliseconds (`0..999`, defaults to `0`).
   * @returns Milliseconds since the Unix epoch, or `NaN` if any argument is non-finite or out of range.
   *
   * @example
   * ```ts
   * const ts = Date.UTC(2026, 0, 1, 0, 0, 0);
   * console.log(new Date(ts).toISOString()); // "2026-01-01T00:00:00.000Z"
   *
   * // Day 0 of March (month 2) rolls back to the last day of February:
   * const febEnd = new Date(Date.UTC(2024, 2, 0));
   * console.log(febEnd.toISOString()); // "2024-02-29T00:00:00.000Z"
   * ```
   */
  static UTC(
    year: number,
    month?: number,
    day?: number,
    hours?: number,
    minutes?: number,
    seconds?: number,
    ms?: number,
  ): number {
    let y = year;
    const ty = Math.trunc(y);
    if (ty >= 0 && ty <= 99) {
      y = 1900 + ty;
    }
    return __makeTime(y, month ?? 0, day ?? 1, hours ?? 0, minutes ?? 0, seconds ?? 0, ms ?? 0);
  }

  /**
   * Returns the numeric time value in milliseconds since the Unix epoch, or
   * `NaN` for an invalid date.
   *
   * @returns Timestamp in milliseconds, or `NaN`.
   *
   * @example
   * Checking whether a `Date` is valid and comparing two dates:
   * ```ts
   * const a = new Date("2026-01-01T00:00:00Z");
   * const b = new Date("2026-01-02T00:00:00Z");
   * console.log((b.getTime() - a.getTime()) / 3600000); // 24
   * ```
   */
  getTime(): number {
    return this.t;
  }
  /**
   * Returns the primitive numeric value of this date (identical to
   * {@link getTime}).
   *
   * @returns Timestamp in milliseconds, or `NaN`.
   */
  valueOf(): number {
    return this.t;
  }
  /**
   * Sets the date's timestamp in place to `t` milliseconds since the Unix epoch.
   *
   * Values outside `±8.64e15` ms or non-finite values mark the date as invalid
   * (`NaN`). Fractional milliseconds are truncated toward zero.
   *
   * @param t - New epoch timestamp in milliseconds.
   * @returns The clipped timestamp, or `NaN` if out of the valid date range.
   *
   * @example
   * ```ts
   * const d = new Date(0);
   * d.setTime(86400000);
   * console.log(d.toISOString()); // "1970-01-02T00:00:00.000Z"
   * ```
   */
  setTime(t: number): number {
    this.t = __timeClip(t);
    return this.t;
  }
  /**
   * Returns the difference in minutes between UTC and local time.
   *
   * In ts-lite, local time is always UTC, so this returns `0` for valid dates
   * and `NaN` for invalid dates.
   *
   * @returns `0` for valid dates, or `NaN` if invalid.
   */
  getTimezoneOffset(): number {
    return isNaN(this.t) ? NaN : 0;
  }
  private part(i: i32): number {
    if (isNaN(this.t)) {
      return NaN;
    }
    return __civil(this.t)[i];
  }
  private timePart(div: number, mod: number): number {
    if (isNaN(this.t)) {
      return NaN;
    }
    return Math.floor(__civil(this.t)[4] / div) % mod;
  }
  /**
   * Returns the full year (e.g. `2026`), or `NaN` if invalid.
   *
   * @returns Four-digit (or signed extended) year, or `NaN`.
   */
  getFullYear(): number {
    return this.part(0);
  }
  /**
   * Returns the zero-based month (`0` = January through `11` = December), or
   * `NaN` if invalid.
   *
   * @returns Month index `0..11`, or `NaN`.
   */
  getMonth(): number {
    return this.part(1);
  }
  /**
   * Returns the day of the month (`1..31`), or `NaN` if invalid.
   *
   * @returns Day of the month `1..31`, or `NaN`.
   */
  getDate(): number {
    return this.part(2);
  }
  /**
   * Returns the day of the week (`0` = Sunday through `6` = Saturday), or `NaN`
   * if invalid.
   *
   * @returns Weekday index `0..6`, or `NaN`.
   */
  getDay(): number {
    return this.part(3);
  }
  /**
   * Returns the hour of the day (`0..23`), or `NaN` if invalid.
   *
   * @returns Hour `0..23`, or `NaN`.
   */
  getHours(): number {
    return this.timePart(3600000, 24);
  }
  /**
   * Returns the minutes past the hour (`0..59`), or `NaN` if invalid.
   *
   * @returns Minutes `0..59`, or `NaN`.
   */
  getMinutes(): number {
    return this.timePart(60000, 60);
  }
  /**
   * Returns the seconds past the minute (`0..59`), or `NaN` if invalid.
   *
   * @returns Seconds `0..59`, or `NaN`.
   */
  getSeconds(): number {
    return this.timePart(1000, 60);
  }
  /**
   * Returns the milliseconds past the second (`0..999`), or `NaN` if invalid.
   *
   * @returns Milliseconds `0..999`, or `NaN`.
   */
  getMilliseconds(): number {
    return this.timePart(1, 1000);
  }
  /**
   * Returns the full year in UTC, or `NaN` if invalid.
   *
   * @returns Full year in UTC, or `NaN`.
   */
  getUTCFullYear(): number {
    return this.getFullYear();
  }
  /**
   * Returns the zero-based month (`0..11`) in UTC, or `NaN` if invalid.
   *
   * @returns Month index `0..11` in UTC, or `NaN`.
   */
  getUTCMonth(): number {
    return this.getMonth();
  }
  /**
   * Returns the day of the month (`1..31`) in UTC, or `NaN` if invalid.
   *
   * @returns Day of the month `1..31` in UTC, or `NaN`.
   */
  getUTCDate(): number {
    return this.getDate();
  }
  /**
   * Returns the day of the week (`0` = Sunday through `6` = Saturday) in UTC,
   * or `NaN` if invalid.
   *
   * @returns Weekday index `0..6` in UTC, or `NaN`.
   */
  getUTCDay(): number {
    return this.getDay();
  }
  /**
   * Returns the hour of the day (`0..23`) in UTC, or `NaN` if invalid.
   *
   * @returns Hour `0..23` in UTC, or `NaN`.
   */
  getUTCHours(): number {
    return this.getHours();
  }
  /**
   * Returns the minutes (`0..59`) in UTC, or `NaN` if invalid.
   *
   * @returns Minutes `0..59` in UTC, or `NaN`.
   */
  getUTCMinutes(): number {
    return this.getMinutes();
  }
  /**
   * Returns the seconds (`0..59`) in UTC, or `NaN` if invalid.
   *
   * @returns Seconds `0..59` in UTC, or `NaN`.
   */
  getUTCSeconds(): number {
    return this.getSeconds();
  }
  /**
   * Returns the milliseconds (`0..999`) in UTC, or `NaN` if invalid.
   *
   * @returns Milliseconds `0..999` in UTC, or `NaN`.
   */
  getUTCMilliseconds(): number {
    return this.getMilliseconds();
  }

  /** Replaces some parts (index 0: year ... 6: ms) and recomputes the time value. */
  private set(from: i32, a: number, b?: number, c?: number, d?: number): number {
    const t = isNaN(this.t) && from === 0 ? 0 : this.t;
    if (isNaN(t)) {
      return NaN;
    }
    const p = __civil(t);
    const ms = p[4];
    const parts = [
      p[0],
      p[1],
      p[2],
      Math.floor(ms / 3600000),
      Math.floor(ms / 60000) % 60,
      Math.floor(ms / 1000) % 60,
      ms % 1000,
    ];
    parts[from] = a;
    if (b !== undefined && from + 1 < 7) {
      parts[from + 1] = b;
    }
    if (c !== undefined && from + 2 < 7) {
      parts[from + 2] = c;
    }
    if (d !== undefined && from + 3 < 7) {
      parts[from + 3] = d;
    }
    this.t = __makeTime(parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], parts[6]);
    return this.t;
  }
  /**
   * Sets the full year (and optionally month and day) for this date in place.
   *
   * @remarks
   * Unlike the other setter methods, calling `setFullYear` on an invalid date
   * (`NaN`) resets the remaining components from the Unix epoch (`1970-01-01
   * 00:00:00.000Z`) before applying `year`, `month`, and `day`. Out-of-range
   * values roll over naturally.
   *
   * @param year - Full year value (not offset by `1900`).
   * @param month - Optional zero-based month (`0..11`).
   * @param day - Optional day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   *
   * @example
   * ```ts
   * const d = new Date("2025-03-15T10:00:00Z");
   * d.setFullYear(2026, 5, 1);
   * console.log(d.toISOString()); // "2026-06-01T10:00:00.000Z"
   * ```
   */
  setFullYear(year: number, month?: number, day?: number): number {
    return this.set(0, year, month, day);
  }
  /**
   * Sets the zero-based month (and optionally day of the month) for this date
   * in place. Out-of-range values roll over into adjacent years or months.
   *
   * @param month - Zero-based month (`0..11`).
   * @param day - Optional day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN` if this date is invalid or the result overflows.
   */
  setMonth(month: number, day?: number): number {
    return this.set(1, month, day);
  }
  /**
   * Sets the day of the month for this date in place.
   *
   * Values below `1` or above the month's length roll over into adjacent
   * months (e.g. `setDate(0)` moves to the last day of the previous month).
   *
   * @param day - Day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN` if this date is invalid or the result overflows.
   *
   * @example
   * ```ts
   * const d = new Date("2026-01-30T00:00:00Z");
   * d.setDate(d.getDate() + 5);
   * console.log(d.toISOString()); // "2026-02-04T00:00:00.000Z"
   * ```
   */
  setDate(day: number): number {
    return this.set(2, day);
  }
  /**
   * Sets the hours (and optionally minutes, seconds, and milliseconds) for this
   * date in place. Out-of-range values roll over into adjacent days/hours.
   *
   * @param hours - Hours (`0..23`).
   * @param minutes - Optional minutes (`0..59`).
   * @param seconds - Optional seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN` if this date is invalid or the result overflows.
   */
  setHours(hours: number, minutes?: number, seconds?: number, ms?: number): number {
    return this.set(3, hours, minutes, seconds, ms);
  }
  /**
   * Sets the minutes (and optionally seconds and milliseconds) for this date.
   *
   * @param minutes - Minutes (`0..59`).
   * @param seconds - Optional seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setMinutes(minutes: number, seconds?: number, ms?: number): number {
    return this.set(4, minutes, seconds, ms);
  }
  /**
   * Sets the seconds (and optionally milliseconds) for this date.
   *
   * @param seconds - Seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setSeconds(seconds: number, ms?: number): number {
    return this.set(5, seconds, ms);
  }
  /**
   * Sets the milliseconds for this date.
   *
   * @param ms - Milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setMilliseconds(ms: number): number {
    return this.set(6, ms);
  }
  /**
   * Sets the full year (and optionally month and day) in UTC.
   *
   * @param year - Full year value.
   * @param month - Optional zero-based month (`0..11`).
   * @param day - Optional day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCFullYear(year: number, month?: number, day?: number): number {
    return this.set(0, year, month, day);
  }
  /**
   * Sets the zero-based month (and optionally day of the month) in UTC.
   *
   * @param month - Zero-based month (`0..11`).
   * @param day - Optional day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCMonth(month: number, day?: number): number {
    return this.set(1, month, day);
  }
  /**
   * Sets the day of the month in UTC.
   *
   * @param day - Day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCDate(day: number): number {
    return this.set(2, day);
  }
  /**
   * Sets the hours (and optionally minutes, seconds, and milliseconds) in UTC.
   *
   * @param hours - Hours (`0..23`).
   * @param minutes - Optional minutes (`0..59`).
   * @param seconds - Optional seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCHours(hours: number, minutes?: number, seconds?: number, ms?: number): number {
    return this.set(3, hours, minutes, seconds, ms);
  }
  /**
   * Sets the minutes (and optionally seconds and milliseconds) in UTC.
   *
   * @param minutes - Minutes (`0..59`).
   * @param seconds - Optional seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCMinutes(minutes: number, seconds?: number, ms?: number): number {
    return this.set(4, minutes, seconds, ms);
  }
  /**
   * Sets the seconds (and optionally milliseconds) in UTC.
   *
   * @param seconds - Seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCSeconds(seconds: number, ms?: number): number {
    return this.set(5, seconds, ms);
  }
  /**
   * Sets the milliseconds in UTC.
   *
   * @param ms - Milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCMilliseconds(ms: number): number {
    return this.set(6, ms);
  }

  /**
   * Formats the date as an ISO 8601 UTC string (e.g.
   * `"2026-12-10T08:30:00.000Z"`).
   *
   * @remarks
   * Years in `0..9999` are zero-padded to 4 digits (`YYYY`); negative years or
   * years above `9999` use the extended signed 6-digit format (`±YYYYYY`).
   *
   * @returns ISO 8601 formatted UTC timestamp string.
   * @throws {RangeError} If this date represents an invalid time value (`NaN`).
   *
   * @example
   * ```ts
   * const d = new Date(Date.UTC(2026, 11, 10, 8, 30, 0, 5));
   * console.log(d.toISOString()); // "2026-12-10T08:30:00.005Z"
   * ```
   */
  toISOString(): string {
    if (isNaN(this.t)) {
      throw new RangeError("Invalid time value");
    }
    const p = __civil(this.t);
    const y = p[0];
    const year = y >= 0 && y <= 9999 ? __pad(y, 4) : (y < 0 ? "-" : "+") + __pad(Math.abs(y), 6);
    return year + "-" + __pad(p[1] + 1, 2) + "-" + __pad(p[2], 2) + "T" + this.time() + "." + __pad(p[4] % 1000, 3) + "Z";
  }
  /**
   * Returns the JSON representation of this date for {@link JSON.stringify}.
   *
   * Unlike {@link toISOString}, calling `toJSON()` on an invalid date returns
   * `null` instead of throwing a {@link RangeError}.
   *
   * @returns The {@link toISOString} result, or `null` if the date is invalid.
   *
   * @example
   * ```ts
   * const payload = { at: new Date("2026-12-10T08:30:00Z") };
   * console.log(JSON.stringify(payload));
   * // '{"at":"2026-12-10T08:30:00.000Z"}'
   * ```
   */
  toJSON(): string | null {
    return isNaN(this.t) ? null : this.toISOString();
  }
  private time(): string {
    const ms = __civil(this.t)[4];
    return __pad(Math.floor(ms / 3600000), 2) + ":" + __pad(Math.floor(ms / 60000) % 60, 2) + ":" + __pad(Math.floor(ms / 1000) % 60, 2);
  }
  private year(): string {
    const y = this.getFullYear();
    return (y < 0 ? "-" : "") + __pad(Math.abs(y), 4);
  }
  /**
   * Formats the date portion in English (e.g. `"Thu Dec 10 2026"`), or
   * `"Invalid Date"` if invalid.
   *
   * @returns Human-readable date string.
   */
  toDateString(): string {
    if (isNaN(this.t)) {
      return "Invalid Date";
    }
    const p = __civil(this.t);
    return __DAY_NAMES[p[3]] + " " + __MONTH_NAMES[p[1]] + " " + __pad(p[2], 2) + " " + this.year();
  }
  /**
   * Formats the time portion in UTC (e.g.
   * `"08:30:00 GMT+0000 (Coordinated Universal Time)"`), or `"Invalid Date"` if
   * invalid.
   *
   * @returns Human-readable time string.
   */
  toTimeString(): string {
    if (isNaN(this.t)) {
      return "Invalid Date";
    }
    return this.time() + " GMT+0000 (Coordinated Universal Time)";
  }
  /**
   * Formats both date and time components as a human-readable string, or
   * `"Invalid Date"` if invalid.
   *
   * @returns Combined {@link toDateString} and {@link toTimeString} output.
   *
   * @example
   * ```ts
   * const d = new Date("2026-12-10T08:30:00Z");
   * console.log(d.toString());
   * // "Thu Dec 10 2026 08:30:00 GMT+0000 (Coordinated Universal Time)"
   * ```
   */
  toString(): string {
    if (isNaN(this.t)) {
      return "Invalid Date";
    }
    return this.toDateString() + " " + this.toTimeString();
  }
  /**
   * Formats the date as `en-US` does (e.g. `"12/10/2026"`, or with
   * `{ month: "long", day: "numeric", year: "numeric" }`
   * `"December 10, 2026"`), or `"Invalid Date"` if invalid.
   *
   * @param locales - Ignored: the format is always `en-US`'s (see the
   *   differences document).
   * @param options - The parts written and how.
   */
  toLocaleDateString(locales?: string | string[], options?: DateTimeFormatOptions): string {
    return isNaN(this.t) ? "Invalid Date" : __localeFormat(this.t, options, "date");
  }
  /**
   * Formats the time as `en-US` does (e.g. `"8:30:00 AM"`), or
   * `"Invalid Date"` if invalid.
   *
   * @param locales - Ignored, as for {@link toLocaleDateString}.
   * @param options - The parts written and how.
   */
  toLocaleTimeString(locales?: string | string[], options?: DateTimeFormatOptions): string {
    return isNaN(this.t) ? "Invalid Date" : __localeFormat(this.t, options, "time");
  }
  /**
   * Formats the date and time as `en-US` does (e.g.
   * `"12/10/2026, 8:30:00 AM"`), or `"Invalid Date"` if invalid.
   *
   * @param locales - Ignored, as for {@link toLocaleDateString}.
   * @param options - The parts written and how.
   */
  toLocaleString(locales?: string | string[], options?: DateTimeFormatOptions): string {
    return isNaN(this.t) ? "Invalid Date" : __localeFormat(this.t, options, "any");
  }
  /**
   * Formats the date in RFC 7231 / HTTP-date UTC format (e.g.
   * `"Thu, 10 Dec 2026 08:30:00 GMT"`), or `"Invalid Date"` if invalid.
   *
   * @returns UTC formatted date-time string.
   *
   * @example
   * ```ts
   * const d = new Date("2026-12-10T08:30:00Z");
   * console.log(d.toUTCString()); // "Thu, 10 Dec 2026 08:30:00 GMT"
   * ```
   */
  toUTCString(): string {
    if (isNaN(this.t)) {
      return "Invalid Date";
    }
    const p = __civil(this.t);
    return __DAY_NAMES[p[3]] + ", " + __pad(p[2], 2) + " " + __MONTH_NAMES[p[1]] + " " + this.year() + " " + this.time() + " GMT";
  }
}

/**
 * Internationalization: only `DateTimeFormat`, always formatting as
 * `en-US` does (see the differences document).
 */
namespace Intl {
  /** The locale and settings a `DateTimeFormat` uses. */
  export interface ResolvedDateTimeFormatOptions {
    locale: string;
    calendar: string;
    numberingSystem: string;
    timeZone: string;
  }
  /** Formats dates and times (as `en-US` does, in UTC). */
  export class DateTimeFormat {
    private options: DateTimeFormatOptions | undefined;
    /**
     * @param locales - Ignored: the format is always `en-US`'s.
     * @param options - The parts written and how.
     */
    constructor(locales?: string | string[], options?: DateTimeFormatOptions) {
      this.options = options;
    }
    /**
     * Formats `date` (now by default): its date part unless the options
     * name other parts. Throws `RangeError` for an invalid date.
     */
    format(date?: Date | number): string {
      const t = date === undefined ? Date.now() : typeof date === "number" ? date : date.getTime();
      if (isNaN(t)) throw new RangeError("Invalid time value");
      return __localeFormat(t, this.options, "date");
    }
    /** The locale and settings used: `en-US`, Gregorian, in UTC. */
    resolvedOptions(): ResolvedDateTimeFormatOptions {
      return { locale: "en-US", calendar: "gregory", numberingSystem: "latn", timeZone: "UTC" };
    }
  }
}
