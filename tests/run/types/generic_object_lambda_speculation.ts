// A lambda tried speculatively (its parameter without a type) is not
// compiled: eager native compilation used to fail on it.
type Size = "small" | "default" | "large";
function seg<T>(props: { value: T; onChange: (value: T) => void }): T {
  props.onChange(props.value);
  return props.value;
}
let current: Size = "default";
function setSize(s: Size): void {
  current = s;
}
console.log(seg({ value: current, onChange: (value) => { setSize(value); } }));
