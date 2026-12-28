//! Syntax-only graph for languages without Tuck's JS/TS or C# resolver.
//! Names are local to a file unless a language-specific binding says otherwise.
use crate::languages::Format;
use anyhow::Result;
use rusqlite::{params, Connection};
use std::{collections::HashMap, path::Path};
use tree_sitter::{Node, Tree};

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_alphanumeric() || "_$?!".contains(c))
}

fn declaration(n: Node, lang: Format) -> Option<(Node, &'static str)> {
    let kind = match n.kind() {
        "class_declaration" | "class_definition" | "class_specifier" | "class"
        | "record_declaration" => "class",
        "trait_declaration" | "trait_item" => "trait",
        "interface_declaration" => "interface",
        "enum_declaration" | "enum_item" | "enum_specifier" => "enum",
        "struct_item" | "struct_specifier" | "union_specifier" => "struct",
        "type_spec" | "type_item" | "type_definition" => "type",
        "module" | "mod_item" => "module",
        "method_declaration" | "method" | "singleton_method" | "constructor_declaration" => {
            "method"
        }
        "function_definition" if matches!(lang, Format::C | Format::Cpp) => {
            let mut d = n.child_by_field_name("declarator")?;
            for _ in 0..8 {
                if matches!(
                    d.kind(),
                    "identifier" | "field_identifier" | "qualified_identifier"
                ) {
                    return Some((d, "fn"));
                }
                d = d.child_by_field_name("declarator")?;
            }
            return None;
        }
        "function_definition" | "function_item" | "function_declaration" => "fn",
        _ => return None,
    };
    if matches!(
        n.kind(),
        "class_specifier" | "struct_specifier" | "enum_specifier" | "union_specifier"
    ) && n.child_by_field_name("body").is_none()
    {
        return None;
    }
    Some((n.child_by_field_name("name")?, kind))
}

struct Scope {
    id: i64,
    name: String,
    class: String,
    receiver: String,
}

// Preserve unknown receivers for unresolved queries instead of joining by method name.
fn call(n: Node, s: &str) -> Option<String> {
    let text = |x: Node| (x.byte_range().len() <= 192).then(|| &s[x.byte_range()]);
    let member = |field: &str, method: &str| {
        let name = text(n.child_by_field_name(method)?)?;
        Some(match n.child_by_field_name(field) {
            Some(obj) => format!("{}.{}", text(obj)?, name),
            None => name.to_owned(),
        })
    };
    let value = match n.kind() {
        "method_invocation" | "member_call_expression" | "nullsafe_member_call_expression" => {
            member("object", "name")?
        }
        "scoped_call_expression" => member("scope", "name")?,
        "call" if n.child_by_field_name("method").is_some() => member("receiver", "method")?,
        "call" | "call_expression" | "function_call_expression" => {
            text(n.child_by_field_name("function")?)?.to_owned()
        }
        "object_creation_expression" => {
            text(n.child_by_field_name("type").or_else(|| n.named_child(0))?)?.to_owned()
        }
        _ => return None,
    };
    if value.len() > 192 {
        return None;
    }
    let raw = value.replace("::", ".").replace("->", ".");
    raw.split('.').all(identifier).then_some(raw)
}

#[derive(Default)]
struct Imports {
    namespace: String,
    aliases: HashMap<String, String>,
}

