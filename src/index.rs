use crate::languages::Format;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::{fs, io::Read, path::Path};
use tree_sitter::Parser;

pub fn open(root: &Path) -> Result<Connection> {
    let home = std::env::var_os("TUCK_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .expect("set TUCK_HOME"),
            )
            .join(".tuck")
        });
    fs::create_dir_all(&home)?;
    let db = Connection::open(home.join(format!(
        "{}.db",
        blake3::hash(root.as_os_str().as_encoded_bytes())
    )))?;
    db.busy_timeout(std::time::Duration::from_secs(30))?;
    db.execute_batch("pragma journal_mode=WAL; pragma cache_size=-2048;
 create table if not exists files(path text primary key, stamp text, digest text);
 create virtual table if not exists docs using fts5(path, line unindexed, body, names);
 create table if not exists memory(id integer primary key, note text unique, created text default current_timestamp);
 create temp table affected(path text primary key) without rowid;
 create temp table seen(path text primary key);")?;
    db.execute_batch("pragma foreign_keys=on;")?;
    crate::graph::init(&db)?;
    crate::lsp::attach(&db)?;
    Ok(db)
}
fn symbols(
    db: &Connection,
    path: &str,
    format: Format,
    s: &str,
    aliases: &crate::symbols::Paths,
    changes: &mut crate::invalidation::Changes,
) -> Result<Vec<(usize, String)>> {
    let Some(lang) = format.grammar() else {
        return Ok(vec![]);
    };
    let mut parser = Parser::new();
    parser.set_language(&lang)?;
    let Some(tree) = parser.parse(s, None) else {
        return Ok(vec![]);
    };
    if format == Format::Vue {
        let scripts = crate::vue::scripts(db, path, tree.root_node(), s, aliases)?;
        drop(tree);
        let mut names = vec![];
        for (script, range) in scripts {
            parser.set_language(&script.grammar().expect("script grammar"))?;
            parser.set_included_ranges(&[range])?;
            if let Some(block) = parser.parse(s, None) {
                names.extend(script_symbols(db, path, s, aliases, &block, false)?);
            }
        }
        return Ok(names);
    }
    if !matches!(
        format,
        Format::Js | Format::Ts | Format::Tsx | Format::Csharp
    ) {
        return crate::polyglot::collect(db, path, format, s, &tree);
    }
    if format != Format::Csharp {
        changes.scope(db, path, tree.root_node(), s)?;
    }
    script_symbols(db, path, s, aliases, &tree, format == Format::Csharp)
}

