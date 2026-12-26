function handle(line: string): string {
  let event;
  try { event = JSON.parse(line); } catch { return "bad"; }
  return event.type === "result" ? String(event.result ?? "") : "other";
}
console.log(handle('{"type":"result","result":"ok"}'), handle("{"));
