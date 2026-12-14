// A namespace with only types is not a value (TS2708).
export {};

namespace OnlyTypes {
  export interface T {
    a: number;
  }
}
const t = OnlyTypes;
