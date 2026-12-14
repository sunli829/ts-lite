//! Data model for extracted TypeScript API documentation.

/// High-level category for grouping modules in the navigation sidebar and
/// landing page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModuleCategory {
    /// Built-in global declarations (`prelude/*.ts`), merged into one pinned
    /// `Globals` module.
    Globals,
    /// User project TypeScript files.
    Project,
    /// Standard library virtual modules and extensions.
    Stdlib,
}

impl ModuleCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Globals => "Globals",
            Self::Project => "Project",
            Self::Stdlib => "Standard Library",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Globals => "globals",
            Self::Project => "project",
            Self::Stdlib => "stdlib",
        }
    }
}

/// Built-in color themes supported by the generated HTML site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Auto,
    Light,
    Dark,
    TokyoNight,
    Solarized,
    Forest,
}

impl Theme {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "auto" | "system" => Some(Self::Auto),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "tokyo-night" | "tokyonight" | "tokyo" => Some(Self::TokyoNight),
            "solarized" => Some(Self::Solarized),
            "forest" => Some(Self::Forest),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::TokyoNight => "tokyo-night",
            Self::Solarized => "solarized",
            Self::Forest => "forest",
        }
    }
}

/// One TypeScript source input to document.
#[derive(Debug, Clone)]
pub struct ModuleInput {
    /// Display name (e.g. `"fs"`, `"src/router.ts"`, `"Globals"`).
    pub name: String,
    /// Category for sidebar grouping.
    pub category: ModuleCategory,
    /// TypeScript source text.
    pub source: String,
    /// Optional source file label for display.
    pub source_label: Option<String>,
    /// When `true`, include top-level declarations even without `export` (used
    /// for `prelude/*.ts` and entry scripts without exports).
    pub include_unexported: bool,
}

/// Site-wide configuration for HTML generation.
#[derive(Debug, Clone)]
pub struct DocConfig {
    /// Site title shown in the header and `<title>`.
    pub title: String,
    /// Optional subtitle / description for the landing page.
    pub description: Option<String>,
    /// Default theme applied on first load (`auto`, `light`, `dark`,
    /// `tokyo-night`, `solarized`, `forest`).
    pub default_theme: Theme,
    /// Optional extra CSS appended to `assets/style.css`.
    pub custom_css: Option<String>,
}

impl Default for DocConfig {
    fn default() -> Self {
        Self {
            title: "ts-lite API Documentation".to_string(),
            description: None,
            default_theme: Theme::Auto,
            custom_css: None,
        }
    }
}

/// Complete extracted documentation site.
#[derive(Debug, Clone)]
pub struct DocSite {
    pub config: DocConfig,
    pub modules: Vec<DocModule>,
}

/// Extracted documentation for a single TypeScript module.
#[derive(Debug, Clone)]
pub struct DocModule {
    /// Display name (`fs`, `src/math.ts`, `Globals`).
    pub name: String,
    /// URL-safe filename stem (unique across the site).
    pub slug: String,
    /// Sidebar group.
    pub category: ModuleCategory,
    /// Optional source path label.
    pub source_label: Option<String>,
    /// Module-level TSDoc comment (if present).
    pub doc: Option<DocComment>,
    /// Publicly documented declarations in this module.
    pub items: Vec<DocItem>,
    /// Public re-exports (`export { ... } from "..."`, `export * from "..."`).
    pub reexports: Vec<DocReExport>,
}

/// A re-export statement in a module.
#[derive(Debug, Clone)]
pub struct DocReExport {
    pub names: Vec<(String, Option<String>)>,
    pub from: String,
    pub wildcard: bool,
    pub namespace_as: Option<String>,
}

/// Kind of top-level (or namespace-level) documented symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocKind {
    Class,
    Interface,
    Function,
    TypeAlias,
    Enum,
    Namespace,
    Variable,
}

impl DocKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Function => "function",
            Self::TypeAlias => "type",
            Self::Enum => "enum",
            Self::Namespace => "namespace",
            Self::Variable => "const",
        }
    }

    pub fn plural(self) -> &'static str {
        match self {
            Self::Class => "Classes",
            Self::Interface => "Interfaces",
            Self::Function => "Functions",
            Self::TypeAlias => "Type Aliases",
            Self::Enum => "Enums",
            Self::Namespace => "Namespaces",
            Self::Variable => "Constants & Variables",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Class => "badge-class",
            Self::Interface => "badge-interface",
            Self::Function => "badge-function",
            Self::TypeAlias => "badge-type",
            Self::Enum => "badge-enum",
            Self::Namespace => "badge-namespace",
            Self::Variable => "badge-var",
        }
    }
}

