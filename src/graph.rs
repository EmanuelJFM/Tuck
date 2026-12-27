use anyhow::Result;
use rusqlite::{params, Connection};
use std::path::Path;
use tree_sitter::Node;

// Resolve against the current file inventory at query time, including newly added targets.
pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch("begin immediate;
 create table if not exists imports(src text, target text, primary key(src,target)) without rowid;
 create index if not exists reverse_imports on imports(target,src);
 create table if not exists types(name text,path text,primary key(name,path)) without rowid;
 create index if not exists types_by_path on types(path);
 create table if not exists anchors(note text primary key references memory(note) on delete cascade,path text,digest text);
 create view if not exists edges as
 select src,target as dst from imports join files on files.path=target
 union all select src,types.path from imports join types on imports.target=types.name where src<>types.path;
 create view if not exists notes as select m.*,a.path,
 (a.path is not null and a.digest is not f.digest) stale from memory m left join anchors a on a.note=m.note left join files f on a.path=f.path;
 commit;")?;
    if db.query_row("pragma user_version", [], |r| r.get::<_, i32>(0))? == 0 {
        db.execute_batch(
            "begin immediate; update files set stamp='',digest=''; pragma user_version=2; commit;",
        )?;
    }
    Ok(())
}

pub fn collect(db: &Connection, path: &str, ext: &str, node: Node, s: &str) -> Result<()> {
    if ext == "cs" {
        if node.kind() != "identifier" {
            return Ok(());
        }
        let id = &s[node.byte_range()];
        if id.len() > 128 || !id.starts_with(char::is_uppercase) {
            return Ok(());
        }
        let key = format!("cs:{id}");
        if node.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "class_declaration"
                    | "interface_declaration"
                    | "record_declaration"
                    | "enum_declaration"
                    | "struct_declaration"
            ) && p.child_by_field_name("name") == Some(node)
        }) {
            db.execute(
                "insert or ignore into types values(?,?)",
                params![key, path],
            )?;
        } else {
            db.execute(
                "insert or ignore into imports values(?,?)",
                params![path, key],
            )?;
        }
        return Ok(());
    }
    let source = match node.kind() {
        "import_statement" | "export_statement" => node.child_by_field_name("source"),
        "call_expression"
            if node
                .child_by_field_name("function")
                .is_some_and(|f| matches!(&s[f.byte_range()], "require" | "import")) =>
        {
            node.child_by_field_name("arguments")
                .and_then(|a| a.named_child(0))
        }
        _ => None,
    };
    let Some(src) = source.filter(|v| v.kind() == "string") else {
        return Ok(());
    };
    let raw = s[src.byte_range()].trim_matches(['"', char::from(39)]);
    if raw.len() > 1024 || !(raw.starts_with("./") || raw.starts_with("../")) {
        return Ok(());
    }
    let mut base = Path::new(path).parent().unwrap_or(Path::new("")).to_owned();
    for part in raw.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                if !base.pop() {
                    return Ok(());
                }
            }
            _ => base.push(part),
        }
    }
    let mut insert = db.prepare_cached("insert or ignore into imports values(?,?)")?;
    let mut add = |p: &Path| -> Result<()> {
        if p != Path::new(path) {
            insert.execute(params![path, p.to_string_lossy()])?;
        }
        Ok(())
    };
    add(&base)?;
    if base.extension().is_some_and(|e| e == "js") {
        add(&base.with_extension("ts"))?;
    }
    for e in ["ts", "tsx", "js", "jsx", "mjs", "cjs"] {
        add(Path::new(&format!("{}.{e}", base.display())))?;
        add(&base.join(format!("index.{e}")))?;
    }
    Ok(())
}
