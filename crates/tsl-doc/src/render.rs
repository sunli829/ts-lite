//! Static HTML site renderer for `tsl-doc`.

use std::{collections::HashMap, fs, io, path::Path};

use crate::{
    assets::{APP_JS, STYLE_CSS},
    model::{
        DocComment, DocItem, DocKind, DocMember, DocMemberKind, DocModule, DocSite, ModuleCategory,
    },
    tsdoc::{escape_html, highlight_ts_with_links, render_example, render_inline, render_markdown},
};

/// Writes the complete static HTML documentation site to `out_dir`.
pub fn write_html_site(site: &DocSite, out_dir: &Path) -> io::Result<()> {
    let modules_dir = out_dir.join("modules");
    let assets_dir = out_dir.join("assets");
    fs::create_dir_all(&modules_dir)?;
    fs::create_dir_all(&assets_dir)?;

    // Write CSS (with optional custom CSS appended)
    let mut css = STYLE_CSS.to_string();
    if let Some(custom) = &site.config.custom_css {
        css.push_str("\n/* Custom CSS */\n");
        css.push_str(custom);
        css.push('\n');
    }
    fs::write(assets_dir.join("style.css"), css)?;
    fs::write(assets_dir.join("app.js"), APP_JS)?;
    fs::write(
        assets_dir.join("search-index.js"),
        build_search_index_js(site),
    )?;

    // Build global symbol -> relative URL map for cross-linking
    let root_links = build_symbol_links(site, "");
    let mod_links = build_symbol_links(site, "../");

    // Landing page
    let index_html = render_index_page(site, &root_links);
    fs::write(out_dir.join("index.html"), index_html)?;

    // Module pages
    for module in &site.modules {
        let mut local_links = mod_links.clone();
        for item in &module.items {
            local_links.insert(item.name.clone(), format!("#{}", item.anchor));
        }
        let html = render_module_page(site, module, &local_links);
        fs::write(modules_dir.join(format!("{}.html", module.slug)), html)?;
    }

    Ok(())
}

fn build_symbol_links(site: &DocSite, root_prefix: &str) -> HashMap<String, String> {
    let mut links = HashMap::new();
    // Insert modules first, then items (preferring Project > Stdlib > Globals
    // on name collision).
    for cat in [
        ModuleCategory::Globals,
        ModuleCategory::Stdlib,
        ModuleCategory::Project,
    ] {
        for m in site.modules.iter().filter(|m| m.category == cat) {
            let page = format!("{root_prefix}modules/{}.html", m.slug);
            links.insert(m.name.clone(), page.clone());
            for item in &m.items {
                let href = format!("{page}#{}", item.anchor);
                links.insert(item.name.clone(), href.clone());
                links.insert(format!("{}.{}", m.name, item.name), href);
                for mem in &item.members {
                    links.insert(
                        format!("{}.{}", item.name, mem.name),
                        format!("{page}#{}", mem.anchor),
                    );
                }
            }
        }
    }
    links
}

