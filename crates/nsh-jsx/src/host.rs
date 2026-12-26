//! Host elements (`View`, `Text`, …), made in place, and the static ones
//! packed into templates.

use tsl_syntax::{ast::*, jsx_text};

use super::{
    dynamic::{is_dynamic, is_function, spread_source},
    text::{
        constant, is_jsx_whitespace, is_spacing, key, number, one_or_array, quote, trimmed_span,
    },
    without_wrappers, Compiled, Compiler, Gen, Mode, Tag, HOLE, PRIMITIVES,
};

/// Whether a template may hold prop `name`.
fn packable(name: &str) -> bool {
    !is_event(name)
        && !name.starts_with('$')
        && !matches!(
            name,
            "ref"
                | "children"
                | "component"
                | "componentSlot"
                | "ios"
                | "android"
                | "macos"
                | "windows"
                | "desktop"
                | "web"
                | "tooltip"
                | "dragPreview"
                | "canDrop"
                | "selectionMenu"
                | "panActivation"
        )
}

/// `onPress`, `onChange`: an event handler prop.
fn is_event(name: &str) -> bool {
    name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase()
}

impl Compiler<'_> {
    /// A host element: its statements go to `body`; returns its variable.
    pub(super) fn host(
        &mut self,
        el: JsxElement,
        core: &str,
        g: &mut Gen,
        body: &mut String,
    ) -> String {
        let v = self.var();
        let outer = self.host_props.take();
        self.host_props = match &el.name {
            Some(JsxName::Ident(i)) => Some(format!("Parameters<typeof {}>[0]", i.name)),
            _ => None,
        };
        let element = self.use_helper("element");
        body.push_str(&format!("const {v} = {element}({});", quote(core)));
        let has_children = el.children.iter().any(|c| match c {
            JsxChild::Text { raw, .. } => jsx_text(raw).is_some(),
            _ => true,
        });
        let names: Vec<Option<String>> = el
            .attrs
            .iter()
            .map(|a| match a {
                JsxAttr::Named { name, .. } if !name.name.contains(':') => Some(name.name.clone()),
                _ => None,
            })
            .collect();
        for (i, attr) in el.attrs.into_iter().enumerate() {
            match attr {
                JsxAttr::Named { name, value, .. } => {
                    let Some(name) = self.attr_name(&name) else {
                        continue;
                    };
                    if name == "children" && has_children {
                        continue;
                    }
                    match value {
                        None => body.push_str(&self.prop(&v, &name, "true")),
                        Some(Expr {
                            kind: ExprKind::JsxElement(child),
                            ..
                        }) => {
                            let value = self.element(*child, g);
                            body.push_str(&self.prop(&v, &name, &value));
                        }
                        Some(e) => {
                            let e = self.expression(e);
                            self.host_attr(&v, &name, e, g, body);
                        }
                    }
                }
                JsxAttr::Spread(e) => {
                    let e = self.expression(e);
                    let spread = self.use_helper("spread");
                    let source = spread_source(e, g);
                    // A later attribute wins (JSX): the spread leaves its
                    // name out.
                    let mut later: Vec<&str> = names[i + 1..]
                        .iter()
                        .flatten()
                        .map(String::as_str)
                        .collect();
                    later.sort_unstable();
                    later.dedup();
                    if later.is_empty() {
                        body.push_str(&format!("{spread}({v}, {source});"));
                    } else {
                        let skip = later
                            .iter()
                            .map(|n| format!("{}: 1", quote(n)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        body.push_str(&format!("{spread}({v}, {source}, {{ {skip} }});"));
                    }
                }
            }
        }
        self.host_props = outer;
        let shows_text = core == "text";
        if !shows_text {
            self.check_unshown_text(core, &el.children);
        }
        self.host_children(&v, el.children, shows_text, g, body);
        v
    }

    /// Text written in a host element other than `<Text>` is never shown:
    /// an error saying where it goes.
    fn check_unshown_text(&mut self, core: &str, children: &[JsxChild]) {
        let element = PRIMITIVES
            .iter()
            .find(|(.., c)| matches!(c, Compiled::Host(t) if *t == core))
            .map_or(core, |(_, name, _)| name);
        for child in children {
            let (text, span) = match child {
                JsxChild::Text { raw, span } => match jsx_text(raw) {
                    Some(text) if !is_spacing(&text) => (text, trimmed_span(*span, raw)),
                    _ => continue,
                },
                JsxChild::Expr(e) => match &e.kind {
                    ExprKind::Str(s) => (s.clone(), e.span),
                    ExprKind::Number { value, .. } => (number(*value), e.span),
                    ExprKind::Template { quasis, exprs } if exprs.is_empty() => {
                        (quasis.concat(), e.span)
                    }
                    _ => continue,
                },
                JsxChild::Spread(_) => continue,
            };
            let text = text.trim_matches(is_jsx_whitespace);
            let shown: String = text.chars().take(24).collect();
            let more = if shown.len() < text.len() { "…" } else { "" };
            self.error(
                format!(
                    "text in <{element}> is not shown: text shows in a <Text> (`<Text>{shown}{more}</Text>`)"
                ),
                span,
            );
        }
    }

    fn prop(&mut self, v: &str, name: &str, value: &str) -> String {
        let prop = self.use_helper("prop");
        format!("{prop}({v}, {}, {value});", quote(name))
    }

    /// The statement giving `node` to `ref={e}`; other expressions come
    /// back, to be a prop.
    #[allow(clippy::result_large_err)]
    pub(super) fn ref_target(&mut self, e: Expr, node: &str, g: &mut Gen) -> Result<String, Expr> {
        let e = without_wrappers(e);
        match e.kind {
            ExprKind::Ident(id) => {
                let ref_ = self.use_helper("ref");
                let name = id.name;
                Ok(if self.assignable(&name) {
                    format!("{ref_}({name}, {node}) || ({name} = {node});")
                } else {
                    format!("{ref_}({name}, {node}, {});", quote(&name))
                })
            }
            ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                let key = quote(&property.name);
                let object = g.hole(*object);
                Ok(self.ref_field(&object, &key, node))
            }
            ExprKind::Index {
                object,
                index,
                optional: false,
            } => {
                let object = g.hole(*object);
                let key = g.hole(*index);
                Ok(self.ref_field(&object, &key, node))
            }
            kind => Err(Expr { kind, ..e }),
        }
    }

    fn ref_field(&mut self, object: &str, key: &str, node: &str) -> String {
        let ref_ = self.use_helper("ref");
        format!(
            "(({HOLE}o: any, {HOLE}k: any) => {ref_}({HOLE}o[{HOLE}k], {node}) || ({HOLE}o[{HOLE}k] = {node}))({object}, {key});"
        )
    }

    fn host_attr(&mut self, v: &str, name: &str, e: Expr, g: &mut Gen, body: &mut String) {
        if name == "ref" {
            match self.ref_target(e, v, g) {
                Ok(statement) => body.push_str(&statement),
                Err(e) => {
                    // (A function: checked against the props' `ref`, which
                    // gives its parameter the node's type.)
                    let mut hole = g.hole(e);
                    if let Some(props) = &self.host_props {
                        hole = format!("({hole} satisfies {props}[\"ref\"])");
                    }
                    body.push_str(&self.prop(v, name, &hole));
                }
            }
            return;
        }
        let dynamic = if is_event(name) {
            !is_function(&e) && !matches!(e.kind, ExprKind::Ident(_))
        } else {
            is_dynamic(&e)
        };
        let mut hole = g.hole(e);
        if let Some(props) = &self.host_props {
            hole = format!("({hole} satisfies {props}[{}])", quote(name));
        }
        if dynamic {
            let bind = self.use_helper("bindProp");
            body.push_str(&format!("{bind}({v}, {}, () => {hole});", quote(name)));
        } else {
            body.push_str(&self.prop(v, name, &hole));
        }
    }

    /// A host element's children: static ones made and appended in order,
    /// runs of dynamic ones inserted before the next static one.
    fn host_children(
        &mut self,
        v: &str,
        children: Vec<JsxChild>,
        shows_text: bool,
        g: &mut Gen,
        body: &mut String,
    ) {
        enum Item {
            Static(String),
            Dynamic(String),
        }
        let mut items = Vec::new();
        for child in children {
            match child {
                JsxChild::Text { raw, .. } => {
                    if let Some(text) = jsx_text(&raw) {
                        if shows_text || !is_spacing(&text) {
                            let tv = self.var();
                            let make = self.use_helper("text");
                            body.push_str(&format!("const {tv} = {make}({});", quote(&text)));
                            items.push(Item::Static(tv));
                        }
                    }
                }
                JsxChild::Expr(Expr {
                    kind: ExprKind::JsxElement(el),
                    ..
                }) => {
                    let el = *el;
                    let Some(name) = &el.name else {
                        items.push(Item::Dynamic(self.fragment(el.children, g)));
                        continue;
                    };
                    match self.tag(name) {
                        Some(Tag::Host(core)) => {
                            let cv = match self.static_template(&el) {
                                Some(instance) => {
                                    let cv = self.var();
                                    body.push_str(&format!("const {cv} = {instance};"));
                                    cv
                                }
                                None => self.host(el, core, g, body),
                            };
                            items.push(Item::Static(cv));
                        }
                        Some(tag @ (Tag::Named | Tag::List)) => {
                            items.push(Item::Dynamic(self.component(el, &tag, g)));
                        }
                        Some(Tag::If) => items.push(Item::Dynamic(self.if_(el, g))),
                        Some(Tag::Each) => items.push(Item::Dynamic(self.each(el, g))),
                        None => {}
                    }
                }
                JsxChild::Expr(e) => {
                    let e = self.expression(e);
                    items.push(Item::Dynamic(self.value(e, g, Mode::Value)));
                }
                JsxChild::Spread(e) => {
                    self.error("spread children are not supported", e.span);
                }
            }
        }
        let append = items
            .iter()
            .any(|i| matches!(i, Item::Static(_)))
            .then(|| self.use_helper("append"));
        for item in &items {
            if let (Item::Static(cv), Some(append)) = (item, &append) {
                body.push_str(&format!("{append}({v}, {cv});"));
            }
        }
        let mut run: Vec<&str> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if let Item::Dynamic(value) = item {
                run.push(value);
                let next_static = items[i + 1..].iter().find_map(|n| match n {
                    Item::Static(cv) => Some(cv.as_str()),
                    Item::Dynamic(_) => None,
                });
                let run_ends = !matches!(items.get(i + 1), Some(Item::Dynamic(_)));
                if run_ends {
                    let value = one_or_array(&run);
                    let insert = self.use_helper("insert");
                    match next_static {
                        Some(marker) => {
                            body.push_str(&format!("{insert}({v}, {value}, {marker});"))
                        }
                        None => body.push_str(&format!("{insert}({v}, {value});")),
                    }
                    run.clear();
                }
            }
        }
    }

    /// An instance of `el`'s template when it is a static subtree worth one.
    pub(super) fn static_template(&mut self, el: &JsxElement) -> Option<String> {
        let (desc, weight) = self.static_desc(el, 0)?;
        if weight < 2 {
            return None;
        }
        let next = self.templates.len();
        let index = *self.template_ids.entry(desc.clone()).or_insert(next);
        if index == next {
            self.templates.push(desc);
        }
        self.use_helper("template");
        let clone = self.use_helper("clone");
        Some(format!("{clone}({HOLE}t{index})"))
    }

    /// `el`'s description when it is a static subtree, `[tag, props,
    /// ...children]`, and its weight; `None` otherwise.
    fn static_desc(&self, el: &JsxElement, depth: u32) -> Option<(String, usize)> {
        if depth > 64 {
            return None;
        }
        let core = self.static_host(el.name.as_ref()?)?;
        let mut weight = 1;
        let mut props = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        for attr in &el.attrs {
            let JsxAttr::Named { name, value, .. } = attr else {
                return None;
            };
            let name = name.name.as_str();
            if name.contains(':') || !packable(name) || names.contains(&name) {
                return None;
            }
            names.push(name);
            let value = match value {
                None => "true".to_owned(),
                Some(e) => constant(e)?,
            };
            props.push(format!("{}: {value}", key(name)));
            weight += 1;
        }
        let mut desc = format!("[{}, ", quote(core));
        if props.is_empty() {
            desc.push_str("null");
        } else {
            desc.push_str(&format!("{{ {} }}", props.join(", ")));
        }
        let shows_text = core == "text";
        for child in &el.children {
            match child {
                JsxChild::Text { raw, .. } => match jsx_text(raw) {
                    None => {}
                    Some(text) if !shows_text && is_spacing(&text) => {}
                    Some(text) if shows_text => {
                        desc.push_str(", ");
                        desc.push_str(&quote(&text));
                        weight += 1;
                    }
                    Some(_) => return None,
                },
                JsxChild::Expr(Expr {
                    kind: ExprKind::JsxElement(child),
                    ..
                }) => {
                    let (child, w) = self.static_desc(child, depth + 1)?;
                    desc.push_str(", ");
                    desc.push_str(&child);
                    weight += w;
                }
                _ => return None,
            }
        }
        desc.push(']');
        Some((desc, weight))
    }

    /// The core tag of a primitive a template packs (a view or a text).
    fn static_host(&self, name: &JsxName) -> Option<&'static str> {
        let JsxName::Ident(i) = name else {
            return None;
        };
        if self.binding(&i.name) != Some(true) {
            return None;
        }
        match self.primitives.get(&i.name) {
            Some(Compiled::Host(core @ ("view" | "text"))) => Some(core),
            _ => None,
        }
    }
}
