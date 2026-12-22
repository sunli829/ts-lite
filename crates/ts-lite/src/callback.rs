//! TypeScript values held and called by Rust: function values ([`TsFunc`])
//! and [`Root`] handles that keep objects alive across calls (design doc
//! 6.3, 6.4).

use tsl_interp::SharedPins;
use tsl_runtime::{Heap, Raw};

use crate::{Args, HostCx, HostError, HostRef, Result, Ret, TsValue, Type, Vm};

/// A TypeScript function value of type `(A...) => R`, received by a host
/// function. It can be called during that call ([`TsFunc::call`]); to keep
/// it for later, wrap it in a [`Root`].
///
/// ```
/// use ts_lite::{HostCx, HostError, HostModule, TsFunc, Vm};
///
/// let mut vm = Vm::new();
/// vm.register_module(HostModule::new("host:iter").func(
///     "sumBy",
///     |cx: &mut HostCx, xs: Vec<i32>, f: TsFunc<(i32,), i32>| -> Result<i32, HostError> {
///         let mut total = 0;
///         for x in xs {
///             total += f.call(cx, (x,))?;
///         }
///         Ok(total)
///     },
/// ))
/// .unwrap();
/// vm.load(
///     "iter.ts",
///     r#"
/// import { sumBy } from "host:iter";
/// export function run(): number { return sumBy([1, 2, 3], (x: number): number => x * 10); }
/// "#,
/// )
/// .unwrap();
/// let run = vm.get_func::<(), i32>("run").unwrap();
/// assert_eq!(run.call(&mut vm, ()).unwrap(), 60);
/// ```
pub struct TsFunc<A, R> {
    raw: Raw,
    _t: std::marker::PhantomData<Signature<A, R>>,
}

/// Marks the signature of a [`TsFunc`] (not `Send`: the value belongs to
/// its VM's thread).
type Signature<A, R> = (*const A, fn() -> R);

impl<A, R> Clone for TsFunc<A, R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A, R> Copy for TsFunc<A, R> {}

impl<A: Args, R: Ret> TsFunc<A, R> {
    /// Calls the function from inside the host function that received it
    /// (or from a [`Root`]'s value while the VM runs the host function).
    /// An error thrown by the function is returned.
    pub fn call(&self, cx: &mut HostCx<'_>, args: A) -> std::result::Result<R, HostError> {
        let raws = args.to_raws(cx.heap());
        match cx.call(self.raw, &raws) {
            Ok(r) => Ok(R::from_raw(Some(r))),
            Err(e) => Err(HostError(e)),
        }
    }
}

impl<A: Args, R: Ret> TsValue for TsFunc<A, R> {
    fn ts_type() -> Type {
        Type::func(A::types(), R::ts_type())
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self.raw
    }

    fn from_raw(raw: Raw) -> Self {
        Self {
            raw,
            _t: std::marker::PhantomData,
        }
    }
}

/// Values that refer to a VM object and can be kept with a [`Root`].
pub trait GcRef: TsValue {
    fn raw(&self) -> Raw;
}

impl<A: Args, R: Ret> GcRef for TsFunc<A, R> {
    fn raw(&self) -> Raw {
        self.raw
    }
}

impl<T: 'static> GcRef for HostRef<T> {
    fn raw(&self) -> Raw {
        self.raw_value()
    }
}

/// Keeps a VM object alive until dropped, so that Rust can hold it across
/// calls (for example a callback registered by TypeScript code).
pub struct Root<T: GcRef> {
    pins: SharedPins,
    slot: u32,
    _t: std::marker::PhantomData<*const T>,
}

impl<T: GcRef> Root<T> {
    /// Pins `value` during a host call.
    pub fn new(cx: &mut HostCx<'_>, value: &T) -> Self {
        let pins = cx.pins();
        let slot = pins.lock().expect("pins").pin(value.raw());
        Self {
            pins,
            slot,
            _t: std::marker::PhantomData,
        }
    }

    /// The pinned value (valid while the root exists).
    pub fn get(&self) -> T {
        T::from_raw(self.pins.lock().expect("pins").get(self.slot))
    }
}

impl<T: GcRef> Drop for Root<T> {
    fn drop(&mut self) {
        if let Ok(mut pins) = self.pins.lock() {
            pins.unpin(self.slot);
        }
    }
}

impl<A: Args, R: Ret> Root<TsFunc<A, R>> {
    /// Calls the function from outside the VM (not from a host function;
    /// use [`TsFunc::call`] there).
    pub fn call(&self, vm: &mut Vm, args: A) -> Result<R> {
        let closure = self.get().raw;
        let machine = vm.machine_mut()?;
        let raws = args.to_raws(machine.heap());
        let r = machine.call_closure(closure, &raws)?;
        Ok(R::from_raw(r))
    }
}
