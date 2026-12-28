//! Per-file extraction. SQLite holds durable keys; node handles die with the parse.
use anyhow::Result;
use rusqlite::{params, Connection};
use std::{collections::HashMap, path::Path};
use tree_sitter::Node;

pub const SCHEMA:&str="
create table defs(id integer primary key,path text,name text,line integer,kind text,col integer default 1);
create index by_file on defs(path,name);
create table forwards(path text,alias text,target text,primary key(path,alias,target)) without rowid;
create table bindings(key text,id integer references defs on delete cascade,derived integer default 0,primary key(key,id)) without rowid;
create index derived_keys on bindings(derived) where derived=1;
create index by_id on bindings(id);
create table sites(owner integer references defs on delete cascade,kind text,target text,label text,line integer,primary key(owner,kind,target)) without rowid;
create index by_target on sites(target,kind,owner);
create view linked as select s.owner,s.kind,b.id as dest,s.line from sites s
 join bindings b on b.key=s.target
 where not exists(select 1 from bindings x where x.key=b.key and x.id<>b.id);
";

#[derive(Default)]
pub struct Paths(Vec<(String, String, String)>);
impl Paths {
    pub fn load(root: &Path) -> Result<(Self, String)> {
        let file = root.join("tsconfig.json");
        let mut aliases = Self::default();
        if !file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 262144)
        {
            return Ok((aliases, String::new()));
        }
        let data = std::fs::read(file)?;
        if let Ok(config) = serde_json::from_slice::<serde_json::Value>(&data) {
            let opts = &config["compilerOptions"];
            let base = opts["baseUrl"].as_str().unwrap_or(".");
            if let Some(paths) = opts["paths"].as_object() {
                for (key, values) in paths.iter().take(128) {
                    let Some(value) = values[0].as_str() else {
                        continue;
                    };
                    let (prefix, suffix) = key.split_once('*').unwrap_or((key, ""));
                    if prefix.len() + suffix.len() + value.len() + base.len() > 1024
                        || key.contains('*') != value.contains('*')
                    {
                        continue;
                    }
                    if Path::new(value).is_absolute() {
                        continue;
                    }
                    aliases
                        .0
                        .push((prefix.into(), suffix.into(), format!("{base}/{value}")));
                }
                aliases.0.sort_by_key(|v| std::cmp::Reverse(v.0.len()));
            }
        }
        Ok((aliases, blake3::hash(&data).to_string()))
    }

    pub fn resolve(&self, path: &str, raw: &str) -> Option<String> {
        if raw.starts_with("./") || raw.starts_with("../") {
            let dir = Path::new(path).parent()?;
            return crate::query::normalize(dir.join(raw).to_str()?).ok();
        }
        for (prefix, suffix, target) in &self.0 {
            let Some(inner) = raw
                .strip_prefix(prefix)
                .and_then(|v| v.strip_suffix(suffix))
            else {
                continue;
            };
            if !inner.is_empty() && !target.contains('*') {
                continue;
            }
            return crate::query::normalize(&target.replace('*', inner)).ok();
        }
        None
    }
}

fn module(path: &str) -> &str {
    path.rsplit_once('.')
        .filter(|(_, e)| crate::index::MODULE_EXTS.contains(e))
        .map_or(path, |(p, _)| p)
}
fn text<'a>(n: Node, s: &'a str) -> &'a str {
    &s[n.byte_range()]
}
fn named(n: Node) -> Option<Node> {
    match n.kind() {
        "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "function_declaration"
        | "generator_function_declaration"
        | "method_definition"
        | "method_declaration"
        | "local_function_statement"
        | "constructor_declaration"
        | "method_signature"
        | "struct_declaration"
        | "record_declaration" => n.child_by_field_name("name"),
        "arrow_function" | "function_expression" | "generator_function" => {
            let p = n.parent()?;
            if !matches!(
                p.kind(),
                "variable_declarator" | "public_field_definition" | "field_definition"
            ) {
                return None;
            }
            p.child_by_field_name("name")
                .or_else(|| p.child_by_field_name("property"))
        }
        _ => None,
    }
}
fn category(n: Node) -> &'static str {
    match n.kind() {
        "class_declaration"
        | "abstract_class_declaration"
        | "record_declaration"
        | "struct_declaration" => "class",
        "interface_declaration" => "interface",
        "method_signature" => "signature",
        "method_definition" | "method_declaration" | "constructor_declaration" => "method",
        _ => "fn",
    }
}

