//! TypeScript API documentation extractor and static HTML generator (`tsl
//! doc`).
//!
//! Extracts declarations and TSDoc / JSDoc comments (`/** ... */`) exclusively
//! from TypeScript source files (user projects, standard library virtual
//! modules, and built-in prelude globals) and renders a self-contained, themed,
//! searchable static HTML site.

mod assets;
mod extract;
mod model;
mod render;
mod tsdoc;

use std::collections::HashSet;

use extract::{extract_module, slugify};
pub use model::{
    DocComment, DocConfig, DocEnumMember, DocItem, DocKind, DocMember, DocMemberKind, DocModule,
    DocOverload, DocReExport, DocSite, DocTagParam, ModuleCategory, ModuleInput, Theme,
};
pub use render::write_html_site;
pub use tsdoc::parse_tsdoc;

/// Extracts documentation from `inputs` and produces a [`DocSite`].
pub fn generate_docs(config: DocConfig, inputs: &[ModuleInput]) -> DocSite {
    let mut used_slugs = HashSet::new();
    let mut modules = Vec::with_capacity(inputs.len());
    let mut global_items = Vec::new();
    let mut global_reexports = Vec::new();

    for input in inputs {
        if input.category == ModuleCategory::Globals {
            let extracted = extract_module(input, "globals".to_string());
            global_items.extend(extracted.items);
            global_reexports.extend(extracted.reexports);
            continue;
        }
        let cat_slug = input.category.slug();
        let raw_slug = if input
            .name
            .to_ascii_lowercase()
            .starts_with(&format!("{cat_slug}/"))
        {
            slugify(&input.name)
        } else {
            slugify(&format!("{cat_slug}-{}", input.name))
        };
        let mut slug = if raw_slug.is_empty() {
            "module".to_string()
        } else {
            raw_slug
        };
        let mut n = 2usize;
        while !used_slugs.insert(slug.clone()) {
            slug = format!("{}-{n}", slugify(&input.name));
            n += 1;
        }
        let m = extract_module(input, slug);
        modules.push(m);
    }

    if !global_items.is_empty() {
        global_items.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
        // Ensure unique anchors across merged prelude files.
        let mut seen_anchors = HashSet::new();
        for item in &mut global_items {
            if !seen_anchors.insert(item.anchor.clone()) {
                let base = item.anchor.clone();
                let mut n = 2usize;
                while !seen_anchors.insert(format!("{base}-{n}")) {
                    n += 1;
                }
                item.anchor = format!("{base}-{n}");
            }
        }
        used_slugs.insert("globals".to_string());
        modules.push(DocModule {
            name: "Globals".to_string(),
            slug: "globals".to_string(),
            category: ModuleCategory::Globals,
            source_label: Some("built-in globals".to_string()),
            doc: Some(DocComment {
                summary: "Built-in global classes, interfaces, functions, and types available in every ts-lite module without importing.".to_string(),
                ..DocComment::default()
            }),
            items: global_items,
            reexports: global_reexports,
        });
    }

    // Sort modules within each category alphabetically for deterministic
    // navigation.
    modules.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| a.name.cmp(&b.name))
    });

    DocSite { config, modules }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tsdoc_tags_and_examples() {
        let raw = r#"/**
         * Computes the sum of two numbers.
         *
         * @remarks
         * Handles floating-point values directly.
         *
         * @template T - Numeric subtype.
         * @param a - First operand.
         * @param b - Second operand.
         * @returns The sum of `a` and `b`.
         * @throws RangeError when overflow occurs.
         * @example
         * ```ts
         * const total = add(1, 2);
         * ```
         * @deprecated Use `sum` instead.
         * @since 0.1.0
         */"#;
        let doc = parse_tsdoc(raw);
        assert_eq!(doc.summary, "Computes the sum of two numbers.");
        assert_eq!(doc.remarks, vec!["Handles floating-point values directly."]);
        assert_eq!(doc.type_params.len(), 1);
        assert_eq!(doc.type_params[0].name, "T");
        assert_eq!(doc.params.len(), 2);
        assert_eq!(doc.params[0].name, "a");
        assert_eq!(doc.params[1].description, "Second operand.");
        assert_eq!(doc.returns.as_deref(), Some("The sum of `a` and `b`."));
        assert_eq!(doc.throws, vec!["RangeError when overflow occurs."]);
        assert_eq!(doc.examples.len(), 1);
        assert_eq!(doc.deprecated.as_deref(), Some("Use `sum` instead."));
        assert_eq!(doc.since.as_deref(), Some("0.1.0"));
    }

    #[test]
    fn extracts_classes_overloads_and_filters_internals() {
        let src = r#"
/**
 * Math utilities module.
 * @module
 */

/** Internal helper skipped because of __ prefix. */
export function __secret(): void {}

/**
 * Marked internal via tag.
 * @internal
 */
export function hiddenHelper(): void {}

/** Adds two numbers. */
export function add(a: number, b: number): number;
/** Concatenates two strings. */
export function add(a: string, b: string): string;
export function add(a: number | string, b: number | string): number | string {
  return (a as any) + (b as any);
}

/** A 2D point. */
export class Point {
  private secret: number = 0;
  /** X coordinate. */
  readonly x: number;
  constructor(x: number, public readonly y: number) {
    this.x = x;
  }
  /** Distance from origin. */
  length(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y);
  }
  /** Origin point. */
  static origin(): Point {
    return new Point(0, 0);
  }
}

