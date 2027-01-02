// The parts of dates and how they are written, over the whole range.
const times = [0, -1, 1, 951782400000, 951868799999, 1709164800000, 4107542399999, -62167219200000, -62167219200001, 253402300799999, 253402300800000, -2208988800000, 8.64e15, -8.64e15, 1798934400123];
for (let i = 0; i < 40; i++) times.push(Math.floor((i - 20) * 1234567890123.7));
for (const t of times) {
  const d = new Date(t);
  const utc = [d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCDay(), d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds()];
  const local = [d.getFullYear(), d.getMonth(), d.getDate(), d.getDay(), d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds()];
  console.log(d.toISOString(), utc.join(), local.join() === utc.join(), JSON.stringify(d));
}
const none = new Date(NaN);
console.log(none.getFullYear(), none.getMonth(), none.getDate(), none.getDay(), none.getHours(), none.getUTCMilliseconds(), none.toJSON());
try {
  none.toISOString();
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
// A day ends at 24:00:00 and no later.
for (const s of [
  "2027-01-02T24:00:00Z", "2027-01-02T24:00:01Z", "2027-01-02T24:01:00Z", "2027-01-02T24:00:00.001Z", "2027-01-02T25:00:00Z",
  "2027-01-02T23:59:60Z", "2027-01-02T12:60:00Z", "2027-01-02 24:00:01Z", "Jan 2, 2027 24:00:01 UTC", "Jan 2, 2027 24:00 UTC", "2027-12-31T24:00:00.000+01:00",
]) console.log(s, Date.parse(s));
