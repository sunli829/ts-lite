interface Spec<T> {
  value: T;
}
export interface Platform {
  select<T>(spec: Spec<T>): T;
}
class Impl implements Platform {
  select<T>(spec: Spec<T>): T {
    return spec.value;
  }
}
export const platform: Platform = new Impl();
