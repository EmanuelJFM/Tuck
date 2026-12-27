//! Paths are project-relative. Only paths already in the index can return edges.
use crate::index;
use anyhow::{ensure, Result};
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
) -> Result<String> {
    let tx = db.transaction()?;
    let path = resolve(&tx, root, input)?;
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
    let mut rows = stmt.query(rusqlite::params![path, offset])?;
    let mut result = String::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let dir: String = row.get(0)?;
        let other: String = row.get(1)?;
        let kind: String = row.get(2)?;
        let tag = if kind == "module" {
            String::new()
        } else {
            format!("[{kind}] ")
        };
        let record = format!("{dir} {tag}{other}\n");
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
