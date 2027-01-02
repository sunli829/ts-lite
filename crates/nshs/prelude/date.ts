/**
 * Built-in {@link Date} class representing a point in time as milliseconds
 * since the Unix epoch (`1970-01-01T00:00:00.000Z`), or `NaN` for an invalid
 * date.
 *
 * @remarks
 * - **Valid range**: Timestamps are clipped to `±8.64e15` ms (`±100,000,000`
 *   days around `1970-01-01T00:00:00.000Z`). Any value outside this range or
 *   non-finite becomes an invalid date (`getTime()` returns `NaN`).
 * - **Local time**: the system's time zone (its `TZ`), or the one of the
 *   embedding program's clock.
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

import { now as __dateNow, iso as __isoDate, localOffset as __localOffset } from "native:date";

/** The UTC time of local time `t` (milliseconds as if local time were UTC). */
function __fromLocal(t: number): number {
  if (isNaN(t)) {
    return NaN;
  }
  const before = __localOffset(t - __MS_PER_DAY);
  const after = __localOffset(t + __MS_PER_DAY);
  // (A time the clocks skip counts from the offset before; one they repeat
  // is the first of the two.)
  if (before !== after && __localOffset(t - before) !== before && __localOffset(t - after) === after) {
    return __timeClip(t - after);
  }
  return __timeClip(t - before);
}

/** `new Date(y, mon, ...)`'s time: {@link __makeTime} in local time. */
function __makeLocal(y: number, mon: number, d: number, h: number, min: number, s: number, ms: number): number {
  return __fromLocal(__makeTime(y, mon, d, h, min, s, ms));
}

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
 * `t` (a valid time) written as `en-US` does with options `o`, the date
 * and time parts defaulted as `which` (`"date"`, `"time"` or `"any"`)
 * says when `o` names none of them.
 */