/** Color choices. */
export enum Color {
  /** Pure red. */
  Red = 1,
  Blue = 2,
}
"#;
        let site = generate_docs(
            DocConfig::default(),
            &[ModuleInput {
                name: "math".into(),
                category: ModuleCategory::Project,
                source: src.into(),
                source_label: Some("src/math.ts".into()),
                include_unexported: false,
            }],
        );
        assert_eq!(site.modules.len(), 1);
        let m = &site.modules[0];
        assert_eq!(
            m.doc.as_ref().map(|d| d.summary.as_str()),
            Some("Math utilities module.")
        );
        let names: Vec<&str> = m.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["add", "Point", "Color"]);

        let add = &m.items[0];
        assert_eq!(add.kind, DocKind::Function);
        assert_eq!(add.overloads.len(), 1);

        let pt = &m.items[1];
        assert_eq!(pt.kind, DocKind::Class);
        let mnames: Vec<&str> = pt.members.iter().map(|mm| mm.name.as_str()).collect();
        assert!(!mnames.contains(&"secret"));
        assert!(mnames.contains(&"x"));
        assert!(mnames.contains(&"y"));
        assert!(mnames.contains(&"constructor"));
        assert!(mnames.contains(&"length"));
        assert!(mnames.contains(&"origin"));

        let col = &m.items[2];
        assert_eq!(col.enum_members.len(), 2);
        assert_eq!(col.enum_members[0].value.as_deref(), Some("1"));
    }

    #[test]
    fn renders_html_site_with_themes_and_search_index() {
        let dir = std::env::temp_dir().join(format!(
            "tsl_doc_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let site = generate_docs(
            DocConfig {
                title: "Demo API".into(),
                description: Some("Demo docs".into()),
                default_theme: Theme::TokyoNight,
                custom_css: Some(".custom-marker { color: red; }".into()),
            },
            &[ModuleInput {
                name: "demo".into(),
                category: ModuleCategory::Stdlib,
                source: "/** Greets a user.\n * @param name - User name.\n * @returns Greeting.\n */\nexport function greet(name: string): string { return 'hi ' + name; }".into(),
                source_label: None,
                include_unexported: false,
            }],
        );
        write_html_site(&site, &dir).unwrap();
        let index = std::fs::read_to_string(dir.join("index.html")).unwrap();
        assert!(index.contains("Demo API"));
        assert!(index.contains("data-default-theme=\"tokyo-night\""));
        let css = std::fs::read_to_string(dir.join("assets/style.css")).unwrap();
        assert!(css.contains(".custom-marker"));
        assert!(css.contains("[data-theme=\"tokyo-night\"]"));
        assert!(css.contains("[data-theme=\"solarized\"]"));
        assert!(css.contains("[data-theme=\"forest\"]"));
        let search = std::fs::read_to_string(dir.join("assets/search-index.js")).unwrap();
        assert!(search.contains("greet"));
        let mod_html = std::fs::read_to_string(dir.join("modules/stdlib-demo.html")).unwrap();
        assert!(mod_html.contains("Greets a user."));
        assert!(mod_html.contains("User name."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renames_aliased_exports_and_hides_undocumented_underscore_methods() {
        let src = r#"
/** Schedules an interval. */
function _setInterval(cb: () => void, ms?: number): number {
  return 0;
}

export { _setInterval as setInterval };

/** Example stream-like class. */
export class StreamLike {
  _internalHelper(): void {}

  /** Subclass hook for custom streams. */
  _write(chunk: string): void {}

  /** Public method. */
  write(chunk: string): void {}
}
"#;
        let site = generate_docs(
            DocConfig::default(),
            &[ModuleInput {
                name: "timers".into(),
                category: ModuleCategory::Stdlib,
                source: src.into(),
                source_label: None,
                include_unexported: false,
            }],
        );
        let m = &site.modules[0];
        let names: Vec<&str> = m.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["setInterval", "StreamLike"]);
        assert_eq!(
            m.items[0].signature,
            "function setInterval(cb: () => void, ms?: number): number"
        );
        assert_eq!(m.items[0].anchor, "setinterval");

        let cls = &m.items[1];
        let mnames: Vec<&str> = cls.members.iter().map(|mm| mm.name.as_str()).collect();
        assert_eq!(mnames, vec!["_write", "write"]);
    }
}