fn render_shell_start(
    site: &DocSite,
    page_title: &str,
    root_prefix: &str,
    active_slug: Option<&str>,
    has_toc: bool,
    is_shell: bool,
) -> String {
    let mut h = String::with_capacity(4096);
    h.push_str("<!DOCTYPE html>\n<html lang=\"en\" data-default-theme=\"");
    h.push_str(site.config.default_theme.as_str());
    h.push_str("\" data-root-prefix=\"");
    h.push_str(root_prefix);
    if is_shell {
        h.push_str("\" data-shell=\"1");
    } else if let Some(slug) = active_slug {
        h.push_str("\" data-module-slug=\"");
        h.push_str(&escape_html(slug));
    }
    h.push_str("\">\n<head>\n  <meta charset=\"utf-8\">\n  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n  <title>");
    h.push_str(&escape_html(page_title));
    h.push_str("</title>\n");
    if !is_shell {
        h.push_str("  <script>if(window.self!==window.top)document.documentElement.setAttribute('data-embedded','1');</script>\n");
    }
    h.push_str("  <link rel=\"stylesheet\" href=\"");
    h.push_str(root_prefix);
    h.push_str("assets/style.css\">\n  <script src=\"");
    h.push_str(root_prefix);
    h.push_str("assets/search-index.js\" defer></script>\n  <script src=\"");
    h.push_str(root_prefix);
    h.push_str("assets/app.js\" defer></script>\n</head>\n<body>\n");

    // Topbar
    h.push_str("<header class=\"topbar\">\n  <div class=\"topbar-left\">\n");
    h.push_str("    <button id=\"menu-btn\" class=\"menu-btn\" type=\"button\" aria-label=\"Toggle navigation\">&#9776;</button>\n");
    h.push_str("    <a id=\"brand-home\" class=\"brand\" href=\"");
    h.push_str(root_prefix);
    h.push_str("index.html\"><span class=\"brand-logo\">TS</span><span>");
    h.push_str(&escape_html(&site.config.title));
    h.push_str("</span></a>\n  </div>\n  <div class=\"topbar-right\">\n");
    h.push_str("    <button id=\"search-trigger\" class=\"search-trigger\" type=\"button\">\n");
    h.push_str("      <span>&#128269;</span><span class=\"search-placeholder\">Search API...</span><span class=\"spacer\"></span><span class=\"kbd\">Ctrl K</span>\n");
    h.push_str("    </button>\n");
    h.push_str(
        "    <select id=\"theme-select\" class=\"theme-select\" aria-label=\"Color theme\">\n",
    );
    for (val, label) in [
        ("auto", "Theme: Auto"),
        ("light", "Light"),
        ("dark", "Dark"),
        ("tokyo-night", "Tokyo Night"),
        ("solarized", "Solarized"),
        ("forest", "Forest"),
    ] {
        h.push_str("      <option value=\"");
        h.push_str(val);
        h.push_str("\">");
        h.push_str(label);
        h.push_str("</option>\n");
    }
    h.push_str("    </select>\n  </div>\n</header>\n");

    // Layout + Sidebar
    h.push_str("<div class=\"layout");
    if is_shell {
        h.push_str(" shell-layout");
    } else if !has_toc {
        h.push_str(" no-toc");
    }
    h.push_str("\">\n<aside id=\"sidebar\" class=\"sidebar\">\n");
    h.push_str("  <input id=\"sidebar-filter\" class=\"sidebar-filter\" type=\"search\" placeholder=\"Filter modules...\" aria-label=\"Filter modules\">\n");

    let target_attr = if is_shell {
        " target=\"doc-frame\""
    } else {
        ""
    };

    // Pinned Globals special module at the very top of the sidebar.
    if let Some(gm) = site
        .modules
        .iter()
        .find(|m| m.category == ModuleCategory::Globals)
    {
        let active = active_slug == Some(gm.slug.as_str());
        h.push_str("  <div class=\"nav-pinned-wrap\">\n    <a class=\"nav-link nav-pinned");
        if active {
            h.push_str(" active");
        }
        h.push_str("\" data-slug=\"");
        h.push_str(&gm.slug);
        h.push_str("\" href=\"");
        h.push_str(root_prefix);
        h.push_str("modules/");
        h.push_str(&gm.slug);
        h.push_str(".html\"");
        h.push_str(target_attr);
        h.push_str("><span class=\"nav-link-name\">&#10022; ");
        h.push_str(&escape_html(&gm.name));
        h.push_str("</span><span class=\"nav-link-count\">");
        h.push_str(&gm.items.len().to_string());
        h.push_str("</span></a>\n  </div>\n");
    }

    for cat in [ModuleCategory::Project, ModuleCategory::Stdlib] {
        let group: Vec<&DocModule> = site.modules.iter().filter(|m| m.category == cat).collect();
        if group.is_empty() {
            continue;
        }
        h.push_str("  <div class=\"nav-group\">\n");
        h.push_str("    <button class=\"nav-group-header\" type=\"button\"><span>");
        h.push_str(cat.label());
        h.push_str("</span><span class=\"nav-group-count\">");
        h.push_str(&group.len().to_string());
        h.push_str("</span></button>\n    <ul class=\"nav-list\">\n");
        for m in group {
            let active = active_slug == Some(m.slug.as_str());
            h.push_str("      <li><a class=\"nav-link");
            if active {
                h.push_str(" active");
            }
            h.push_str("\" data-slug=\"");
            h.push_str(&m.slug);
            h.push_str("\" href=\"");
            h.push_str(root_prefix);
            h.push_str("modules/");
            h.push_str(&m.slug);
            h.push_str(".html\"");
            h.push_str(target_attr);
            h.push_str("><span class=\"nav-link-name\">");
            h.push_str(&escape_html(&m.name));
            h.push_str("</span><span class=\"nav-link-count\">");
            h.push_str(&m.items.len().to_string());
            h.push_str("</span></a></li>\n");
        }
        h.push_str("    </ul>\n  </div>\n");
    }
    h.push_str("</aside>\n");
    if is_shell {
        h.push_str("<div class=\"shell-main\">\n<main id=\"overview\" class=\"content\">\n");
    } else {
        h.push_str("<main class=\"content\">\n");
    }
    h
}

