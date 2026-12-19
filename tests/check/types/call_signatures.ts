// Overloaded function types (several call signatures) are not supported
// yet; a call signature needs a return type. (A call signature with other
// members is a function with properties: see fn_with_properties.ts.)
interface Hybrid { (x: number): number; tag: string }
interface Over { (x: number): number; (x: string): string }
interface NoRet { (x: number) }
