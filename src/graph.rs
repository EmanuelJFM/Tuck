use crate::index::MODULE_EXTS;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection};
use std::path::Path;
use tree_sitter::Node;

pub fn init(db: &Connection) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    let version: i32 = tx.query_row("pragma user_version", [], |r| r.get(0))?;
    ensure!(version <= 7, "Index from a newer Tuck version");
    if version < 3 {
        // Only discard derived data. The first sync re-parses unchanged sources
        // and restores file hashes before evaluating the note anchors.
        tx.execute_batch("
        drop view if exists edges;
        drop table if exists imports;
        drop table if exists types;
        create table imports(src text,target text,kind text,primary key(src,target,kind)) without rowid;
        create index reverse_imports on imports(target,src);
        create table types(name text,path text,primary key(name,path)) without rowid;
        create index types_by_path on types(path);
        create table if not exists anchors(note text primary key references memory(note) on delete cascade,path text,digest text);
        create view edges as
          select src,target as dst,kind from imports join files on files.path=target where kind!='cs'
          union all select src,types.path,'module' from imports join types on imports.target=types.name
          where kind='cs' and src<>types.path;
        create view if not exists notes as select m.*,a.path,
          (a.path is not null and a.digest is not f.digest) stale from memory m left join anchors a on a.note=m.note left join files f on a.path=f.path;
        update files set stamp='',digest='';
        pragma user_version=3;")?;
    }
    if version < 4 {
        tx.execute_batch(crate::symbols::SCHEMA)?;
        tx.execute_batch("update files set stamp='',digest='';pragma user_version=4;")?;
    }
    if version < 5 {
        tx.execute_batch(crate::lsp::MIGRATE)?;
    }
    if version < 6 {
        tx.execute_batch(crate::invalidation::MIGRATE)?;
    }
    if version < 7 {
        // Rebuild derived data once for new parsers and changed module resolution.
        tx.execute_batch("
            drop view edges;
            create view edges as
              select src,target as dst,kind from imports join files on files.path=target
              where kind not in ('cs','nominal')
              union all select src,types.path,'module' from imports join types on imports.target=types.name
              where kind in ('cs','nominal') and src<>types.path;
            update files set stamp='',digest='';
            pragma user_version=7;")?;
    }
    tx.commit()?;
    Ok(())
}

fn literal<'a>(n: Node, s: &'a str) -> Option<&'a str> {
    if n.kind() != "string" {
        return None;
    }
    let value = s[n.byte_range()].trim_matches(['"', char::from(39)]);
    (!value.is_empty()
        && value.len() <= 1024
        && !value.contains([':', '\\'])
        && !value.starts_with('/'))
    .then_some(value)
}

// Static syntax only. File reads and build entries resolve from the workspace,
// whereas JS modules resolve relative to the importer.
pub fn collect(
    db: &Connection,
    path: &str,
    node: Node,
    s: &str,
    aliases: &crate::symbols::Paths,
) -> Result<()> {
    let (source, kind) = match node.kind() {
        "import_statement" | "export_statement" => {
            let direct_type = node.child(1).is_some_and(|n| n.kind() == "type");
            (
                node.child_by_field_name("source"),
                if direct_type { "type" } else { "module" },
            )
        }
        "call_expression" => {
            let Some(f) = node.child_by_field_name("function") else {
                return Ok(());
            };
            let kind = match &s[f.byte_range()] {
                "require" | "import" => "module",
                "readFile"
                | "readFileSync"
                | "fs.readFile"
                | "fs.readFileSync"
                | "fs.promises.readFile" => "resource",
                _ => return Ok(()),
            };
            (
                node.child_by_field_name("arguments")
                    .and_then(|a| a.named_child(0)),
                kind,
            )
        }
        "string"
            if node.parent().is_some_and(|n| {
                n.kind() == "array"
                    && n.parent().is_some_and(|p| {
                        p.kind() == "pair"
                            && p.child_by_field_name("key").is_some_and(|k| {
                                s[k.byte_range()].trim_matches(['"', char::from(39)])
                                    == "entryPoints"
                            })
                    })
            }) =>
        {
            (Some(node), "build")
        }
        _ => return Ok(()),
    };
    let Some(raw) = source.and_then(|n| literal(n, s)) else {
        return Ok(());
    };
    let asset = matches!(kind, "resource" | "build");
    let resolved = if asset {
        crate::query::normalize(raw).ok()
    } else {
        aliases.resolve(path, raw)
    };
    let Some(resolved) = resolved else {
        return Ok(());
    };
    module_edge(db, path, &resolved, kind)
}

pub fn module_edge(db: &Connection, path: &str, resolved: &str, kind: &str) -> Result<()> {
    let asset = matches!(kind, "resource" | "build");
    let base = Path::new(resolved);
    let mut insert = db.prepare_cached("insert or ignore into imports values(?,?,?)")?;
    let mut add = |p: &Path, label: &str| -> Result<()> {
        if p != Path::new(path) {
            insert.execute(params![path, p.to_string_lossy(), label])?;
        }
        Ok(())
    };
    add(base, kind)?;
    if asset {
        return Ok(());
    }
    match base.extension().and_then(|e| e.to_str()) {
        Some(ext @ ("js" | "jsx" | "mjs" | "cjs")) => {
            let variants: &[&str] = match ext {
                "mjs" => &["mts", "d.mts"],
                "cjs" => &["cts", "d.cts"],
                "jsx" => &["tsx", "d.ts"],
                _ => &["ts", "tsx", "d.ts"],
            };
            for v in variants {
                add(
                    &base.with_extension(v),
                    if v.starts_with("d.") { "type" } else { kind },
                )?;
            }
        }
        Some(ext) if MODULE_EXTS.contains(&ext) || matches!(ext, "json" | "css" | "vue") => (),
        _ => {
            for e in MODULE_EXTS
                .iter()
                .chain(["d.ts", "d.mts", "d.cts", "vue"].iter())
            {
                let label = if e.starts_with("d.") { "type" } else { kind };
                add(Path::new(&format!("{}.{e}", base.display())), label)?;
                add(&base.join(format!("index.{e}")), label)?;
            }
        }
    }
    Ok(())
}
