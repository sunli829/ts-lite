//! How the compiler names the members of classes and objects that are more
//! than a field or a method. Every stage reads these names: the parser makes
//! the accessors', the type checker the others, and the runtime looks
//! members up by them.
//!
//! - `get#x`, `set#x`: the accessors of property `x`, methods of a class;
//! - `m#fn`: the field with the function of method `m` of an object literal
//!   (`get#x#fn` for an accessor);
//! - `x#cap`: the field with variable `x` captured by a local class;
//! - `#x`: a private field, or one the compiler adds ([`CALL_MEMBER`]).

/// The call signature of an interface, and the field with the function of
/// an object that can be called.
pub const CALL_MEMBER: &str = "#call";

const GETTER: &str = "get#";
const SETTER: &str = "set#";
const METHOD: &str = "#fn";
const CAPTURED: &str = "#cap";

/// The getter of property `name`.
pub fn getter(name: &str) -> String {
    format!("{GETTER}{name}")
}

/// The setter of property `name`.
pub fn setter(name: &str) -> String {
    format!("{SETTER}{name}")
}

/// The field with the function of method (or accessor) `name` of an object
/// literal.
pub fn method_field(name: &str) -> String {
    format!("{name}{METHOD}")
}

/// The field with captured variable `name`.
pub fn captured_field(name: &str) -> String {
    format!("{name}{CAPTURED}")
}

/// What a member's name says.
pub trait MemberName {
    /// The property this is the getter of.
    fn getter_of(&self) -> Option<&str>;
    /// The property this is the setter of.
    fn setter_of(&self) -> Option<&str>;
    /// The method (or accessor) of an object literal this field has the
    /// function of.
    fn method_of(&self) -> Option<&str>;
    /// Whether this field has a captured variable.
    fn is_captured(&self) -> bool;

    /// The property this is an accessor of.
    fn accessor_of(&self) -> Option<&str> {
        self.getter_of().or_else(|| self.setter_of())
    }
    fn is_getter(&self) -> bool {
        self.getter_of().is_some()
    }
    fn is_setter(&self) -> bool {
        self.setter_of().is_some()
    }
    fn is_accessor(&self) -> bool {
        self.accessor_of().is_some()
    }
    /// Whether this field holds what the compiler put there when the object
    /// was made: the function of a method or an accessor of an object
    /// literal, a variable captured by a local class. No code names it.
    fn is_compiler_field(&self) -> bool {
        self.method_of().is_some() || self.is_captured()
    }
}

impl MemberName for str {
    fn getter_of(&self) -> Option<&str> {
        self.strip_prefix(GETTER)
    }

    fn setter_of(&self) -> Option<&str> {
        self.strip_prefix(SETTER)
    }

    fn method_of(&self) -> Option<&str> {
        self.strip_suffix(METHOD)
    }

    fn is_captured(&self) -> bool {
        self.ends_with(CAPTURED)
    }
}

/// Whether a class field is not a property of the object (not listed by
/// `Object.keys`, `JSON.stringify`, `console.log`): a private field, or one
/// the compiler adds.
pub fn is_hidden_field(name: &str) -> bool {
    name.starts_with('#') || name.is_compiler_field()
}
