mod index;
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
    for (name, desc, props, required) in [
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
            json!({"note":string}),
            vec!["note"],
        ),
        (
            "tuck_status",
            "Refresh index and count files and notes",
            json!({}),
            vec![],
        ),
    ] {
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
        db.execute("insert or ignore into memory(note) values(?)", [note])?;
        return Ok("Saved".into());
    }
    let changed = index::sync(db, root)?;
    match name {
        "tuck_status" => {
            return Ok(db.query_row(
                "select count(*),(select count(*) from memory) from files",
                [],
                |r| {
                    Ok(format!(
                        "files={} notes={} reindexed={changed}",
                        r.get::<_, usize>(0)?,
                        r.get::<_, usize>(1)?
                    ))
                },
            )?)
        }
        "tuck_read" => {
            let path = field("path")?;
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
                let mut st = db.prepare("select note from memory order by id desc")?;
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
            while let Some(r) = rows.next()? {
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
                let v = match p["protocolVersion"].as_str() {
                    Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18")) => v,
                    _ => "2025-11-25",
                };
                res["result"] = json!({"protocolVersion":v,"capabilities":{"tools":{}},"serverInfo":{"name":"Tuck","version":env!("CARGO_PKG_VERSION")}})
            }
            Some("ping") => res["result"] = json!({}),
            Some("tools/list") => res["result"] = tools(),
            Some("tools/call") => {
                let result = call(
                    db,
                    root,
                    p["name"].as_str().unwrap_or_default(),
                    &p["arguments"],
                );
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
        "serve" | "index" | "status" | "context" | "search" | "read" | "remember" | "forget"
    ) {
        println!("tuck [--root DIR] serve|index|status|search QUERY|context QUERY|read PATH|remember NOTE|forget NOTE");
        return Ok(());
    }
    let mut db = index::open(&root)?;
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
            &json!({"query":arg,"note":arg,"path":arg})
        )?
    );
    Ok(())
}
