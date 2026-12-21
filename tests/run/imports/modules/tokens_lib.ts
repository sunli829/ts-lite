// The tokens an app declares (see module_augmentation.ts).
export interface Tokens {}
export function tokenNames(t: Tokens): string[] {
  return Object.keys(t);
}
