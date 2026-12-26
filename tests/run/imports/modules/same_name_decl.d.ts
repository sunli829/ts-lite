// A type and a value of one name, declared (the value after the type).
export interface CurveModule {
  cubic: Curve;
  out(c: Curve): Curve;
}
export type Curve = "linear" | ((t: number) => number);
export declare const Curve: CurveModule;