fn render_shell_end(toc_html: Option<&str>, is_shell: bool) -> String {
    let mut h = String::new();
    h.push_str("<footer class=\"footer\"><span>Generated by <strong>tsl doc</strong></span><span>Press <span class=\"kbd\">/</span> or <span class=\"kbd\">Ctrl K</span> to search</span></footer>\n");
    h.push_str("</main>\n");
    if is_shell {
        h.push_str("<iframe id=\"doc-frame\" name=\"doc-frame\" class=\"doc-frame\" title=\"API documentation content\"></iframe>\n");
        h.push_str("</div>\n");
    } else if let Some(toc) = toc_html {
        h.push_str(toc);
    }
    h.push_str("</div>\n");
    // Search modal
    h.push_str("<div id=\"search-backdrop\" class=\"search-backdrop\" role=\"dialog\" aria-modal=\"true\" aria-label=\"Search documentation\">\n");
    h.push_str("  <div class=\"search-modal\">\n");
    h.push_str("    <div class=\"search-input-wrap\">\n");
    h.push_str("      <span>&#128269;</span>\n");
    h.push_str("      <input id=\"search-input\" class=\"search-input\" type=\"search\" placeholder=\"Search modules, classes, methods, functions...\" autocomplete=\"off\">\n");
    h.push_str("      <span class=\"kbd\">Esc</span>\n");
    h.push_str("    </div>\n");
    h.push_str("    <div id=\"search-results\" class=\"search-results\"></div>\n");
    h.push_str("  </div>\n</div>\n</body>\n</html>\n");
    h
}

