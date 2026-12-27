//! Update the semantic cache in the same transaction as the static index.
//! The worklist lives in SQLite. A file can be reached through several cycles.
use crate::index::MODULE_EXTS;
use anyhow::Result;
use rusqlite::Connection;
use std::path::Path;
use tree_sitter::Node;

pub const MIGRATE: &str = "
alter table sites add column checked integer not null default 0;
create table global_inputs(path text primary key) without rowid;
delete from semantic;
update enrichment set revision=revision+1,server='',state='pending',attempted=0,updated=0;
update files set stamp='',digest='';
pragma user_version=6;";

#[derive(Default)]
pub struct Changes {
    full: bool,
    changed: bool,
}

impl Changes {
    // Run before removing definitions. Cascading deletes would otherwise lose
    // the previous LSP consumers, including ones without a static import.
    pub fn before(&mut self, db: &Connection, path: &str) -> Result<()> {
        let ext = Path::new(path).extension().and_then(|x| x.to_str());
        if ext == Some("json") {
            // Includes tsconfig extends and package resolution metadata.
            self.full = true;
        }
        if !ext.is_some_and(|e| MODULE_EXTS.contains(&e)) {
            return Ok(());
        }
        self.changed = true;
        self.full |= db
            .prepare_cached("delete from global_inputs where path=?")?
            .execute([path])?
            > 0;
        if !self.full {
            db.prepare_cached("insert or ignore into affected values(?)")?
                .execute([path])?;
            db.prepare_cached(
                "insert or ignore into affected
                select caller.path from defs target join semantic e on e.dest=target.id
                join defs caller on caller.id=e.owner where target.path=?",
            )?
            .execute([path])?;
        }
        Ok(())
    }

    pub fn scope(&mut self, db: &Connection, path: &str, root: Node, source: &str) -> Result<()> {
        let mut cursor = root.walk();
        let module = root
            .named_children(&mut cursor)
            .any(|n| matches!(n.kind(), "import_statement" | "export_statement"));
        // Scripts, declarations and module augmentations may affect files with
        // no import path. Remember this even if the next edit removes them.
        if !module
            || root.has_error()
            || [".d.ts", ".d.mts", ".d.cts"]
                .iter()
                .any(|s| path.ends_with(s))
            || source.contains("declare global")
            || source.contains("declare module")
        {
            self.full = true;
            db.prepare_cached("insert or ignore into global_inputs values(?)")?
                .execute([path])?;
        }
        Ok(())
    }

    pub fn apply(self, db: &Connection) -> Result<()> {
        if self.full {
            clear(db)?;
        } else if self.changed {
            // Use import candidates, not the files join: even a deleted or
            // newly created module must reach its consumers. UNION breaks cycles.
            db.execute_batch(
                "
                with recursive dependents(path) as (
                    select path from affected
                    union
                    select i.src from dependents d join imports i on i.target=d.path
                    where i.kind in ('module','type')
                    union
                    select caller.path from dependents d join defs target on target.path=d.path
                    join semantic e on e.dest=target.id join defs caller on caller.id=e.owner
                )
                insert or ignore into affected select path from dependents;
                delete from semantic where owner in (select id from defs where path in affected);
                update sites set checked=0 where checked=1 and owner in
                    (select id from defs where path in affected);
                ",
            )?;
        } else {
            return Ok(());
        }
        db.execute_batch(
            "delete from affected;
            update enrichment set revision=revision+1,state='pending',attempted=0,updated=0;",
        )?;
        Ok(())
    }
}

pub fn clear(db: &Connection) -> Result<()> {
    db.execute_batch("delete from semantic; update sites set checked=0 where checked=1;")?;
    Ok(())
}