impl Imports {
    fn collect(
        &mut self,
        db: &Connection,
        path: &str,
        lang: Format,
        n: Node,
        s: &str,
    ) -> Result<()> {
        let text = |x: Node| &s[x.byte_range()];
        let field = |key: &str| n.child_by_field_name(key).map(text);
        match n.kind() {
            "namespace_definition" if lang == Format::Php => {
                self.namespace = field("name").unwrap_or("").replace('\\', ".");
                self.aliases.clear();
            }
            "package_clause" if lang == Format::Go => {
                if let Some(package) = n.named_child(0).map(text).filter(|p| identifier(p)) {
                    let dir = Path::new(path).parent().unwrap_or(Path::new(""));
                    self.namespace = format!("go:{}#{package}", dir.display());
                }
            }
            "mod_item" if lang == Format::Rust && n.child_by_field_name("body").is_none() => {
                // External Rust modules use either name.rs or name/mod.rs.
                let Some(name) = field("name").filter(|v| identifier(v)) else {
                    return Ok(());
                };
                if n.parent().is_none_or(|p| p.kind() != "source_file")
                    || n.prev_named_sibling()
                        .is_some_and(|p| p.kind() == "attribute_item")
                {
                    return Ok(());
                }
                let file = Path::new(path);
                let mut base = file.parent().unwrap_or(Path::new("")).to_path_buf();
                if !matches!(
                    file.file_name().and_then(|v| v.to_str()),
                    Some("main.rs" | "lib.rs" | "mod.rs")
                ) {
                    base.push(file.file_stem().unwrap_or_default());
                }
                for target in [
                    base.join(format!("{name}.rs")),
                    base.join(name).join("mod.rs"),
                ] {
                    db.prepare_cached("insert or ignore into imports values(?,?,'module')")?
                        .execute(params![path, target.to_string_lossy()])?;
                }
            }
            "package_declaration" if lang == Format::Java => {
                if let Some(p) = n.named_child(0) {
                    self.namespace = text(p).to_owned()
                }
            }
            "namespace_use_clause" | "import_declaration"
                if matches!(lang, Format::Php | Format::Java) =>
            {
                let Some(item) = n.named_child(0) else {
                    return Ok(());
                };
                if text(n).contains('*')
                    || n.parent()
                        .is_some_and(|p| p.kind() == "namespace_use_group")
                {
                    return Ok(());
                }
                let name = text(item).trim_start_matches('\\').replace('\\', ".");
                if name.len() > 384 || !name.split('.').all(identifier) {
                    return Ok(());
                }
                let alias = field("alias").unwrap_or_else(|| name.rsplit('.').next().unwrap());
                let prefix = if lang == Format::Java { "java" } else { "php" };
                db.prepare_cached("insert or ignore into imports values(?,?,'nominal')")?
                    .execute(params![path, format!("{prefix}:{name}")])?;
                self.aliases.insert(alias.into(), name);
            }
            "include_expression"
            | "include_once_expression"
            | "require_expression"
            | "require_once_expression"
                if lang == Format::Php =>
            {
                let Some(mut expr) = n.named_child(0) else {
                    return Ok(());
                };
                if expr.kind() == "parenthesized_expression" {
                    let Some(inner) = expr.named_child(0) else {
                        return Ok(());
                    };
                    expr = inner;
                }
                let relative = expr.kind() == "binary_expression"
                    && expr.child_by_field_name("left").map(text) == Some("__DIR__")
                    && expr.child_by_field_name("operator").map(text) == Some(".");
                if relative {
                    let Some(right) = expr.child_by_field_name("right") else {
                        return Ok(());
                    };
                    expr = right;
                }
                if matches!(expr.kind(), "string" | "encapsed_string") {
                    let raw = text(expr).trim_matches(['\'', '"']);
                    let raw = if relative {
                        raw.strip_prefix('/').unwrap_or("")
                    } else {
                        raw
                    };
                    if !raw.is_empty()
                        && raw.len() <= 1024
                        && !raw.contains(['$', ':', '\\'])
                        && !Path::new(raw).is_absolute()
                    {
                        let dest = Path::new(path).parent().unwrap_or(Path::new("")).join(raw);
                        if let Ok(dest) = crate::query::normalize(&dest.to_string_lossy()) {
                            db.prepare_cached(
                                "insert or ignore into imports values(?,?,'module')",
                            )?
                            .execute(params![path, dest])?;
                        }
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }

    fn key(&self, lang: Format, path: &str, name: &str) -> String {
        if lang == Format::Go && !self.namespace.is_empty() {
            format!("{}.{name}", self.namespace)
        } else {
            format!("local:{path}#{name}")
        }
    }

    fn qualified(&self, lang: Format, name: &str) -> String {
        let prefix = if lang == Format::Java { "java" } else { "php" };
        if self.namespace.is_empty() {
            format!("{prefix}:{name}")
        } else {
            format!("{prefix}:{}.{name}", self.namespace)
        }
    }

    fn target(
        &self,
        lang: Format,
        path: &str,
        owner: Option<&Scope>,
        raw: &str,
        ctor: bool,
    ) -> String {
        let class = owner.map_or("", |o| o.class.as_str());
        let local = |v: &str| self.key(lang, path, v);
        let (head, rest) = raw.split_once('.').unwrap_or((raw, ""));
        if !rest.is_empty() {
            if !class.is_empty()
                && (matches!(head, "this" | "$this" | "self" | "Self" | "static")
                    || owner.is_some_and(|o| o.receiver == head))
            {
                return local(&format!("{class}.{rest}"));
            }
            if head.starts_with('$') {
                return format!("?{raw}");
            }
        }
        if lang == Format::Go && !rest.is_empty() {
            return format!("?{raw}");
        }
        if matches!(lang, Format::Java | Format::Php) && (ctor || !rest.is_empty()) {
            if let Some(import) = self.aliases.get(head) {
                let suffix = &raw[head.len()..];
                let prefix = if lang == Format::Java { "java" } else { "php" };
                return format!("{prefix}:{import}{suffix}");
            }
            if head.starts_with(char::is_uppercase) {
                return self.qualified(lang, raw);
            }
        }
        if !class.is_empty()
            && rest.is_empty()
            && matches!(lang, Format::Java | Format::Ruby)
            && !ctor
        {
            return local(&format!("{class}.{raw}"));
        }
        local(raw)
    }
}

pub fn collect(
    db: &Connection,
    path: &str,
    lang: Format,
    s: &str,
    tree: &Tree,
) -> Result<Vec<(usize, String)>> {
    let mut names = vec![];
    let mut scopes: Vec<(usize, Scope)> = vec![];
    let mut global = None;
    let mut imports = Imports::default();
    let mut cursor = tree.walk();
    let mut define =
        db.prepare_cached("insert into defs(path,name,line,kind,col) values(?,?,?,?,?)")?;
    let mut bind = db.prepare_cached("insert or ignore into bindings(key,id) values(?,?)")?;
    let mut site = db.prepare_cached(
        "insert or ignore into sites(owner,kind,target,label,line) values(?,'call',?,?,?)",
    )?;
    loop {
        let n = cursor.node();
        imports.collect(db, path, lang, n, s)?;
        if let Some((node, mut kind)) = declaration(n, lang) {
            let name = &s[node.byte_range()];
            let parent = scopes.last().map(|(_, v)| v);
            let mut class = parent.map_or_else(String::new, |p| p.class.clone());
            let mut receiver = String::new();
            if lang == Format::Rust && n.kind() == "function_item" {
                if let Some(t) = n
                    .parent()
                    .and_then(|v| v.parent())
                    .filter(|p| p.kind() == "impl_item")
                    .and_then(|p| p.child_by_field_name("type"))
                {
                    class = s[t.byte_range()]
                        .split('<')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .into();
                }
            }
            if lang == Format::Go {
                if let Some(param) = n
                    .child_by_field_name("receiver")
                    .and_then(|r| r.named_child(0))
                {
                    if let Some(id) = param.child_by_field_name("name") {
                        receiver = s[id.byte_range()].into()
                    }
                    if let Some(ty) = param.child_by_field_name("type") {
                        class = s[ty.byte_range()]
                            .trim_start_matches('*')
                            .split('[')
                            .next()
                            .unwrap_or("")
                            .into()
                    }
                }
            }
            let prefix = match parent {
                Some(p) if lang == Format::Rust && !class.is_empty() && p.class.is_empty() => {
                    class = format!("{}.{class}", p.name);
                    class.as_str()
                }
                Some(p) => p.name.as_str(),
                None => class.as_str(),
            };
            let full = if prefix.is_empty() {
                name.replace("::", ".")
            } else {
                format!("{prefix}.{name}")
            };
            if full.len() <= 384 && full.split('.').all(identifier) {
                if matches!(kind, "class" | "interface" | "struct" | "trait" | "enum") {
                    class = full.clone();
                } else if kind == "fn" && !class.is_empty() {
                    kind = "method"
                }
                let pos = node.start_position();
                let id = define.insert(params![path, full, pos.row + 1, kind, pos.column + 1])?;
                names.push((pos.row, name.into()));
                bind.execute(params![imports.key(lang, path, &full), id])?;
                if matches!(lang, Format::Java | Format::Php) && !class.is_empty() {
                    let qualified = imports.qualified(lang, &full);
                    bind.execute(params![qualified, id])?;
                    if class == full {
                        db.prepare_cached("insert or ignore into types values(?,?)")?
                            .execute(params![qualified, path])?;
                    }
                }
                scopes.push((
                    n.id(),
                    Scope {
                        id,
                        name: full,
                        class,
                        receiver,
                    },
                ));
            }
        } else if let Some(raw) = call(n, s) {
            let owner = scopes.last().map(|(_, v)| v);
            let id = if let Some(o) = owner {
                o.id
            } else if let Some(i) = global {
                i
            } else {
                let i = define.insert(params![path, "<module>", 1, "file", 1])?;
                global = Some(i);
                i
            };
            let key = imports.target(
                lang,
                path,
                owner,
                &raw,
                n.kind() == "object_creation_expression",
            );
            site.execute(params![id, key, raw, n.start_position().row + 1])?;
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if scopes
                .last()
                .is_some_and(|(id, _)| *id == cursor.node().id())
            {
                scopes.pop();
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return Ok(names);
            }
        }
    }
}