fn render_index_page(site: &DocSite, _links: &HashMap<String, String>) -> String {
    let mut h = render_shell_start(site, &site.config.title, "", None, false, true);

    let total_modules = site.modules.len();
    let mut classes = 0usize;
    let mut ifaces = 0usize;
    let mut funcs = 0usize;
    let mut types = 0usize;
    for m in &site.modules {
        for it in &m.items {
            match it.kind {
                DocKind::Class => classes += 1,
                DocKind::Interface => ifaces += 1,
                DocKind::Function => funcs += 1,
                DocKind::TypeAlias | DocKind::Enum => types += 1,
                _ => {}
            }
        }
    }

    h.push_str("<section class=\"hero\">\n  <h1>");
    h.push_str(&escape_html(&site.config.title));
    h.push_str("</h1>\n  <p>");
    h.push_str(&escape_html(
        site.config
            .description
            .as_deref()
            .unwrap_or("Strongly-typed TypeScript API reference generated from source declarations and TSDoc comments."),
    ));
    h.push_str("</p>\n  <div class=\"stats-grid\">\n");
    for (val, label) in [
        (total_modules, "Modules"),
        (classes, "Classes"),
        (ifaces, "Interfaces"),
        (funcs, "Functions"),
        (types, "Types & Enums"),
    ] {
        h.push_str("    <div class=\"stat-card\"><div class=\"stat-value\">");
        h.push_str(&val.to_string());
        h.push_str("</div><div class=\"stat-label\">");
        h.push_str(label);
        h.push_str("</div></div>\n");
    }
    h.push_str("  </div>\n</section>\n");

    for cat in [
        ModuleCategory::Globals,
        ModuleCategory::Project,
        ModuleCategory::Stdlib,
    ] {
        let group: Vec<&DocModule> = site.modules.iter().filter(|m| m.category == cat).collect();
        if group.is_empty() {
            continue;
        }
        h.push_str("<h2 class=\"section-heading\">");
        h.push_str(cat.label());
        if cat != ModuleCategory::Globals {
            h.push_str(" <span class=\"nav-group-count\">");
            h.push_str(&group.len().to_string());
            h.push_str("</span>");
        }
        h.push_str("</h2>\n<div class=\"module-grid\">\n");
        for m in group {
            h.push_str("  <a class=\"module-card\" data-slug=\"");
            h.push_str(&m.slug);
            h.push_str("\" target=\"doc-frame\" href=\"modules/");
            h.push_str(&m.slug);
            h.push_str(".html\">\n    <div class=\"module-card-title\"><span>");
            h.push_str(&escape_html(&m.name));
            h.push_str("</span></div>\n");
            let desc = m
                .doc
                .as_ref()
                .map(DocComment::brief)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    let preview: Vec<&str> =
                        m.items.iter().take(4).map(|i| i.name.as_str()).collect();
                    if preview.is_empty() {
                        "Module overview".to_string()
                    } else {
                        preview.join(", ")
                    }
                });
            h.push_str("    <div class=\"module-card-desc\">");
            h.push_str(&escape_html(&desc));
            h.push_str("</div>\n    <div class=\"module-card-meta\">");
            h.push_str(&format!(
                "{} symbol{}",
                m.items.len(),
                if m.items.len() == 1 { "" } else { "s" }
            ));
            h.push_str("</div>\n  </a>\n");
        }
        h.push_str("</div>\n");
    }

    h.push_str(&render_shell_end(None, true));
    h
}