#[derive(Default)]
pub struct File {
    ids: HashMap<usize, (i64, String, String)>,
    imports: HashMap<String, (String, String)>,
    lex: HashMap<usize, HashMap<String, String>>,
    file_ns: String,
    global: Option<i64>,
    fields: HashMap<String, String>,
}

fn parents(n: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(n.parent(), |a| a.parent()).take(96)
}

fn block(n: Node) -> Option<usize> {
    parents(n)
        .find(|p| {
            matches!(
                p.kind(),
                "statement_block" | "program" | "switch_body" | "block"
            )
        })
        .map(|p| p.id())
}
impl File {
    fn cs_name(&self, n: Node, s: &str, raw: &str) -> String {
        if raw.contains('.') {
            return raw.into();
        }
        let ns = parents(n)
            .find(|p| p.kind() == "namespace_declaration")
            .and_then(|p| p.child_by_field_name("name"))
            .map(|n| text(n, s))
            .unwrap_or(&self.file_ns);
        if ns.is_empty() {
            raw.into()
        } else {
            format!("{ns}.{raw}")
        }
    }

    fn owner(&self, n: Node) -> Option<&(i64, String, String)> {
        parents(n).find_map(|a| self.ids.get(&a.id()))
    }

    pub fn declare(
        &mut self,
        db: &Connection,
        path: &str,
        n: Node,
        s: &str,
        aliases: &Paths,
    ) -> Result<()> {
        if n.kind() == "export_statement" {
            if let Some(module_path) = n.child_by_field_name("source").and_then(|node| {
                aliases.resolve(path, text(node, s).trim_matches(['"', char::from(39)]))
            }) {
                let mut walk = n.walk();
                for clause in n
                    .named_children(&mut walk)
                    .filter(|v| v.kind() == "export_clause")
                {
                    let mut w = clause.walk();
                    for spec in clause.named_children(&mut w) {
                        if let Some(id) = spec.child_by_field_name("name") {
                            let original = format!("@{}#{}", module(&module_path), text(id, s));
                            let as_name = text(spec.child_by_field_name("alias").unwrap_or(id), s);
                            let local = module(path);
                            let add = |m: &str| -> Result<()> {
                                db.prepare_cached("insert or ignore into forwards values(?,?,?)")?
                                    .execute(params![path, format!("@{m}#{as_name}"), original])?;
                                Ok(())
                            };
                            add(local)?;
                            if Path::new(local).file_name().is_some_and(|v| v == "index") {
                                add(Path::new(local)
                                    .parent()
                                    .unwrap_or(Path::new(""))
                                    .to_string_lossy()
                                    .as_ref())?;
                            }
                        }
                    }
                }
            }
        }
        if n.kind() == "import_statement" {
            if let Some(source) = n.child_by_field_name("source") {
                let raw = text(source, s).trim_matches(['"', char::from(39)]);
                if let Some(target) = aliases.resolve(path, raw) {
                    let mut walk = n.walk();
                    for clause in n
                        .named_children(&mut walk)
                        .filter(|x| x.kind() == "import_clause")
                    {
                        let mut cursor = clause.walk();
                        for item in clause.named_children(&mut cursor) {
                            let mut add = |local: Node, foreign: &str| {
                                self.imports.insert(
                                    text(local, s).into(),
                                    (module(&target).into(), foreign.into()),
                                );
                            };
                            match item.kind() {
                                "identifier" => add(item, "default"),
                                "namespace_import" => {
                                    if let Some(id) = item.named_child(0) {
                                        add(id, "*")
                                    }
                                }
                                "named_imports" => {
                                    let mut w = item.walk();
                                    for spec in item.named_children(&mut w) {
                                        if let Some(id) = spec.child_by_field_name("name") {
                                            add(
                                                spec.child_by_field_name("alias").unwrap_or(id),
                                                text(id, s),
                                            );
                                        }
                                    }
                                }
                                _ => (),
                            }
                        }
                    }
                }
            }
        }
        if matches!(
            n.kind(),
            "required_parameter" | "optional_parameter" | "public_field_definition"
        ) {
            if let (Some(id), Some(annotation)) = (
                n.child_by_field_name("pattern")
                    .or_else(|| n.child_by_field_name("name")),
                n.child_by_field_name("type"),
            ) {
                let ty = text(annotation, s).trim_start_matches(':').trim();
                let property = n.kind() == "public_field_definition"
                    || ["private ", "public ", "protected ", "readonly "]
                        .iter()
                        .any(|x| text(n, s).starts_with(x));
                if ty.len() < 128
                    && ty.chars().all(|c| c.is_alphanumeric() || c == '_')
                    && id.byte_range().len() < 128
                {
                    let raw = text(id, s);
                    if let Some(f) = n.parent().and_then(|p| p.parent()) {
                        self.lex
                            .entry(f.id())
                            .or_default()
                            .insert(raw.into(), format!("new:{ty}"));
                    }
                    if property {
                        if let Some((_, _, class)) = self.owner(n) {
                            let name = format!("{class}.{raw}");
                            self.fields.insert(name, ty.into());
                        }
                    }
                }
            }
        }
        if matches!(
            n.kind(),
            "formal_parameters" | "parameter_list" | "arrow_function"
        ) {
            if let Some(params) = n
                .child_by_field_name("parameter")
                .or_else(|| n.parent().filter(|_| n.kind() != "arrow_function"))
            {
                let mut w = n.walk();
                let vars = n.named_children(&mut w).filter_map(|v| match v.kind() {
                    "required_parameter" | "optional_parameter" => v.child_by_field_name("pattern"),
                    "parameter" => v.child_by_field_name("name"),
                    "identifier" if n.kind() != "arrow_function" || v == params => Some(v),
                    _ => None,
                });
                for var in vars {
                    if var.byte_range().len() <= 128 {
                        self.lex
                            .entry(if n.kind() == "arrow_function" {
                                n.id()
                            } else {
                                params.id()
                            })
                            .or_default()
                            .insert(text(var, s).into(), String::new());
                    }
                }
            }
        }
        // A reassigned callback cannot safely be linked to its initializer.
        if n.kind() == "assignment_expression" {
            if let Some(var) = n
                .child_by_field_name("left")
                .filter(|v| v.kind() == "identifier")
            {
                for p in parents(n) {
                    if let Some(target) = self
                        .lex
                        .get_mut(&p.id())
                        .and_then(|m| m.get_mut(text(var, s)))
                    {
                        if target.starts_with('!') {
                            *target = "reassigned:".into()
                        }
                        break;
                    }
                }
            }
        }
        if n.kind() == "extends_clause" {
            if let (Some((_, _, class)), Some(base)) = (
                self.owner(n),
                n.child_by_field_name("value").or_else(|| n.named_child(0)),
            ) {
                if base.kind() == "identifier" && !class.is_empty() {
                    let name = text(base, s);
                    let source = self.imports.get(name).map_or_else(
                        || format!("{path}#{name}."),
                        |(f, id)| format!("@{f}#{id}."),
                    );
                    let mut stmt =
                        db.prepare_cached("insert or ignore into forwards values(?,?,?)")?;
                    stmt.execute(params![path, format!("{path}#{class}."), source])?;
                    stmt.execute(params![path, format!("@{}#{class}.", module(path)), source])?;
                    let key = Path::new(module(path));
                    if key.file_name().is_some_and(|v| v == "index") {
                        if let Some(dir) = key.parent() {
                            stmt.execute(params![
                                path,
                                format!("@{}#{class}.", dir.display()),
                                source
                            ])?;
                        }
                    }
                }
            }
        }
        if n.kind() == "variable_declarator" && !path.ends_with(".cs") {
            if let (Some(scope), Some(var), Some(annotation)) = (
                block(n),
                n.child_by_field_name("name"),
                n.child_by_field_name("type"),
            ) {
                let name = text(var, s);
                let ty = text(annotation, s)
                    .trim_start_matches(':')
                    .trim()
                    .trim_end_matches("| undefined")
                    .trim();
                if name.len() < 128
                    && ty.len() < 128
                    && ty.chars().all(|c| c.is_alphanumeric() || c == '_')
                {
                    self.lex
                        .entry(scope)
                        .or_default()
                        .insert(name.into(), format!("new:{ty}"));
                }
            }
            if let (Some(scope), Some(var), Some(value)) = (
                block(n),
                n.child_by_field_name("name"),
                n.child_by_field_name("value"),
            ) {
                let local = text(var, s);
                if var.kind() == "identifier" && local.len() <= 128 {
                    let mut dest = self
                        .lex
                        .get(&scope)
                        .and_then(|v| v.get(local))
                        .cloned()
                        .unwrap_or_default();
                    if value.kind() == "identifier" {
                        let source = text(value, s);
                        if let Some(binding) = parents(n)
                            .find_map(|p| self.lex.get(&p.id()).and_then(|m| m.get(source)))
                        {
                            dest.clone_from(binding);
                        }
                    } else if value.kind() == "new_expression" {
                        if let Some(ctor) = value
                            .child_by_field_name("constructor")
                            .filter(|x| x.kind() == "identifier")
                        {
                            dest = format!("new:{}", text(ctor, s));
                        }
                    } else if value.kind() == "member_expression"
                        && text(value, s).starts_with("this.")
                        && value.byte_range().len() <= 128
                    {
                        dest = format!("field:{}", &text(value, s)[5..]);
                    } else if value.kind() == "binary_expression"
                        && value
                            .child_by_field_name("operator")
                            .is_some_and(|o| o.kind() == "??")
                    {
                        if let Some(fallback) = value
                            .child_by_field_name("right")
                            .filter(|x| x.kind() == "identifier")
                        {
                            dest = format!("maybe:{}", text(fallback, s));
                        }
                    }
                    self.lex
                        .entry(scope)
                        .or_default()
                        .insert(local.into(), dest);
                }
                if var.kind() == "object_pattern" {
                    let call = if value.kind() == "await_expression" {
                        value.named_child(0)
                    } else {
                        Some(value)
                    };
                    let target = call
                        .filter(|v| {
                            v.kind() == "call_expression"
                                && v.child_by_field_name("function")
                                    .is_some_and(|f| matches!(text(f, s), "require" | "import"))
                        })
                        .and_then(|x| x.child_by_field_name("arguments"))
                        .and_then(|a| a.named_child(0))
                        .filter(|x| x.kind() == "string")
                        .and_then(|x| {
                            aliases.resolve(path, text(x, s).trim_matches(['"', char::from(39)]))
                        });
                    let mut walk = var.walk();
                    for v in var.named_children(&mut walk) {
                        let (key, value) = match v.kind() {
                            "shorthand_property_identifier_pattern" => (v, v),
                            "pair_pattern" => {
                                match (v.child_by_field_name("key"), v.child_by_field_name("value"))
                                {
                                    (Some(k), Some(v)) => (k, v),
                                    _ => continue,
                                }
                            }
                            _ => continue,
                        };
                        if value.byte_range().len() > 128 {
                            continue;
                        }
                        let dest = target
                            .as_ref()
                            .map(|t| format!("@{}#{}", module(t), text(key, s)))
                            .unwrap_or_default();
                        self.lex
                            .entry(scope)
                            .or_default()
                            .insert(text(value, s).into(), dest);
                    }
                }
            }
        }
        if n.kind() == "file_scoped_namespace_declaration" {
            if let Some(id) = n.child_by_field_name("name") {
                self.file_ns = text(id, s).into()
            }
        }
        let Some(id) = named(n) else { return Ok(()) };
        let local = text(id, s);
        if local.len() > 128
            || !local
                .chars()
                .all(|c| c.is_alphanumeric() || "_$#".contains(c))
        {
            return Ok(());
        }
        let name = match self.owner(n) {
            Some((_, outer, _)) => format!("{outer}.{local}"),
            None => local.into(),
        };
        if name.len() > 384 {
            return Ok(());
        }
        let kind = category(n);
        let class = if kind == "class" {
            name.clone()
        } else {
            self.owner(n).map_or_else(String::new, |v| v.2.clone())
        };
        let row = db
            .prepare_cached(
                "insert into defs(path,name,line,kind,col,utf16,leaf) values(?,?,?,?,?,?,?)",
            )?
            .insert(params![
                path,
                name,
                id.start_position().row + 1,
                kind,
                id.start_position().column + 1,
                crate::lsp::utf16(s, id.start_byte(), id.start_position().column),
                local
            ])?;
        let mut bind = db.prepare_cached("insert or ignore into bindings(key,id) values(?,?)")?;
        bind.execute(params![format!("{path}#{name}"), row])?;
        if path.ends_with(".cs") && kind == "interface" {
            bind.execute(params![format!("cs:{}", self.cs_name(n, s, &name)), row])?;
        }
        if !path.ends_with(".cs") {
            if matches!(kind, "fn" | "class")
                && !n.parent().is_some_and(|x| {
                    matches!(x.kind(), "public_field_definition" | "field_definition")
                })
            {
                if let Some(b) = block(n) {
                    let stable = format!(
                        "!{path}#{}#{local}",
                        parents(n).find(|a| a.id() == b).unwrap().start_byte()
                    );
                    bind.execute(params![stable, row])?;
                    self.lex.entry(b).or_default().insert(
                        local.into(),
                        if kind == "class" {
                            format!("{path}#{name}")
                        } else {
                            stable
                        },
                    );
                }
            }
            let mut outer = n;
            while let Some(p) = outer.parent() {
                if p.kind() == "export_statement" {
                    let default = p.child(1).is_some_and(|x| x.kind() == "default");
                    let symbol = if default {
                        format!("default{}", &name[name.find('.').unwrap_or(name.len())..])
                    } else {
                        name.clone()
                    };
                    let key = module(path);
                    bind.execute(params![format!("@{key}#{symbol}"), row])?;
                    if Path::new(key).file_name().is_some_and(|x| x == "index") {
                        let dir = Path::new(key).parent().unwrap_or(Path::new(""));
                        bind.execute(params![format!("@{}#{symbol}", dir.display()), row])?;
                    }
                    break;
                }
                if !matches!(
                    p.kind(),
                    "lexical_declaration"
                        | "variable_declaration"
                        | "variable_declarator"
                        | "class_body"
                        | "class_declaration"
                        | "interface_body"
                        | "interface_declaration"
                ) {
                    break;
                }
                outer = p;
            }
        }
        self.ids.insert(n.id(), (row, name, class));
        Ok(())
    }

