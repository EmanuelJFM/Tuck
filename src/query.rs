//! Paths are project-relative. Only paths already in the index can return edges.
use crate::index;
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use std::path::{Component, Path, PathBuf};

pub fn normalize(input: &str) -> Result<String> {
    ensure!(
        !input.chars().any(char::is_control) && !input.contains(':'),
        "INVALID_PATH"
    );
    let mut path = PathBuf::new();
    for part in Path::new(&input.replace('\\', "/")).components() {
        match part {
            Component::Normal(p) => path.push(p),
            Component::CurDir => (),
            Component::ParentDir if path.pop() => (),
            _ => anyhow::bail!("INVALID_PATH"),
        }
    }
    Ok(path.to_string_lossy().into_owned())
}

fn indexed(db: &Connection, path: &str) -> Result<bool> {
    Ok(db.query_row(
        "select exists(select 1 from files where path=?)",
        [path],
        |r| r.get(0),
    )?)
}

fn resolve(db: &Connection, root: &Path, input: &str) -> Result<String> {
    let path = normalize(input)?;
    if indexed(db, &path)? {
        return Ok(path);
    }
    let mut current = root.to_path_buf();
    for part in Path::new(&path).components() {
        current.push(part);
        match current.symlink_metadata() {
            Ok(m) if m.is_symlink() => anyhow::bail!("EXCLUDED"),
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => anyhow::bail!("NOT_FOUND"),
            Err(_) => anyhow::bail!("UNAVAILABLE"),
        }
    }
    if current.is_dir() {
        for ext in index::MODULE_EXTS {
            let candidate = Path::new(&path).join(format!("index.{ext}"));
            let key = candidate.to_string_lossy();
            if indexed(db, &key)? {
                return Ok(key.into_owned());
            }
        }
        anyhow::bail!("NO_INDEX_MODULE")
    }
    ensure!(
        index::supported(current.extension().and_then(|e| e.to_str()).unwrap_or("")),
        "UNSUPPORTED"
    );
    anyhow::bail!("EXCLUDED")
}

fn footer(total: usize, offset: usize, count: usize) -> String {
    let next = offset + count;
    let mut line = format!("total={total} returned={count} remaining={}", total - next);
    if next < total {
        line.push_str(&format!(" cursor={next}"))
    }
    line
}

// Keep the count and page in one SQLite snapshot. The cursor is an offset
// in the ordered edge set. Restart at zero after editing the project.
pub fn page(
    db: &mut Connection,
    root: &Path,
    input: &str,
    offset: usize,
    limit: usize,
    a: &serde_json::Value,
) -> Result<String> {
    let path = resolve(db, root, input)?;
    let depth = a
        .get("depth")
        .map_or(
            Some(if a["mode"] == "impact" { 3 } else { 1 }),
            serde_json::Value::as_u64,
        )
        .context("INVALID_DEPTH")?;
    ensure!((1..=4).contains(&depth), "INVALID_DEPTH");
    let mode = a
        .get("mode")
        .map_or(
            Some(if a.get("symbol").is_some() {
                "calls"
            } else {
                "files"
            }),
            serde_json::Value::as_str,
        )
        .context("INVALID_MODE")?;
    let symbol = a
        .get("symbol")
        .map_or(Some(""), serde_json::Value::as_str)
        .context("INVALID_SYMBOL")?;
    ensure!(symbol.len() <= 384, "INVALID_SYMBOL");
    if !symbol.is_empty() && matches!(mode, "calls" | "callers" | "impact" | "unresolved") {
        crate::lsp::auto(db, root, &path, symbol, mode, depth);
    }
    let tx = db.transaction()?;
    if mode != "files" {
        return symbol_page(&tx, &path, mode, symbol, depth, offset, limit);
    }
    ensure!(symbol.is_empty() && depth == 1, "INVALID_MODE");
    let edges = "select dir,other,group_concat(kind order by kind) from (select '->' as dir,dst as other,kind from edges where src=?1
               union select '<-',src,kind from edges where dst=?1) group by dir,other";
    let total: usize = tx.query_row(&format!("select count(*) from ({edges})"), [&path], |r| {
        r.get(0)
    })?;
    ensure!(offset <= total, "INVALID_CURSOR");
    if total == 0 {
        return Ok("NO_EDGES total=0 returned=0 remaining=0".into());
    }
    let mut stmt = tx.prepare(&format!("{edges} order by 1,2,3 limit -1 offset ?2"))?;
    let records = stmt.query_map(rusqlite::params![path, offset], |r| {
        let dir: String = r.get(0)?;
        let other: String = r.get(1)?;
        let kind: String = r.get(2)?;
        let tag = if kind == "module" {
            String::new()
        } else {
            format!("[{kind}] ")
        };
        Ok(format!("{dir} {tag}{other}\n"))
    })?;
    pack(records, total, offset, limit)
}