/// A documented declaration (class, interface, function, type alias, enum,
/// namespace, or variable).
#[derive(Debug, Clone)]
pub struct DocItem {
    pub name: String,
    pub anchor: String,
    pub kind: DocKind,
    pub is_default_export: bool,
    pub is_abstract: bool,
    pub is_async: bool,
    pub is_generator: bool,
    pub is_readonly: bool,
    pub is_const_enum: bool,
    /// Full primary declaration signature (e.g. `class Map<K, V>` or `type
    /// Foo<T> = ...`).
    pub signature: String,
    /// Additional overload signatures (for overloaded functions).
    pub overloads: Vec<DocOverload>,
    /// Heritage clauses (`extends Foo`, `implements Bar, Baz`).
    pub heritage: Vec<String>,
    /// Parsed TSDoc comment.
    pub doc: Option<DocComment>,
    /// Class / interface members.
    pub members: Vec<DocMember>,
    /// Enum members.
    pub enum_members: Vec<DocEnumMember>,
    /// Nested declarations (for namespaces).
    pub children: Vec<DocItem>,
    /// 1-based line number in the module source.
    pub line: usize,
}

/// One overload signature of a function or method.
#[derive(Debug, Clone)]
pub struct DocOverload {
    pub signature: String,
    pub doc: Option<DocComment>,
}

/// Kind of member inside a class or interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocMemberKind {
    Constructor,
    Property,
    Getter,
    Setter,
    Method,
    CallSignature,
    ConstructSignature,
    IndexSignature,
}

impl DocMemberKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Constructor => "constructor",
            Self::Property => "property",
            Self::Getter => "get",
            Self::Setter => "set",
            Self::Method => "method",
            Self::CallSignature => "call",
            Self::ConstructSignature => "new",
            Self::IndexSignature => "index",
        }
    }
}

/// A public/protected member of a class or interface.
#[derive(Debug, Clone)]
pub struct DocMember {
    pub name: String,
    pub anchor: String,
    pub kind: DocMemberKind,
    pub is_static: bool,
    pub is_readonly: bool,
    pub is_optional: bool,
    pub is_abstract: bool,
    pub is_protected: bool,
    pub is_async: bool,
    pub is_generator: bool,
    pub signature: String,
    pub overloads: Vec<DocOverload>,
    pub doc: Option<DocComment>,
    pub line: usize,
}

/// A member of an `enum`.
#[derive(Debug, Clone)]
pub struct DocEnumMember {
    pub name: String,
    pub value: Option<String>,
    pub doc: Option<DocComment>,
}

/// Structured representation of a parsed TSDoc / JSDoc `/** ... */` comment.
#[derive(Debug, Clone, Default)]
pub struct DocComment {
    /// Leading summary markdown (before any block tag).
    pub summary: String,
    /// Optional `@remarks` markdown sections.
    pub remarks: Vec<String>,
    /// `@template` / `@typeParam` entries.
    pub type_params: Vec<DocTagParam>,
    /// `@param` entries.
    pub params: Vec<DocTagParam>,
    /// `@returns` / `@return` description.
    pub returns: Option<String>,
    /// `@throws` / `@exception` entries.
    pub throws: Vec<String>,
    /// `@example` code or markdown blocks.
    pub examples: Vec<String>,
    /// `@deprecated` message (Some("") if bare `@deprecated`).
    pub deprecated: Option<String>,
    /// `@default` / `@defaultValue` text.
    pub default_value: Option<String>,
    /// `@see` references.
    pub see_also: Vec<String>,
    /// `@since` version tag.
    pub since: Option<String>,
    /// Whether `@internal` or `@private` was present.
    pub is_internal: bool,
    /// Whether `@module` tag was present (with optional module description).
    pub is_module: bool,
}

impl DocComment {
    pub fn is_empty(&self) -> bool {
        self.summary.is_empty()
            && self.remarks.is_empty()
            && self.type_params.is_empty()
            && self.params.is_empty()
            && self.returns.is_none()
            && self.throws.is_empty()
            && self.examples.is_empty()
            && self.deprecated.is_none()
            && self.default_value.is_none()
            && self.see_also.is_empty()
            && self.since.is_none()
    }

    /// Plain-text first sentence/line suitable for search snippets and overview
    /// cards.
    pub fn brief(&self) -> String {
        let first = self
            .summary
            .split("\n\n")
            .next()
            .unwrap_or("")
            .lines()
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ");
        let clean = first.replace('`', "");
        if clean.chars().count() > 160 {
            let s: String = clean.chars().take(157).collect();
            format!("{s}...")
        } else {
            clean
        }
    }
}

/// A `@param` or `@template` tag entry.
#[derive(Debug, Clone)]
pub struct DocTagParam {
    pub name: String,
    pub description: String,
}