function __localeFormat(t: number, o: Intl.DateTimeFormatOptions | undefined, which: string): string {
  let weekday = o?.weekday;
  let year = o?.year;
  let month = o?.month;
  let day = o?.day;
  let hour = o?.hour;
  let minute = o?.minute;
  let second = o?.second;
  if (o?.timeZone !== "UTC") {
    t += __localOffset(t);
  }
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

/**
 * A date as `toString` and `toUTCString` write them, or as people do
 * (`Dec 10, 2026 8:30 PM`, `10 December 2026`, `12/10/2026`): the words and
 * numbers of a month, a day, a year, a time and a zone, in local time when
 * no zone is named. `NaN` for anything else.
 */
function __parseText(s: string): number {
  let year = NaN;
  let month = -1;
  let day = NaN;
  let time: number[] | undefined;
  let offset: number | undefined;
  let i = 0;
  const digit = (at: number): boolean => at < s.length && s.charCodeAt(at) >= 48 && s.charCodeAt(at) <= 57;
  while (i < s.length) {
    const c = s.charAt(i);
    if (c === "(") {
      // A comment: the zone's name.
      while (i < s.length && s.charAt(i) !== ")") {
        i++;
      }
      i++;
    } else if ((c === "+" || c === "-") && digit(i + 1) && (time !== undefined || offset !== undefined)) {
      let j = i + 1;
      let digits = "";
      while (digit(j) || (j < s.length && s.charAt(j) === ":")) {
        digits += s.charAt(j) === ":" ? "" : s.charAt(j);
        j++;
      }
      const n = parseInt(digits.length <= 2 ? digits + "00" : digits, 10);
      offset = (Math.floor(n / 100) * 60 + (n % 100)) * (c === "-" ? -1 : 1);
      i = j;
    } else if (digit(i)) {
      const from = i;
      while (digit(i)) {
        i++;
      }
      const n = parseInt(s.slice(from, i), 10);
      if (i < s.length && s.charAt(i) === ":" && time === undefined) {
        time = [n, 0, 0, 0];
        for (let k = 1; k < 3 && i < s.length && s.charAt(i) === ":" && digit(i + 1); k++) {
          const at = i + 1;
          i = at;
          while (digit(i)) {
            i++;
          }
          time[k] = parseInt(s.slice(at, i), 10);
        }
        if (i < s.length && s.charAt(i) === "." && digit(i + 1)) {
          const at = i;
          i++;
          while (digit(i)) {
            i++;
          }
          time[3] = Math.floor(parseFloat("0" + s.slice(at, i)) * 1000);
        }
        if (time[0] > 24 || time[1] > 59 || time[2] > 59) {
          return NaN;
        }
      } else if (i - from >= 3 && (s.charAt(i) === "/" || s.charAt(i) === "-") && digit(i + 1) && month < 0 && isNaN(year)) {
        // `2026/12/10`, `2026-1-5`.
        year = n;
        const separator = s.charAt(i);
        for (let k = 0; k < 2 && (k === 0 || s.charAt(i) === separator) && digit(i + 1); k++) {
          const at = i + 1;
          i = at;
          while (digit(i)) {
            i++;
          }
          const part = parseInt(s.slice(at, i), 10);
          if (k === 0) {
            month = part - 1;
          } else {
            day = part;
          }
        }
        if (isNaN(day)) {
          day = 1;
        }
        // (`2026-1-5T08:30`.)
        if (s.charAt(i) === "T" && digit(i + 1)) {
          i++;
        }
      } else if (i < s.length && s.charAt(i) === "/" && month < 0) {
        month = n - 1;
        i++;
      } else if (isNaN(day) && i - from <= 2) {
        day = n;
      } else if (isNaN(year)) {
        year = i - from <= 2 ? n + (n < 50 ? 2000 : 1900) : n;
      } else {
        return NaN;
      }
    } else if (c.toLowerCase() !== c.toUpperCase()) {
      const from = i;
      while (i < s.length && s.charAt(i).toLowerCase() !== s.charAt(i).toUpperCase()) {
        i++;
      }
      const word = s.slice(from, i).toLowerCase();
      if (word === "am" || word === "pm") {
        if (time === undefined || time[0] < 1 || time[0] > 12) {
          return NaN;
        }
        time[0] = (time[0] % 12) + (word === "pm" ? 12 : 0);
      } else if (word === "z" || word === "gmt" || word === "utc") {
        offset = 0;
      } else if (word.length >= 3) {
        const m = __MONTH_LONG.findIndex((name: string): boolean => name.toLowerCase().startsWith(word));
        if (m >= 0 && month < 0) {
          month = m;
        } else if (!__DAY_LONG.some((name: string): boolean => name.toLowerCase().startsWith(word))) {
          return NaN;
        }
      } else {
        return NaN;
      }
    } else if (c === " " || c === "," || c === "/" || c === "-") {
      i++;
    } else {
      return NaN;
    }
  }
  if (isNaN(day)) {
    day = 1;
  }
  if (isNaN(year) || month < 0 || month > 11 || day < 1 || day > 31) {
    return NaN;
  }
  const [h, min, sec, ms] = time ?? [0, 0, 0, 0];
  const t = __makeTime(year, month, day, h, min, sec, ms);
  return offset === undefined ? __fromLocal(t) : __timeClip(t - offset * 60000);
}

/**
 * Represents a single moment in time as milliseconds since the Unix epoch
 * (`1970-01-01T00:00:00.000Z`), or `NaN` if the date is invalid.
 *
 * @remarks
 * Setter methods mutate the `Date` instance in place and return the updated epoch timestamp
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
   * - `new Date(year, month, day?, hours?, minutes?, seconds?, ms?)` — local date/time components (two-digit years `0..99` map to `1900..1999`).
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
      this.t = Date.parse(value);
    } else if (value instanceof Date) {
      this.t = value.t;
    } else if (month === undefined) {
      this.t = __timeClip(value);
    } else {
      this.t = __fromLocal(Date.UTC(value, month, day, hours, minutes, seconds, ms));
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
   * Parses a date/time string (ISO 8601) into epoch milliseconds.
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
   *   is local time if it has a time part, else UTC.
   *
   * Also what {@link toString} and {@link toUTCString} write, and dates as
   * people write them (`Dec 10, 2026 8:30 PM`). Anything else is `NaN`.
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
    const t = __isoDate(s);
    return isNaN(t) ? __parseText(s) : t;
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
   * @returns Minutes local time is behind UTC (negative east of it), or
   *   `NaN` for an invalid date.
   */
  getTimezoneOffset(): number {
    return isNaN(this.t) ? NaN : __localOffset(this.t) / -60000 + 0;
  }
  /** The time in UTC, or as if local time were UTC. */
  private at(utc: boolean): number {
    return utc ? this.t : this.t + __localOffset(this.t);
  }
  private part(i: i32, utc: boolean): number {
    if (isNaN(this.t)) {
      return NaN;
    }
    return __civil(this.at(utc))[i];
  }
  private timePart(div: number, mod: number, utc: boolean): number {
    if (isNaN(this.t)) {
      return NaN;
    }
    return Math.floor(__civil(this.at(utc))[4] / div) % mod;
  }
  /**
   * Returns the full year (e.g. `2026`), or `NaN` if invalid.
   *
   * @returns Four-digit (or signed extended) year, or `NaN`.
   */
  getFullYear(): number {
    return this.part(0, false);
  }
  /** The year from 1900 on (`2026` is `126`). */
  getYear(): number {
    return this.getFullYear() - 1900;
  }
  /** Sets the year; `0` to `99` are those from 1900 on. */
  setYear(year: number): number {
    const y = Math.trunc(year);
    return this.setFullYear(y >= 0 && y <= 99 ? 1900 + y : year);
  }
  /** The date as {@link toUTCString} writes it. */
  toGMTString(): string {
    return this.toUTCString();
  }
  /**
   * Returns the zero-based month (`0` = January through `11` = December), or
   * `NaN` if invalid.
   *
   * @returns Month index `0..11`, or `NaN`.
   */
  getMonth(): number {
    return this.part(1, false);
  }
  /**
   * Returns the day of the month (`1..31`), or `NaN` if invalid.
   *
   * @returns Day of the month `1..31`, or `NaN`.
   */
  getDate(): number {
    return this.part(2, false);
  }
  /**
   * Returns the day of the week (`0` = Sunday through `6` = Saturday), or `NaN`
   * if invalid.
   *
   * @returns Weekday index `0..6`, or `NaN`.
   */
  getDay(): number {
    return this.part(3, false);
  }
  /**
   * Returns the hour of the day (`0..23`), or `NaN` if invalid.
   *
   * @returns Hour `0..23`, or `NaN`.
   */
  getHours(): number {
    return this.timePart(3600000, 24, false);
  }
  /**
   * Returns the minutes past the hour (`0..59`), or `NaN` if invalid.
   *
   * @returns Minutes `0..59`, or `NaN`.
   */
  getMinutes(): number {
    return this.timePart(60000, 60, false);
  }
  /**
   * Returns the seconds past the minute (`0..59`), or `NaN` if invalid.
   *
   * @returns Seconds `0..59`, or `NaN`.
   */
  getSeconds(): number {
    return this.timePart(1000, 60, false);
  }
  /**
   * Returns the milliseconds past the second (`0..999`), or `NaN` if invalid.
   *
   * @returns Milliseconds `0..999`, or `NaN`.
   */
  getMilliseconds(): number {
    return this.timePart(1, 1000, false);
  }
  /**
   * Returns the full year in UTC, or `NaN` if invalid.
   *
   * @returns Full year in UTC, or `NaN`.
   */
  getUTCFullYear(): number {
    return this.part(0, true);
  }
  /**
   * Returns the zero-based month (`0..11`) in UTC, or `NaN` if invalid.
   *
   * @returns Month index `0..11` in UTC, or `NaN`.
   */
  getUTCMonth(): number {
    return this.part(1, true);
  }
  /**
   * Returns the day of the month (`1..31`) in UTC, or `NaN` if invalid.
   *
   * @returns Day of the month `1..31` in UTC, or `NaN`.
   */
  getUTCDate(): number {
    return this.part(2, true);
  }
  /**
   * Returns the day of the week (`0` = Sunday through `6` = Saturday) in UTC,
   * or `NaN` if invalid.
   *
   * @returns Weekday index `0..6` in UTC, or `NaN`.
   */
  getUTCDay(): number {
    return this.part(3, true);
  }
  /**
   * Returns the hour of the day (`0..23`) in UTC, or `NaN` if invalid.
   *
   * @returns Hour `0..23` in UTC, or `NaN`.
   */
  getUTCHours(): number {
    return this.timePart(3600000, 24, true);
  }
  /**
   * Returns the minutes (`0..59`) in UTC, or `NaN` if invalid.
   *
   * @returns Minutes `0..59` in UTC, or `NaN`.
   */
  getUTCMinutes(): number {
    return this.timePart(60000, 60, true);
  }
  /**
   * Returns the seconds (`0..59`) in UTC, or `NaN` if invalid.
   *
   * @returns Seconds `0..59` in UTC, or `NaN`.
   */
  getUTCSeconds(): number {
    return this.timePart(1000, 60, true);
  }
  /**
   * Returns the milliseconds (`0..999`) in UTC, or `NaN` if invalid.
   *
   * @returns Milliseconds `0..999` in UTC, or `NaN`.
   */
  getUTCMilliseconds(): number {
    return this.timePart(1, 1000, true);
  }

  /** Replaces some parts (index 0: year ... 6: ms) and recomputes the time value. */
  private set(utc: boolean, from: i32, a: number, b?: number, c?: number, d?: number): number {
    const t = isNaN(this.t) && from === 0 ? 0 : this.t;
    if (isNaN(t)) {
      return NaN;
    }
    const p = __civil(utc ? t : t + __localOffset(t));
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
    const set = __makeTime(parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], parts[6]);
    this.t = utc ? set : __fromLocal(set);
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
    return this.set(false, 0, year, month, day);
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
    return this.set(false, 1, month, day);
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
    return this.set(false, 2, day);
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
    return this.set(false, 3, hours, minutes, seconds, ms);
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
    return this.set(false, 4, minutes, seconds, ms);
  }
  /**
   * Sets the seconds (and optionally milliseconds) for this date.
   *
   * @param seconds - Seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setSeconds(seconds: number, ms?: number): number {
    return this.set(false, 5, seconds, ms);
  }
  /**
   * Sets the milliseconds for this date.
   *
   * @param ms - Milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setMilliseconds(ms: number): number {
    return this.set(false, 6, ms);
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
    return this.set(true, 0, year, month, day);
  }
  /**
   * Sets the zero-based month (and optionally day of the month) in UTC.
   *
   * @param month - Zero-based month (`0..11`).
   * @param day - Optional day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCMonth(month: number, day?: number): number {
    return this.set(true, 1, month, day);
  }
  /**
   * Sets the day of the month in UTC.
   *
   * @param day - Day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCDate(day: number): number {
    return this.set(true, 2, day);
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
    return this.set(true, 3, hours, minutes, seconds, ms);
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
    return this.set(true, 4, minutes, seconds, ms);
  }
  /**
   * Sets the seconds (and optionally milliseconds) in UTC.
   *
   * @param seconds - Seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCSeconds(seconds: number, ms?: number): number {
    return this.set(true, 5, seconds, ms);
  }
  /**
   * Sets the milliseconds in UTC.
   *
   * @param ms - Milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setUTCMilliseconds(ms: number): number {
    return this.set(true, 6, ms);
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
    return year + "-" + __pad(p[1] + 1, 2) + "-" + __pad(p[2], 2) + "T" + this.time(true) + "." + __pad(p[4] % 1000, 3) + "Z";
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
  private time(utc: boolean): string {
    const ms = __civil(this.at(utc))[4];
    return __pad(Math.floor(ms / 3600000), 2) + ":" + __pad(Math.floor(ms / 60000) % 60, 2) + ":" + __pad(Math.floor(ms / 1000) % 60, 2);
  }
  private year(utc: boolean): string {
    const y = this.part(0, utc);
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
    const p = __civil(this.at(false));
    return __DAY_NAMES[p[3]] + " " + __MONTH_NAMES[p[1]] + " " + __pad(p[2], 2) + " " + this.year(false);
  }
  /**
   * Formats the time portion in local time (e.g.
   * `"08:30:00 GMT+0000 (Coordinated Universal Time)"`), or `"Invalid Date"` if
   * invalid.
   *
   * @returns Human-readable time string.
   */
  toTimeString(): string {
    if (isNaN(this.t)) {
      return "Invalid Date";
    }
    const minutes = __localOffset(this.t) / 60000;
    const east = Math.abs(minutes);
    const zone = (minutes < 0 ? "-" : "+") + __pad(Math.floor(east / 60), 2) + __pad(Math.floor(east) % 60, 2);
    return this.time(false) + " GMT" + zone + (minutes === 0 ? " (Coordinated Universal Time)" : "");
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
   * Formats the date as people write it (e.g. `"12/10/2026"`, or with
   * `{ month: "long", day: "numeric", year: "numeric" }`
   * `"December 10, 2026"`), or `"Invalid Date"` if invalid.
   *
   * @param locales - The languages asked for (see {@link Intl}).
   * @param options - The parts written and how.
   */
  toLocaleDateString(locales?: string | readonly string[], options?: Intl.DateTimeFormatOptions): string {
    return __dateToLocale(this.t, locales, options, "date");
  }
  /**
   * Formats the time as people write it (e.g. `"8:30:00 AM"`), or
   * `"Invalid Date"` if invalid.
   *
   * @param locales - As for {@link toLocaleDateString}.
   * @param options - The parts written and how.
   */
  toLocaleTimeString(locales?: string | readonly string[], options?: Intl.DateTimeFormatOptions): string {
    return __dateToLocale(this.t, locales, options, "time");
  }
  /**
   * Formats the date and time as people write it (e.g.
   * `"12/10/2026, 8:30:00 AM"`), or `"Invalid Date"` if invalid.
   *
   * @param locales - As for {@link toLocaleDateString}.
   * @param options - The parts written and how.
   */
  toLocaleString(locales?: string | readonly string[], options?: Intl.DateTimeFormatOptions): string {
    return __dateToLocale(this.t, locales, options, "any");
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
    return __DAY_NAMES[p[3]] + ", " + __pad(p[2], 2) + " " + __MONTH_NAMES[p[1]] + " " + this.year(true) + " " + this.time(true) + " GMT";
  }
}
