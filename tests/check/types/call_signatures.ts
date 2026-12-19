// Call signatures with other members (functions with properties, overloaded
// function types) are not supported yet; a call signature needs a return type.
interface Hybrid { (x: number): number; tag: string }
interface Over { (x: number): number; (x: string): string }
interface NoRet { (x: number) }