fn render_module_page(
    site: &DocSite,
    module: &DocModule,
    links: &HashMap<String, String>,
) -> String {
    let page_title = format!("{} — {}", module.name, site.config.title);
    let has_toc = !module.items.is_empty();
    let mut h = render_shell_start(site, &page_title, "../", Some(&module.slug), has_toc, false);

    // Breadcrumb & header
    h.push_str(
        "<nav class=\"breadcrumb\"><a href=\"../index.html\">Overview</a><span>/</span><span>",
    );
    h.push_str(module.category.label());
    h.push_str("</span><span>/</span><strong>");
    h.push_str(&escape_html(&module.name));
    h.push_str("</strong></nav>\n");

    h.push_str(
        "<div class=\"page-header\">\n  <div class=\"page-title-row\"><h1 class=\"page-title\">",
    );
    h.push_str(&escape_html(&module.name));
    h.push_str("</h1><span class=\"cat-pill\">");
    h.push_str(module.category.label());
    h.push_str("</span></div>\n");
    if let Some(src) = &module.source_label {
        h.push_str("  <div class=\"source-tag\">Source: <code>");
        h.push_str(&escape_html(src));
        h.push_str("</code></div>\n");
    }
    if let Some(doc) = &module.doc {
        h.push_str("  <div style=\"margin-top:14px\">\n");
        h.push_str(&render_doc_comment(doc, links));
        h.push_str("  </div>\n");
    }
    h.push_str("</div>\n");

    // Re-exports box
    if !module.reexports.is_empty() {
        h.push_str("<div class=\"reexports-box\"><strong>Re-exports:</strong><ul style=\"margin:6px 0 0;padding-left:20px\">\n");
        for re in &module.reexports {
            h.push_str("  <li><code>export ");
            if re.wildcard {
                h.push('*');
                if let Some(ns) = &re.namespace_as {
                    h.push_str(" as ");
                    h.push_str(&escape_html(ns));
                }
            } else {
                h.push_str("{ ");
                let parts: Vec<String> = re
                    .names
                    .iter()
                    .map(|(l, a)| match a {
                        Some(alias) => format!("{l} as {alias}"),
                        None => l.clone(),
                    })
                    .collect();
                h.push_str(&escape_html(&parts.join(", ")));
                h.push_str(" }");
            }
            h.push_str(" from \"");
            if let Some(href) = links.get(&re.from) {
                h.push_str("<a href=\"");
                h.push_str(&escape_html(href));
                h.push_str("\">");
                h.push_str(&escape_html(&re.from));
                h.push_str("</a>");
            } else {
                h.push_str(&escape_html(&re.from));
            }
            h.push_str("\"</code></li>\n");
        }
        h.push_str("</ul></div>\n");
    }

    // Group items by kind in canonical order
    let kinds = [
        DocKind::Class,
        DocKind::Interface,
        DocKind::Function,
        DocKind::TypeAlias,
        DocKind::Enum,
        DocKind::Namespace,
        DocKind::Variable,
    ];
    let present_kinds: Vec<DocKind> = kinds
        .iter()
        .copied()
        .filter(|&k| module.items.iter().any(|i| i.kind == k))
        .collect();

    if present_kinds.len() > 1 {
        h.push_str("<div class=\"filter-bar\">\n  <button class=\"filter-pill active\" type=\"button\" data-kind=\"all\">All (");
        h.push_str(&module.items.len().to_string());
        h.push_str(")</button>\n");
        for k in &present_kinds {
            let cnt = module.items.iter().filter(|i| i.kind == *k).count();
            h.push_str("  <button class=\"filter-pill\" type=\"button\" data-kind=\"");
            h.push_str(k.label());
            h.push_str("\">");
            h.push_str(k.plural());
            h.push_str(" (");
            h.push_str(&cnt.to_string());
            h.push_str(")</button>\n");
        }
        h.push_str("</div>\n");
    }

    let mut toc = String::new();
    if has_toc {
        toc.push_str("<aside class=\"toc\"><div class=\"toc-title\">On this page</div><ul class=\"toc-list\">\n");
    }

    for k in &present_kinds {
        let group: Vec<&DocItem> = module.items.iter().filter(|i| i.kind == *k).collect();
        h.push_str("<section class=\"section-group\" data-kind=\"");
        h.push_str(k.label());
        h.push_str("\">\n<h2 class=\"section-heading\">");
        h.push_str(k.plural());
        h.push_str("</h2>\n");
        for item in group {
            h.push_str(&render_item_card(item, links));
            if has_toc {
                toc.push_str("  <li><a class=\"toc-link\" href=\"#");
                toc.push_str(&item.anchor);
                toc.push_str("\">");
                toc.push_str(&escape_html(&item.name));
                toc.push_str("</a></li>\n");
            }
        }
        h.push_str("</section>\n");
    }

    if module.items.is_empty() && module.reexports.is_empty() {
        h.push_str("<p class=\"doc-prose\" style=\"color:var(--text-subtle)\">No public symbols exported by this module.</p>\n");
    }

    let toc_opt = if has_toc {
        toc.push_str("</ul></aside>\n");
        Some(toc)
    } else {
        None
    };

    h.push_str(&render_shell_end(toc_opt.as_deref(), false));
    h
}

