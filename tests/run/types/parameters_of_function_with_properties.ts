// `Parameters` / `ReturnType` of a function with properties (an
// interface with a call signature and properties): those of its
// function, as in TypeScript.
interface WebViewFn {
  (props: { url: string; zoom?: number }): string;
  version(): string;
}
function make(): WebViewFn {
  const f = (props: { url: string; zoom?: number }): string => props.url + "@" + (props.zoom ?? 1);
  f.version = (): string => "1.0";
  return f;
}
const WebView = make();
type P = Parameters<typeof WebView>[0];
type R = ReturnType<typeof WebView>;
const p: P = { url: "a", zoom: 2 };
const r: R = WebView(p);
console.log(r, WebView.version());
// The intersection form (a host module's component with its functions):
// checked only.
interface Module {
  reload(): void;
}
type View = ((props: { url: string }) => number) & Module;
function open(view: View): ReturnType<View> {
  const props: Parameters<typeof view>[0] = { url: "b" };
  view.reload();
  return view(props);
}
console.log(typeof open);
