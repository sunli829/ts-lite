//! Names: exported, qualified and computed ones.

use oxc_ast::ast as o;
use oxc_span::GetSpan;

use super::Lowerer;
use crate::ast::*;

/// `a.b.c` (identifiers only) as the dotted name `"a.b.c"`.
pub(super) fn dotted(e: &o::Expression<'_>) -> Option<String> {
    match e {
        o::Expression::Identifier(i) => Some(i.name.to_string()),
        o::Expression::StaticMemberExpression(m) if !m.optional => {
            Some(format!("{}.{}", dotted(&m.object)?, m.property.name))
        }
        _ => None,
    }
}

/// The member name of a well-known symbol (`Symbol.iterator` is
/// `@@iterator`, ...).
pub(super) fn well_known_symbol(m: &o::StaticMemberExpression<'_>) -> Option<&'static str> {
    if !matches!(&m.object, o::Expression::Identifier(i) if i.name == "Symbol") {
        return None;
    }
    Some(match m.property.name.as_str() {
        "iterator" => "@@iterator",
        "asyncIterator" => "@@asyncIterator",
        "dispose" => "@@dispose",
        "asyncDispose" => "@@asyncDispose",
        "toStringTag" => "@@toStringTag",
        "toPrimitive" => "@@toPrimitive",
        _ => return None,
    })
}

/// Whether `ns` is the namespace of a whole module (an imported file or an
/// ambient module), whose imports and exports are allowed.
pub(super) fn is_module_ns(ns: &str) -> bool {
    ns.starts_with("#m") && !ns.contains('.')
}

pub(super) fn dotted_type(n: &o::TSTypeName<'_>) -> Option<String> {
    match n {
        o::TSTypeName::IdentifierReference(i) => Some(i.name.to_string()),
        o::TSTypeName::QualifiedName(q) => {
            Some(format!("{}.{}", dotted_type(&q.left)?, q.right.name))
        }
        o::TSTypeName::ThisExpression(_) => None,
    }
}

pub(super) fn export_name(n: &o::ModuleExportName<'_>) -> Option<String> {
    match n {
        o::ModuleExportName::IdentifierName(i) => Some(i.name.to_string()),
        o::ModuleExportName::IdentifierReference(i) => Some(i.name.to_string()),
        o::ModuleExportName::StringLiteral(s) => s.value.as_str().map(str::to_string),
    }
}

pub(super) fn access(a: Option<o::TSAccessibility>) -> Access {
    match a {
        Some(o::TSAccessibility::Private) => Access::Private,
        Some(o::TSAccessibility::Protected) => Access::Protected,
        _ => Access::Public,
    }
}

impl Lowerer {
    /// Returns the property key name when it is statically known without
    /// emitting diagnostics; `None` for computed expressions.
    pub(super) fn static_property_key(&self, key: &o::PropertyKey<'_>) -> Option<Ident> {
        match key {
            o::PropertyKey::StaticIdentifier(id) => Some(self.ident(id.name.as_str(), id.span)),
            o::PropertyKey::PrivateIdentifier(id) => {
                Some(self.ident(&format!("#{}", id.name.as_str()), id.span))
            }
            o::PropertyKey::StaticMemberExpression(m) if well_known_symbol(m).is_some() => {
                Some(self.ident(well_known_symbol(m)?, m.span))
            }
            o::PropertyKey::StaticStringLiteral(s) | o::PropertyKey::StringLiteral(s) => {
                s.value.as_str().map(|v| self.ident(v, s.span))
            }
            o::PropertyKey::StaticNumericLiteral(n) | o::PropertyKey::NumericLiteral(n)
                if n.value.fract() == 0.0 && n.value.abs() < 1e21 =>
            {
                Some(self.ident(&format!("{}", n.value as i64), n.span))
            }
            _ => None,
        }
    }

    pub(super) fn property_key(&mut self, key: &o::PropertyKey<'_>) -> Option<Ident> {
        match key {
            o::PropertyKey::StaticIdentifier(id) => Some(self.ident(id.name.as_str(), id.span)),
            o::PropertyKey::PrivateIdentifier(id) => {
                Some(self.ident(&format!("#{}", id.name.as_str()), id.span))
            }
            // Well-known symbol member names: `[Symbol.iterator]`,
            // `[Symbol.asyncIterator]`, `[Symbol.dispose]`,
            // `[Symbol.asyncDispose]`, `[Symbol.toStringTag]`.
            o::PropertyKey::StaticMemberExpression(m) if well_known_symbol(m).is_some() => {
                Some(self.ident(well_known_symbol(m)?, m.span))
            }
            // `"a-b": v`, `["a"]: v`
            o::PropertyKey::StaticStringLiteral(s) | o::PropertyKey::StringLiteral(s) => {
                match s.value.as_str() {
                    Some(v) => Some(self.ident(v, s.span)),
                    None => {
                        self.not_implemented("member names with lone surrogates", s.span);
                        None
                    }
                }
            }
            // `1: v`: the canonical string form of the number.
            o::PropertyKey::StaticNumericLiteral(n) | o::PropertyKey::NumericLiteral(n)
                if n.value.fract() == 0.0 && n.value.abs() < 1e21 =>
            {
                Some(self.ident(&format!("{}", n.value as i64), n.span))
            }
            other => {
                self.not_implemented("computed or literal member names", other.span());
                None
            }
        }
    }
}