fn render_item_card(item: &DocItem, links: &HashMap<String, String>) -> String {
    let mut h = String::new();
    h.push_str("<article id=\"");
    h.push_str(&item.anchor);
    h.push_str("\" class=\"item-card\" data-kind=\"");
    h.push_str(item.kind.label());
    h.push_str("\">\n  <div class=\"item-header\">\n    <div class=\"item-title-group\">\n      <span class=\"badge ");
    h.push_str(item.kind.css_class());
    h.push_str("\">");
    h.push_str(item.kind.label());
    h.push_str("</span>\n      <h3 class=\"item-name\">");
    h.push_str(&escape_html(&item.name));
    h.push_str("</h3>\n");
    if item.is_default_export {
        h.push_str("      <span class=\"mod-badge\">default</span>\n");
    }
    if item.is_abstract {
        h.push_str("      <span class=\"mod-badge\">abstract</span>\n");
    }
    if item.is_async {
        h.push_str("      <span class=\"mod-badge\">async</span>\n");
    }
    if item.is_generator {
        h.push_str("      <span class=\"mod-badge\">generator</span>\n");
    }
    if item.is_const_enum {
        h.push_str("      <span class=\"mod-badge\">const</span>\n");
    }
    h.push_str("      <a class=\"anchor-link\" href=\"#");
    h.push_str(&item.anchor);
    h.push_str("\" aria-label=\"Link to ");
    h.push_str(&escape_html(&item.name));
    h.push_str("\">#</a>\n    </div>\n    <span class=\"line-badge\">L");
    h.push_str(&item.line.to_string());
    h.push_str("</span>\n  </div>\n  <div class=\"item-body\">\n");

    // Signature(s)
    h.push_str("    <div class=\"sig-box sig\">");
    h.push_str(&highlight_ts_with_links(&item.signature, Some(links)));
    h.push_str("</div>\n");
    for ov in &item.overloads {
        h.push_str("    <div class=\"sig-box sig sig-overload\">");
        h.push_str(&highlight_ts_with_links(&ov.signature, Some(links)));
        h.push_str("</div>\n");
    }

    if let Some(doc) = &item.doc {
        h.push_str(&render_doc_comment(doc, links));
    }

    // Enum members
    if !item.enum_members.is_empty() {
        h.push_str("    <div class=\"members-group\">\n      <h4 class=\"members-group-title\">Members</h4>\n      <table class=\"param-table\">\n        <thead><tr><th>Member</th><th>Value</th><th>Description</th></tr></thead>\n        <tbody>\n");
        for em in &item.enum_members {
            h.push_str("          <tr><td class=\"param-name\"><code>");
            h.push_str(&escape_html(&em.name));
            h.push_str("</code></td><td>");
            if let Some(v) = &em.value {
                h.push_str("<code>");
                h.push_str(&highlight_ts_with_links(v, Some(links)));
                h.push_str("</code>");
            }
            h.push_str("</td><td>");
            if let Some(d) = &em.doc {
                h.push_str(&render_inline(&d.summary, links));
            }
            h.push_str("</td></tr>\n");
        }
        h.push_str("        </tbody>\n      </table>\n    </div>\n");
    }

    // Class / Interface members grouped cleanly
    if !item.members.is_empty() {
        type MemberGroup = (&'static str, fn(&DocMember) -> bool);
        let groups: &[MemberGroup] = &[
            ("Constructors", |m| {
                matches!(
                    m.kind,
                    DocMemberKind::Constructor | DocMemberKind::ConstructSignature
                )
            }),
            ("Properties", |m| {
                !m.is_static
                    && matches!(
                        m.kind,
                        DocMemberKind::Property | DocMemberKind::IndexSignature
                    )
            }),
            ("Accessors", |m| {
                !m.is_static && matches!(m.kind, DocMemberKind::Getter | DocMemberKind::Setter)
            }),
            ("Methods", |m| {
                !m.is_static
                    && matches!(m.kind, DocMemberKind::Method | DocMemberKind::CallSignature)
            }),
            ("Static Members", |m| m.is_static),
        ];

        for (title, pred) in groups {
            let ms: Vec<&DocMember> = item.members.iter().filter(|m| pred(m)).collect();
            if ms.is_empty() {
                continue;
            }
            h.push_str(
                "    <div class=\"members-group\">\n      <h4 class=\"members-group-title\">",
            );
            h.push_str(title);
            h.push_str("</h4>\n");
            for m in ms {
                h.push_str(&render_member(m, links));
            }
            h.push_str("    </div>\n");
        }
    }

    // Namespace children
    if !item.children.is_empty() {
        h.push_str("    <div class=\"members-group\">\n      <h4 class=\"members-group-title\">Exported Members</h4>\n");
        for child in &item.children {
            h.push_str(&render_item_card(child, links));
        }
        h.push_str("    </div>\n");
    }

    h.push_str("  </div>\n</article>\n");
    h
}

fn render_member(m: &DocMember, links: &HashMap<String, String>) -> String {
    let mut h = String::new();
    h.push_str("      <div id=\"");
    h.push_str(&m.anchor);
    h.push_str("\" class=\"member-item\">\n        <div class=\"member-header\">\n          <span class=\"member-name\">");
    h.push_str(&escape_html(&m.name));
    h.push_str("</span>\n");
    if m.is_static {
        h.push_str("          <span class=\"mod-badge\">static</span>\n");
    }
    if m.is_abstract {
        h.push_str("          <span class=\"mod-badge\">abstract</span>\n");
    }
    if m.is_protected {
        h.push_str("          <span class=\"mod-badge\">protected</span>\n");
    }
    if m.is_readonly {
        h.push_str("          <span class=\"mod-badge\">readonly</span>\n");
    }
    if m.is_optional {
        h.push_str("          <span class=\"mod-badge\">optional</span>\n");
    }
    if m.is_async {
        h.push_str("          <span class=\"mod-badge\">async</span>\n");
    }
    if m.is_generator {
        h.push_str("          <span class=\"mod-badge\">generator</span>\n");
    }
    h.push_str("          <a class=\"anchor-link\" href=\"#");
    h.push_str(&m.anchor);
    h.push_str("\">#</a>\n        </div>\n");
    h.push_str("        <div class=\"sig-box sig\">");
    h.push_str(&highlight_ts_with_links(&m.signature, Some(links)));
    h.push_str("</div>\n");
    for ov in &m.overloads {
        h.push_str("        <div class=\"sig-box sig sig-overload\">");
        h.push_str(&highlight_ts_with_links(&ov.signature, Some(links)));
        h.push_str("</div>\n");
    }
    if let Some(doc) = &m.doc {
        h.push_str(&render_doc_comment(doc, links));
    }
    h.push_str("      </div>\n");
    h
}

fn render_doc_comment(doc: &DocComment, links: &HashMap<String, String>) -> String {
    let mut h = String::new();
    if let Some(dep) = &doc.deprecated {
        h.push_str("<div class=\"callout danger\"><strong>Deprecated</strong>");
        if !dep.is_empty() {
            h.push_str(": ");
            h.push_str(&render_inline(dep, links));
        }
        h.push_str("</div>\n");
    }
    if !doc.summary.is_empty() {
        h.push_str("<div class=\"doc-prose\">\n");
        h.push_str(&render_markdown(&doc.summary, links));
        h.push_str("</div>\n");
    }
    if !doc.remarks.is_empty() {
        h.push_str("<div class=\"doc-section-label\">Remarks</div>\n<div class=\"doc-prose\">\n");
        for r in &doc.remarks {
            h.push_str(&render_markdown(r, links));
        }
        h.push_str("</div>\n");
    }
    if !doc.type_params.is_empty() {
        h.push_str("<div class=\"doc-section-label\">Type Parameters</div>\n<table class=\"param-table\"><thead><tr><th>Name</th><th>Description</th></tr></thead><tbody>\n");
        for tp in &doc.type_params {
            h.push_str("<tr><td class=\"param-name\"><code>");
            h.push_str(&escape_html(&tp.name));
            h.push_str("</code></td><td>");
            h.push_str(&render_inline(&tp.description, links));
            h.push_str("</td></tr>\n");
        }
        h.push_str("</tbody></table>\n");
    }
    if !doc.params.is_empty() {
        h.push_str("<div class=\"doc-section-label\">Parameters</div>\n<table class=\"param-table\"><thead><tr><th>Name</th><th>Description</th></tr></thead><tbody>\n");
        for p in &doc.params {
            h.push_str("<tr><td class=\"param-name\"><code>");
            h.push_str(&escape_html(&p.name));
            h.push_str("</code></td><td>");
            h.push_str(&render_inline(&p.description, links));
            h.push_str("</td></tr>\n");
        }
        h.push_str("</tbody></table>\n");
    }
    if let Some(ret) = &doc.returns {
        h.push_str("<div class=\"doc-section-label\">Returns</div>\n<div class=\"doc-prose\"><p>");
        h.push_str(&render_inline(ret, links));
        h.push_str("</p></div>\n");
    }
    if !doc.throws.is_empty() {
        h.push_str("<div class=\"doc-section-label\">Throws</div>\n<ul class=\"doc-prose\">");
        for t in &doc.throws {
            h.push_str("<li>");
            h.push_str(&render_inline(t, links));
            h.push_str("</li>");
        }
        h.push_str("</ul>\n");
    }
    if let Some(def) = &doc.default_value {
        h.push_str(
            "<div class=\"doc-section-label\">Default</div>\n<div class=\"doc-prose\"><p><code>",
        );
        h.push_str(&escape_html(def));
        h.push_str("</code></p></div>\n");
    }
    if !doc.examples.is_empty() {
        h.push_str("<div class=\"doc-section-label\">Example");
        if doc.examples.len() > 1 {
            h.push('s');
        }
        h.push_str("</div>\n");
        for ex in &doc.examples {
            h.push_str(&render_example(ex, links));
        }
    }
    if !doc.see_also.is_empty() {
        h.push_str("<div class=\"doc-section-label\">See Also</div>\n<ul class=\"doc-prose\">");
        for s in &doc.see_also {
            h.push_str("<li>");
            h.push_str(&render_inline(s, links));
            h.push_str("</li>");
        }
        h.push_str("</ul>\n");
    }
    if let Some(since) = &doc.since {
        h.push_str("<div class=\"source-tag\">Since: <code>");
        h.push_str(&escape_html(since));
        h.push_str("</code></div>\n");
    }
    h
}

fn build_search_index_js(site: &DocSite) -> String {
    let mut entries = Vec::new();
    for m in &site.modules {
        let mod_url = format!("modules/{}.html", m.slug);
        let mod_desc = m.doc.as_ref().map(DocComment::brief).unwrap_or_default();
        entries.push(format!(
            "{{\"n\":{},\"k\":\"module\",\"c\":\"namespace\",\"m\":{},\"u\":{},\"d\":{}}}",
            json_str(&m.name),
            json_str(m.category.label()),
            json_str(&mod_url),
            json_str(&mod_desc)
        ));
        for item in &m.items {
            let item_url = format!("{mod_url}#{}", item.anchor);
            let item_desc = item.doc.as_ref().map(DocComment::brief).unwrap_or_default();
            let badge_suffix = item.kind.css_class().trim_start_matches("badge-");
            entries.push(format!(
                "{{\"n\":{},\"k\":{},\"c\":{},\"m\":{},\"u\":{},\"d\":{}}}",
                json_str(&item.name),
                json_str(item.kind.label()),
                json_str(badge_suffix),
                json_str(&m.name),
                json_str(&item_url),
                json_str(&item_desc)
            ));
            for mem in &item.members {
                let mem_url = format!("{mod_url}#{}", mem.anchor);
                let mem_name = format!("{}.{}", item.name, mem.name);
                let mem_desc = mem.doc.as_ref().map(DocComment::brief).unwrap_or_default();
                let mem_badge = match mem.kind {
                    DocMemberKind::Method | DocMemberKind::Constructor => "function",
                    _ => "var",
                };
                entries.push(format!(
                    "{{\"n\":{},\"k\":{},\"c\":{},\"m\":{},\"u\":{},\"d\":{}}}",
                    json_str(&mem_name),
                    json_str(mem.kind.label()),
                    json_str(mem_badge),
                    json_str(&m.name),
                    json_str(&mem_url),
                    json_str(&mem_desc)
                ));
            }
        }
    }
    format!(
        "window.__TSL_SEARCH_INDEX__ = [\n{}\n];\n",
        entries.join(",\n")
    )
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
