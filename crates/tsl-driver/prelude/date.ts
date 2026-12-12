/**
 * Built-in {@link Date} class representing a point in time as milliseconds
 * since the Unix epoch (`1970-01-01T00:00:00.000Z`), or `NaN` for an invalid
 * date.
 *
 * Because ts-lite does not bundle a local time zone database, local time is
 * always UTC: `getHours()` equals `getUTCHours()` and `getTimezoneOffset()`
 * returns `0` for valid dates.
 *
 * @example
 * ```ts
 * const d = new Date("2026-12-10T08:30:00.000Z");
 * console.log(d.getUTCFullYear(), d.toISOString());
 * ```
 *
 * @module
 */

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
 * All local-time getters and setters operate in UTC in ts-lite.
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
   * @param value - Epoch milliseconds, an ISO 8601 date string, or the year component when `month` is provided.
   * @param month - Zero-based month (`0` = January through `11` = December).
   * @param day - Day of the month (`1..31`, defaults to `1`).
   * @param hours - Hours (`0..23`, defaults to `0`).
   * @param minutes - Minutes (`0..59`, defaults to `0`).
   * @param seconds - Seconds (`0..59`, defaults to `0`).
   * @param ms - Milliseconds (`0..999`, defaults to `0`).
   */
  constructor(
    value?: number | string,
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
   */
  static now(): number {
    return __dateNow();
  }
  /**
   * Parses an ISO 8601 date/time string (`YYYY`, `YYYY-MM`, or `YYYY-MM-DD`,
   * optionally followed by `THH:mm[:ss[.sss]]` and `Z` or `±HH:mm`, with
   * optional expanded years `±YYYYYY`) into epoch milliseconds.
   *
   * @param s - ISO 8601 date string to parse.
   * @returns Milliseconds since the Unix epoch, or `NaN` if `s` cannot be parsed.
   */
  static parse(s: string): number {
    return __parseDate(s);
  }
  /**
   * Computes epoch milliseconds from UTC date and time components.
   *
   * Years in `0..99` are interpreted as `1900..1999`. Out-of-range component
   * values roll over naturally.
   *
   * @param year - Year component (values `0..99` map to `1900..1999`).
   * @param month - Zero-based month (`0..11`, defaults to `0`).
   * @param day - Day of the month (`1..31`, defaults to `1`).
   * @param hours - Hours (`0..23`, defaults to `0`).
   * @param minutes - Minutes (`0..59`, defaults to `0`).
   * @param seconds - Seconds (`0..59`, defaults to `0`).
   * @param ms - Milliseconds (`0..999`, defaults to `0`).
   * @returns Milliseconds since the Unix epoch, or `NaN` if any argument is non-finite or out of range.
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
   * Sets the date's timestamp to `t` milliseconds since the Unix epoch.
   *
   * @param t - New epoch timestamp in milliseconds.
   * @returns The clipped timestamp, or `NaN` if out of the valid date range.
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
   * Sets the full year (and optionally month and day) for this date.
   *
   * @param year - Full year value.
   * @param month - Optional zero-based month (`0..11`).
   * @param day - Optional day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setFullYear(year: number, month?: number, day?: number): number {
    return this.set(0, year, month, day);
  }
  /**
   * Sets the zero-based month (and optionally day of the month) for this date.
   *
   * @param month - Zero-based month (`0..11`).
   * @param day - Optional day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setMonth(month: number, day?: number): number {
    return this.set(1, month, day);
  }
  /**
   * Sets the day of the month for this date.
   *
   * @param day - Day of the month (`1..31`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
   */
  setDate(day: number): number {
    return this.set(2, day);
  }
  /**
   * Sets the hours (and optionally minutes, seconds, and milliseconds) for this
   * date.
   *
   * @param hours - Hours (`0..23`).
   * @param minutes - Optional minutes (`0..59`).
   * @param seconds - Optional seconds (`0..59`).
   * @param ms - Optional milliseconds (`0..999`).
   * @returns The updated timestamp in milliseconds, or `NaN`.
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
   * @returns ISO 8601 formatted UTC timestamp string.
   * @throws {RangeError} If this date represents an invalid time value (`NaN`).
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
   * @returns The {@link toISOString} result, or `null` if the date is invalid.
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
   */
  toString(): string {
    if (isNaN(this.t)) {
      return "Invalid Date";
    }
    return this.toDateString() + " " + this.toTimeString();
  }
  /**
   * Formats the date in RFC 7231 / UTC format (e.g.
   * `"Thu, 10 Dec 2026 08:30:00 GMT"`), or `"Invalid Date"` if invalid.
   *
   * @returns UTC formatted date-time string.
   */
  toUTCString(): string {
    if (isNaN(this.t)) {
      return "Invalid Date";
    }
    const p = __civil(this.t);
    return __DAY_NAMES[p[3]] + ", " + __pad(p[2], 2) + " " + __MONTH_NAMES[p[1]] + " " + this.year() + " " + this.time() + " GMT";
  }
}