fn symbol_page(
    tx: &Connection,
    path: &str,
    mode: &str,
    symbol: &str,
    depth: u64,
    offset: usize,
    limit: usize,
) -> Result<String> {
    if mode == "symbols" {
        let mut stmt=tx.prepare("select line,name,kind||' c'||col,count(*) over() from defs where path=?1 and (?2='' or name=?2) order by line,name,id")?;
        return lines(
            &mut stmt,
            rusqlite::params![path, symbol],
            offset,
            limit,
            "NO_SYMBOLS",
        );
    }
    let id = symbol_id(tx, path, symbol)?;
    if mode == "unresolved" {
        let mut stmt=tx.prepare("select line,label,'?',count(*) over() from sites s where owner=?1 and kind='call' and (select count(*) from bindings b where b.key=s.target)<>1 and not exists(select 1 from semantic sem where sem.owner=s.owner and sem.target=s.target and ?2) order by line,label")?;
        return lines(
            &mut stmt,
            rusqlite::params![id, crate::lsp::enabled()],
            offset,
            limit,
            "NO_UNRESOLVED",
        );
    }
    let (from, to, kind) = match mode {
        "calls" => ("owner", "dest", "call"),
        "callers" => ("dest", "owner", "call"),
        "impact" => ("dest", "owner", "impact"),
        "implementations" => ("dest", "owner", "impl"),
        _ => anyhow::bail!("INVALID_MODE"),
    };
    // UNION collapses repeated visits at each level. Bound expansion independently
    // of page size; report overflow rather than pretending a partial graph is complete.
    let predicate = match kind {
        "impact" => "e.kind in ('call','possible')",
        "impl" => "e.kind='impl'",
        _ => "e.kind='call'",
    };
    let sql=format!("with recursive reach(id,hops,uncertain) as (
        values(?1,0,0) union
        select e.{to},r.hops+1,(r.uncertain or e.kind='possible') from reach r join active_links e on e.{from}=r.id
        where {predicate} and r.hops<?2 limit 4097
    ), best as (select id,min(hops) as distance,min(uncertain) as possible from reach where hops>0 and (id<>?1 or hops=1) group by id)
    select distance,case when path=?3 then '.' else path end||':'||line,case when possible then '?'||name else name end,count(*) over(),(select count(*) from reach)
    from best join defs using(id) order by distance,path,line,name,id");
    let mut stmt = tx.prepare(&sql)?;
    lines(
        &mut stmt,
        rusqlite::params![id, depth, path],
        offset,
        limit,
        "NO_RESOLVED_EDGES",
    )
}

fn lines(
    stmt: &mut rusqlite::Statement,
    args: impl rusqlite::Params,
    offset: usize,
    limit: usize,
    empty: &str,
) -> Result<String> {
    let mut rows = stmt.query_map(args, |r| {
        let text = format!(
            "{} {} {}\n",
            r.get::<_, usize>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?
        );
        Ok((
            text,
            r.get::<_, usize>(3)?,
            if r.as_ref().column_count() > 4 {
                r.get::<_, usize>(4)?
            } else {
                0
            },
        ))
    })?;
    let Some(first) = rows.next() else {
        ensure!(offset == 0, "INVALID_CURSOR");
        return Ok(empty.into());
    };
    let (line, total, steps) = first?;
    ensure!(steps < 4097, "GRAPH_LIMIT reduce depth");
    ensure!(offset <= total, "INVALID_CURSOR");
    let records = std::iter::once(Ok(line))
        .chain(rows.map(|v| v.map(|row| row.0)))
        .skip(offset);
    pack(records, total, offset, limit)
}
fn pack(
    records: impl Iterator<Item = rusqlite::Result<String>>,
    total: usize,
    offset: usize,
    limit: usize,
) -> Result<String> {
    let mut result = String::new();
    let mut count = 0;
    for record in records {
        let record = record?;
        let required = result.len() + record.len() + footer(total, offset, count + 1).len();
        if required > limit {
            if count == 0 {
                return Ok(format!(
                    "BUDGET_TOO_SMALL min={} {}",
                    required.div_ceil(3),
                    footer(total, offset, 0)
                ));
            }
            break;
        }
        result.push_str(&record);
        count += 1;
    }
    result.push_str(&footer(total, offset, count));
    Ok(result)
}

pub(crate) fn symbol_id(db: &Connection, path: &str, symbol: &str) -> Result<i64> {
    ensure!(!symbol.is_empty(), "SYMBOL_REQUIRED");
    let (symbol, line, col) = match symbol.rsplit_once('@') {
        Some((sym, pos)) => {
            let (num, col) = match pos.split_once(':') {
                Some((l, c)) => (l, Some(c.parse::<usize>().context("INVALID_SYMBOL")?)),
                None => (pos, None),
            };
            (
                sym,
                Some(num.parse::<usize>().context("INVALID_SYMBOL")?),
                col,
            )
        }
        None => (symbol, None, None),
    };
    let mut matches=db.prepare("select id,name=?2 from defs where path=?1 and (name=?2 or substr(name,-length(?2)-1)='.'||?2) and (?3 is null or line=?3) and (?4 is null or col=?4) order by (name=?2) desc limit 2")?;
    let mut ids = matches.query_map(rusqlite::params![path, symbol, line, col], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))
    })?;
    let (id, exact) = ids.next().context("SYMBOL_NOT_FOUND")??;
    if let Some(second) = ids.next() {
        ensure!(exact && !second?.1, "AMBIGUOUS_SYMBOL use name@line:column");
    }
    Ok(id)
}