fn script_symbols(
    db: &Connection,
    path: &str,
    s: &str,
    aliases: &crate::symbols::Paths,
    tree: &tree_sitter::Tree,
    csharp: bool,
) -> Result<Vec<(usize, String)>> {
    let mut out = vec![];
    let mut graph = crate::symbols::File::default();
    let mut c = tree.walk();
    'declarations: loop {
        graph.declare(db, path, c.node(), s, aliases)?;
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'declarations;
            }
        }
    }
    let mut c = tree.walk();
    let mut cs = crate::csharp::Scope::default();
    loop {
        let n = c.node();
        graph.site(db, path, n, s)?;
        if csharp {
            cs.collect(n, s)
        } else {
            crate::graph::collect(db, path, n, s, aliases)?;
        }
        if n.kind().ends_with("_declaration")
            || matches!(
                n.kind(),
                "method_definition" | "variable_declarator" | "method_signature"
            )
        {
            if let Some(name) = n.child_by_field_name("name") {
                if name.byte_range().len() < 128 {
                    out.push((
                        name.start_position().row,
                        name.utf8_text(s.as_bytes()).unwrap_or_default().to_owned(),
                    ))
                }
            }
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                if csharp {
                    cs.save(db, path)?;
                }
                return Ok(out);
            }
        }
    }
}
pub fn sync(db: &mut Connection, root: &Path) -> Result<usize> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("delete from seen", [])?;
    let (aliases, config) = crate::symbols::Paths::load(root)?;
    let mut changed = 0;
    let mut changes = crate::invalidation::Changes::default();
    let walker = ignore::WalkBuilder::new(root)
        .require_git(false)
        .parents(false)
        .git_global(false)
        .add_custom_ignore_filename(".tuckignore")
        .filter_entry(|e| {
            e.depth() == 0
                || e.path().ends_with("src/bin")
                || !matches!(
                    e.file_name().to_str(),
                    Some(
                        "node_modules"
                            | "target"
                            | "bin"
                            | "obj"
                            | "dist"
                            | "build"
                            | "coverage"
                            | "vendor"
                            | "venv"
                            | "__pycache__"
                            | "Pods"
                            | "DerivedData"
                    )
                )
        })
        .build();
    let mut lookup = tx.prepare("select stamp,digest from files where path=?")?;
    let mut mark = tx.prepare("insert into seen values(?)")?;
    for entry in walker {
        let e = entry?;
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let p = e.path();
        let Some(path) = p.strip_prefix(root)?.to_str() else {
            continue;
        };
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        let Some(format) = Format::detect(p) else {
            continue;
        };
        if excluded(path, ext) || path.chars().any(char::is_control) {
            continue;
        }
        let meta = e.metadata()?;
        if meta.len() > 1048576 {
            continue;
        }
        let stamp = format!(
            "{}:{:?}:{}",
            meta.len(),
            meta.modified()?,
            if MODULE_EXTS.contains(&ext) || format == Format::Vue {
                config.as_str()
            } else {
                ""
            }
        );
        let old = lookup
            .query_row([path], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?;
        if old.as_ref().is_none_or(|x| x.0 != stamp) {
            ensure!(p.canonicalize()?.starts_with(root), "outside project");
            let mut b = vec![];
            fs::File::open(p)?.take(1048577).read_to_end(&mut b)?;
            if b.len() > 1048576 || b.contains(&0) {
                continue;
            }
            let Ok(s) = std::str::from_utf8(&b) else {
                continue;
            };
            if s.lines().any(|line| {
                line.contains("-----BEGIN ") && line.trim_end().ends_with("PRIVATE KEY-----")
            }) {
                continue;
            }
            let hash = blake3::hash(&b).to_string();
            if old
                .as_ref()
                .is_none_or(|x| x.1 != hash || x.0.rsplit(':').next() != stamp.rsplit(':').next())
            {
                changed += 1;
                changes.before(&tx, path)?;
                if old.is_some() {
                    tx.prepare_cached("delete from docs where rowid in (select rowid from docs where path match ? and path=?)")?.execute(params![format!("\"{}\"",path.replace('"',"\"\"")),path])?;
                    tx.execute("delete from imports where src=?", [path])?;
                    tx.execute("delete from types where path=?", [path])?;
                    tx.execute("delete from defs where path=?", [path])?;
                    tx.execute("delete from forwards where path=?", [path])?;
                }
                let names = symbols(&tx, path, format, s, &aliases, &mut changes)?;
                let mut lines = s.lines().enumerate().peekable();
                while let Some(&(start, _)) = lines.peek() {
                    let chunk = lines
                        .by_ref()
                        .take(24)
                        .map(|(_, l)| l.chars().take(512).collect::<String>())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let labels = names
                        .iter()
                        .filter(|(i, _)| *i >= start && *i < start + 24)
                        .map(|(_, v)| v.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    tx.prepare_cached("insert into docs values(?,?,?,?)")?
                        .execute(params![path, start + 1, chunk, labels])?;
                }
            }
            tx.prepare_cached("insert or replace into files values(?,?,?)")?
                .execute(params![path, stamp, hash])?;
        }
        mark.execute([path])?;
    }
    drop((lookup, mark));
    let mut removed = false;
    {
        let mut deleted = tx.prepare("select path from files where path not in seen")?;
        for path in deleted.query_map([], |row| row.get::<_, String>(0))? {
            changes.before(&tx, &path?)?;
            removed = true;
        }
    }
    if removed {
        tx.execute("delete from files where path not in seen", [])?;
        tx.execute_batch("delete from docs where path not in seen;delete from imports where src not in seen;delete from types where path not in seen;delete from defs where path not in seen;delete from forwards where path not in seen;")?;
    }
    if removed || changed > 0 {
        crate::symbols::reexports(&tx)?;
    }
    changes.apply(&tx)?;
    tx.commit()?;
    Ok(changed)
}

pub const MODULE_EXTS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"];
fn excluded(path: &str, ext: &str) -> bool {
    let lower = path.to_lowercase();
    let p = Path::new(&lower);
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    if [
        "private_key",
        "composer.lock",
        "yarn.lock",
        "pnpm-lock.yaml",
        "bun.lock",
        "npm-shrinkwrap.json",
        "id_rsa",
        "id_ed25519",
        "kubeconfig",
        "service-account",
        "keystore",
        "appsettings",
        "package-lock.json",
        ".min.",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return true;
    }
    if p.parent().is_some_and(|dir| {
        dir.components().any(|part| {
            matches!(
                part.as_os_str().to_str(),
                Some("secret" | "secrets" | "credentials")
            )
        })
    }) {
        return true;
    }
    if name.contains("secret") || name.contains("credential") {
        // Keep configuration and credential dumps excluded. Allow named source classes.
        let stem = p.file_stem().unwrap_or_default().to_string_lossy();
        let code = ext == "cs" || MODULE_EXTS.contains(&ext);
        return !code
            || ["secret", "secrets", "credential", "credentials"]
                .iter()
                .any(|word| {
                    stem.split(|c: char| !c.is_alphanumeric())
                        .any(|part| part == *word)
                });
    }
    false
}
