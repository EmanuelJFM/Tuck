//! Vue single-file components. Only top-level script blocks are programs.
//! Included ranges keep original byte offsets, line numbers and columns.
use crate::{languages::Format, symbols::Paths};
use anyhow::Result;
use rusqlite::Connection;
use tree_sitter::{Node, Range};

pub fn scripts(
    db: &Connection,
    path: &str,
    root: Node,
    s: &str,
    aliases: &Paths,
) -> Result<Vec<(Format, Range)>> {
    let mut blocks = Vec::new();
    let mut walk = root.walk();
    for script in root
        .named_children(&mut walk)
        .filter(|n| n.kind() == "script_element")
    {
        let Some(tag) = script.named_child(0) else {
            continue;
        };
        let mut lang = "";
        let mut mime = "";
        let mut src = None;
        let mut cursor = tag.walk();
        for attr in tag
            .named_children(&mut cursor)
            .filter(|a| a.kind() == "attribute")
        {
            let (Some(key), Some(value)) = (attr.named_child(0), attr.named_child(1)) else {
                continue;
            };
            let value = s[value.byte_range()].trim_matches(['\'', '"']);
            match &s[key.byte_range()] {
                "src" => src = Some(value),
                "lang" => lang = value,
                "type" => mime = value,
                _ => (),
            }
        }
        if !matches!(
            mime,
            "" | "module" | "text/javascript" | "application/javascript" | "text/typescript"
        ) {
            continue;
        }
        if let Some(raw) = src {
            if raw.len() <= 1024 {
                if let Some(target) = aliases.resolve(path, raw) {
                    crate::graph::module_edge(db, path, &target, "module")?;
                }
            }
            continue;
        }
        let format = match lang {
            "" if mime == "text/typescript" => Format::Ts,
            "" | "js" | "jsx" | "javascript" => Format::Js,
            "ts" | "typescript" => Format::Ts,
            "tsx" => Format::Tsx,
            _ => continue,
        };
        if let Some(body) = script
            .named_child(1)
            .filter(|v| v.kind() == "raw_text" && !v.byte_range().is_empty())
        {
            blocks.push((format, body.range()));
        }
    }
    Ok(blocks)
}
