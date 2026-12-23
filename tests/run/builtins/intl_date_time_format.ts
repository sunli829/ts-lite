// `Intl.DateTimeFormat`: always as `en-US` (locales ignored), in UTC.
const f = new Intl.DateTimeFormat("en-US", { year: "numeric", month: "long", day: "numeric" });
console.log(f.format(new Date(Date.UTC(2026, 11, 23))));
console.log(new Intl.DateTimeFormat("en-US").format(0));
const o = new Intl.DateTimeFormat().resolvedOptions();
console.log(o.locale, o.calendar, o.timeZone);