    pub fn site(&mut self, db: &Connection, path: &str, n: Node, s: &str) -> Result<()> {
        let (callee, kind) = match n.kind() {
            "call_expression" | "invocation_expression" => {
                (n.child_by_field_name("function"), "call")
            }
            "new_expression" => (n.child_by_field_name("constructor"), "call"),
            "object_creation_expression" => (n.child_by_field_name("type"), "call"),
            "implements_clause" | "base_list" => {
                let mut w = n.walk();
                for target in n.named_children(&mut w) {
                    if target.byte_range().len() <= 128 {
                        let ty = text(target, s);
                        let key = if path.ends_with(".cs") {
                            self.cs_name(n, s, ty)
                        } else {
                            ty.into()
                        };
                        self.record(db, path, n, &key, "impl", None)?;
                    }
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        if let Some(callee) = callee {
            let expression = text(callee, s);
            if expression.len() > 256 {
                return Ok(());
            }
            let clean = expression.replace("?.", ".");
            let raw = clean.as_str();
            if raw.len() <= 160
                && raw
                    .chars()
                    .all(|c| c.is_alphanumeric() || "._$#".contains(c))
            {
                let pos = if path.ends_with(".cs") || path.ends_with(".vue") {
                    None
                } else {
                    let size = raw.rsplit('.').next().unwrap_or(raw).len();
                    callee
                        .end_position()
                        .column
                        .checked_sub(size)
                        .and_then(|col| crate::lsp::utf16(s, callee.end_byte() - size, col))
                        .map(|col| (callee.end_position().row + 1, col))
                };
                self.record(db, path, n, raw, kind, pos)?;
            }
        }
        Ok(())
    }

    fn record(
        &mut self,
        db: &Connection,
        path: &str,
        n: Node,
        raw: &str,
        kind: &str,
        position: Option<(usize, usize)>,
    ) -> Result<()> {
        let (owner, _scope, class) = if let Some(info) = self.owner(n) {
            info.clone()
        } else {
            let id = match self.global {
                Some(i) => i,
                None => {
                    let i = db
                        .prepare_cached(
                            "insert into defs(path,name,line,kind) values(?,'<module>',1,'file')",
                        )?
                        .insert([path])?;
                    self.global = Some(i);
                    i
                }
            };
            (id, String::new(), String::new())
        };
        let (head, rest) = raw.split_once('.').unwrap_or((raw, ""));
        let member = if head == "this" {
            rest.split_once('.').and_then(|(field, method)| {
                self.fields
                    .get(&format!("{class}.{field}"))
                    .map(|ty| (ty, method))
            })
        } else {
            None
        };
        let rest = member.map_or(rest, |v| v.1);
        let found = parents(n).find_map(|p| self.lex.get(&p.id()).and_then(|m| m.get(head)));
        let join = |key: String| {
            if rest.is_empty() {
                key
            } else {
                format!("{key}.{rest}")
            }
        };
        let resolve = |id: &str| match self.imports.get(id) {
            Some((source, sym)) if sym == "*" => format!("@{source}#{rest}"),
            Some((source, sym)) => join(format!("@{source}#{sym}")),
            None => join(format!("{path}#{id}")),
        };
        let mut kind = kind;
        let target = if path.ends_with(".cs") && kind == "impl" {
            format!("cs:{raw}")
        } else if let Some((ty, _)) = member {
            resolve(ty)
        } else if let Some(binding) = found {
            if binding == "reassigned:" {
                String::new()
            } else if let Some(field) = binding.strip_prefix("field:") {
                self.fields
                    .get(&format!("{class}.{field}"))
                    .filter(|_| !rest.is_empty())
                    .map_or_else(String::new, |ty| resolve(ty))
            } else if let Some(ctor) = binding.strip_prefix("new:") {
                if rest.is_empty() {
                    String::new()
                } else {
                    resolve(ctor)
                }
            } else if let Some(fallback) = binding.strip_prefix("maybe:") {
                kind = "possible";
                resolve(fallback)
            } else if binding.is_empty() {
                String::new()
            } else {
                join(binding.clone())
            }
        } else if head == "this" && !class.is_empty() {
            format!("{path}#{class}.{rest}")
        } else if path.ends_with(".cs") && rest.is_empty() && !class.is_empty() && kind == "call" {
            format!("{path}#{class}.{raw}")
        } else {
            resolve(head)
        };
        let key = if target.is_empty() {
            format!("?{raw}")
        } else {
            target
        };
        db.prepare_cached("insert or ignore into sites(owner,kind,target,label,line,pos,leaf) values(?,?,?,?,?,?,?)")?
            .execute(params![
                owner,
                kind,
                key,
                raw,
                position.map_or(n.start_position().row + 1, |x| x.0),
                position
                    .filter(|_| found.is_none_or(|v| v != "reassigned:"))
                    .map(|x| x.1),
                raw.rsplit('.').next()
            ])?;
        Ok(())
    }
}

// Rebuild only aliases after an edit. Direct bindings and call sites stay incremental.
pub fn reexports(db: &Connection) -> Result<()> {
    db.execute("delete from bindings where derived=1", [])?;
    for _ in 0..4 {
        let added = db.execute(
            "insert or ignore into bindings(key,id,derived)
            select f.alias||substr(b.key,length(f.target)+1),b.id,1
            from forwards f join bindings b on b.key>=f.target and b.key<f.target||char(1114111)
            where (b.key=f.target or substr(b.key,length(f.target)+1,1)='.' or substr(f.target,-1)='.')
            and not exists(select 1 from bindings other where other.key=f.alias||substr(b.key,length(f.target)+1) and derived=0)",
            [],
        )?;
        if added == 0 {
            break;
        }
    }
    Ok(())
}
