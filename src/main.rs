mod csharp;
mod graph;
mod index;
mod invalidation;
mod languages;
mod lsp;
mod polyglot;
mod query;
mod symbols;
mod vue;
use anyhow::{bail, ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value as V};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

fn tools() -> V {
    let string = json!({"type":"string"});
    let budget = json!({"type":"integer","minimum":32,"maximum":8000,"description":"Approximate tokens (3 bytes each)"});
    let mut list = vec![];
    for (name, desc, mut props, required) in [
        (
            "tuck_context",
            "Ranked snippets and project notes",
            json!({"query":string,"budget":budget}),
            vec!["query"],
        ),
        (
            "tuck_search",
            "Find paths, symbol names and chunk starts",
            json!({"query":string,"budget":budget}),
            vec!["query"],
        ),
        (
            "tuck_read",
            "Read indexed lines starting at line (1-based)",
            json!({"path":string,"line":{"type":"integer","minimum":1},"budget":budget}),
            vec!["path"],
        ),
        (
            "tuck_remember",
            "Save a short project decision locally",
            json!({"note":string,"path":string}),
            vec!["note"],
        ),
        (
            "tuck_graph",
            "File graph or symbol relations. Qualify methods as Class.method. Depth 1-4.",
            json!({"path":string,"mode":{"enum":["files","symbols","calls","callers","impact","implementations","unresolved"],"type":"string"},"symbol":string,"depth":{"type":"integer","minimum":1,"maximum":4},"budget":budget,"cursor":{"type":"integer","minimum":0,"description":"Next offset from previous page"}}),
            vec!["path"],
        ),
        (
            "tuck_stale",
            "Review outdated file-linked notes",
            json!({"budget":budget}),
            vec![],
        ),
        (
            "tuck_status",
            "Refresh index and count files and notes",
            json!({}),
            vec![],
        ),
    ] {
        if !matches!(name, "tuck_status" | "tuck_remember") {
            props["dedupe"] = json!({"type":"boolean","description":"Return Unchanged for repeated results in this session"});
        }
        list.push(json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}))
    }
    json!({"tools":list})
}
fn call(db: &mut Connection, root: &Path, name: &str, a: &V) -> Result<String> {
    let field = |k: &str| {
        a[k].as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 2048)
            .context("Missing or invalid text")
    };
    let budget = a
        .get("budget")
        .map_or(Some(1200), V::as_u64)
        .context("Invalid budget")?;
    ensure!((32..=8000).contains(&budget), "Budget must be 32..8000");
    let mut out = String::new();
    let mut append = |s: &str| {
        let mut n = (budget as usize * 3 - out.len()).min(s.len());
        while !s.is_char_boundary(n) {
            n -= 1
        }
        out.push_str(&s[..n]);
        out.len() + 4 < budget as usize * 3
    };
    if name == "tuck_remember" {
        let note = field("note")?;
        ensure!(
            !note.contains("PRIVATE KEY") && !note.contains("ghp_"),
            "Sensitive note"
        );
        if a.get("path").is_some() {
            let path = query::normalize(field("path")?)?;
            index::sync(db, root)?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let digest: String = tx
                .query_row("select digest from files where path=?", [&path], |r| {
                    r.get(0)
                })
                .context("Path not indexed")?;
            tx.execute("insert or ignore into memory(note) values(?)", [note])?;
            tx.execute(
                "insert or replace into anchors values(?,?,?)",
                rusqlite::params![note, path, digest],
            )?;
            tx.commit()?;
        } else {
            db.execute("insert or ignore into memory(note) values(?)", [note])?;
        }
        return Ok("Saved".into());
    }
    let changed = index::sync(db, root)?;
    match name {
        "tuck_graph" => {
            let cursor = a
                .get("cursor")
                .map_or(Some(0), V::as_u64)
                .context("INVALID_CURSOR")?;
            return query::page(
                db,
                root,
                field("path")?,
                cursor.try_into()?,
                budget as usize * 3,
                a,
            );
        }
        "tuck_stale" => {
            let mut st = db.prepare("select path,note from notes where stale order by id desc")?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                if !append(&format!(
                    "{}: {}\n",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?
                )) {
                    break;
                }
            }
        }
        "tuck_status" => {
            let lsp = lsp::status(db, root)?;
            return Ok(db.query_row(
                "select count(*),(select count(*) from memory) from files",
                [],
                |r| {
                    Ok(format!(
                        "files={} notes={} reindexed={changed} lsp={lsp}",
                        r.get::<_, usize>(0)?,
                        r.get::<_, usize>(1)?
                    ))
                },
            )?);
        }
        "tuck_read" => {
            let path = query::normalize(field("path")?)?;
            let start = a
                .get("line")
                .map_or(Some(1), V::as_u64)
                .context("Invalid line")?;
            ensure!((1..=1048577).contains(&start), "Invalid line");
            let mut st = db.prepare(
                "select line,body from docs where path=? and line+24>? order by line limit 128",
            )?;
            let mut rows = st.query(rusqlite::params![path, start])?;
            'chunks: while let Some(r) = rows.next()? {
                let line = r.get::<_, u64>(0)?;
                for (i, s) in r.get::<_, String>(1)?.split('\n').enumerate() {
                    let n = line + i as u64;
                    if n >= start && !append(&format!("{n} {s}\n")) {
                        break 'chunks;
                    }
                }
            }
        }
        "tuck_context" | "tuck_search" => {
            let q = field("query")?;
            let terms = q
                .split(|c: char| !c.is_alphanumeric())
                .filter(|s| !s.is_empty())
                .take(12)
                .collect::<Vec<_>>();
            ensure!(!terms.is_empty(), "Use words");
            if name == "tuck_context" {
                let mut st =
                    db.prepare("select note from notes where not stale order by id desc")?;
                let mut count = 0;
                for row in st.query_map([], |r| r.get::<_, String>(0))? {
                    let note = row?;
                    if terms
                        .iter()
                        .any(|t| note.to_lowercase().contains(&t.to_lowercase()))
                    {
                        append(&format!(
                            "note {}\n",
                            note.chars().take(240).collect::<String>()
                        ));
                        count += 1;
                        if count == 3 {
                            break;
                        }
                    }
                }
            }
            let expr = terms
                .iter()
                .map(|t| format!("\"{t}\"*"))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut st=db.prepare("select path,line,names,snippet(docs,2,'','','…',42) from docs where docs match ? order by bm25(docs,3,0,1,6) limit 40")?;
            let mut rows = st.query([expr])?;
            let mut paths = std::collections::HashSet::new();
            while let Some(r) = rows.next()? {
                if name == "tuck_context"
                    && terms.len() == 1
                    && !paths.insert(r.get::<_, String>(0)?)
                {
                    continue;
                }
                let detail = if name == "tuck_search" { 2 } else { 3 };
                if !append(&format!(
                    "{}:{} {}\n",
                    r.get::<_, String>(0)?,
                    r.get::<_, usize>(1)?,
                    r.get::<_, String>(detail)?
                )) {
                    break;
                }
            }
        }
        _ => bail!("Unknown tool"),
    }
    Ok(if out.is_empty() {
        "No matches".into()
    } else {
        out
    })
}
fn serve(db: &mut Connection, root: &Path) -> Result<()> {
    let mut recent = std::collections::VecDeque::new();
    for line in io::stdin().lock().lines() {
        let parsed = serde_json::from_str::<V>(&line?);
        let valid = parsed.is_ok();
        let req = parsed.unwrap_or_default();
        if req.get("id").is_none() && req["method"].is_string() {
            continue;
        }
        let mut res = json!({"jsonrpc":"2.0","id":req["id"]});
        let p = &req["params"];
        match req["method"].as_str() {
            Some("initialize") => {
                let v = p["protocolVersion"]
                    .as_str()
                    .filter(|v| {
                        matches!(
                            *v,
                            "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                        )
                    })
                    .unwrap_or("2025-11-25");
                res["result"] = json!({"protocolVersion":v,"capabilities":{"tools":{}},"serverInfo":{"name":"Tuck","version":env!("CARGO_PKG_VERSION")}})
            }
            Some("ping") => res["result"] = json!({}),
            Some("tools/list") => res["result"] = tools(),
            Some("tools/call") => {
                let mut result = call(
                    db,
                    root,
                    p["name"].as_str().unwrap_or_default(),
                    &p["arguments"],
                );
                if p["arguments"]["dedupe"] == true
                    && !matches!(p["name"].as_str(), Some("tuck_remember" | "tuck_status"))
                {
                    if let Ok(text) = &mut result {
                        let key = blake3::hash(p.to_string().as_bytes());
                        let value = blake3::hash(text.as_bytes());
                        if let Some(pos) = recent.iter().position(|&(k, _)| k == key) {
                            if recent.remove(pos) == Some((key, value)) {
                                *text = "Unchanged".into();
                            }
                        }
                        recent.push_back((key, value));
                        if recent.len() > 64 {
                            recent.pop_front();
                        }
                    }
                }
                res["result"] = json!({"isError":result.is_err(),"content":[{"type":"text","text":result.unwrap_or_else(|e|e.to_string())}]});
            }
            Some(_) => res["error"] = json!({"code":-32601,"message":"Unknown method"}),
            None => {
                res["error"] =
                    json!({"code":if valid{-32600}else{-32700},"message":"Invalid request"})
            }
        }
        println!("{res}");
        io::stdout().flush()?;
    }
    Ok(())
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1).peekable();
    let root = if args.peek().is_some_and(|v| v == "--root") {
        args.next();
        std::path::PathBuf::from(args.next().context("Missing root")?).canonicalize()?
    } else {
        std::env::current_dir()?.canonicalize()?
    };
    ensure!(root.is_dir(), "Invalid root");
    let cmd = args.next().unwrap_or_default();
    if !matches!(
        cmd.as_str(),
        "serve"
            | "index"
            | "status"
            | "context"
            | "search"
            | "read"
            | "remember"
            | "forget"
            | "graph"
            | "stale"
            | "pin"
    ) {
        println!("tuck [--root DIR] serve|index|status|search QUERY|context QUERY|read PATH|remember NOTE|forget NOTE|graph PATH [--mode files|symbols|calls|callers|impact|implementations|unresolved] [--symbol NAME] [--depth N] [--budget N] [--cursor N]|pin PATH NOTE|stale");
        return Ok(());
    }
    let mut db = index::open(&root)?;
    if cmd == "pin" {
        let path = args.next().context("Missing path")?;
        println!(
            "{}",
            call(
                &mut db,
                &root,
                "tuck_remember",
                &json!({"path":path,"note":args.collect::<Vec<_>>().join(" ")})
            )?
        );
        return Ok(());
    }
    if cmd == "graph" {
        let mut parts = vec![];
        let mut request = json!({});
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--mode" | "--symbol" => {
                    request[&arg[2..]] = json!(args.next().context("Missing value")?)
                }
                "--budget" | "--cursor" | "--depth" => {
                    request[&arg[2..]] =
                        json!(args.next().context("Missing number")?.parse::<u64>()?)
                }
                _ => parts.push(arg),
            }
        }
        request["path"] = json!(parts.join(" "));
        println!("{}", call(&mut db, &root, "tuck_graph", &request)?);
        return Ok(());
    }
    let arg = args.collect::<Vec<_>>().join(" ");
    if cmd == "serve" {
        return serve(&mut db, &root);
    }
    if cmd == "forget" {
        println!(
            "deleted={}",
            db.execute("delete from memory where note=?", [arg])?
        );
        return Ok(());
    }
    let name = if cmd == "index" { "status" } else { &cmd };
    println!(
        "{}",
        call(
            &mut db,
            &root,
            &format!("tuck_{name}"),
            &if cmd == "remember" {
                json!({"note":arg})
            } else {
                json!({"query":arg,"path":arg})
            }
        )?
    );
    Ok(())
}
