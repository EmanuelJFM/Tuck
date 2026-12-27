//! A conservative, syntax-only type index. Private nested types are local
//! to their declaring class, never candidates for cross-file joins.
use anyhow::Result;
use rusqlite::{params, Connection};
use std::collections::BTreeSet;
use tree_sitter::Node;

fn class(n: Node) -> bool {
    matches!(
        n.kind(),
        "class_declaration"
            | "interface_declaration"
            | "record_declaration"
            | "enum_declaration"
            | "struct_declaration"
    )
}

#[derive(Default)]
pub struct Scope {
    file_namespace: String,
    imports: BTreeSet<String>,
    uses: BTreeSet<String>,
    declarations: BTreeSet<String>,
}

impl Scope {
    pub fn collect(&mut self, n: Node, s: &str) {
        match n.kind() {
            "file_scoped_namespace_declaration" => {
                if let Some(name) = n.child_by_field_name("name") {
                    self.file_namespace = s[name.byte_range()].into();
                }
                return;
            }
            "using_directive" => {
                let raw = s[n.byte_range()]
                    .trim_start_matches("global ")
                    .trim_start_matches("using ")
                    .trim_end_matches(';')
                    .trim();
                if !raw.contains(['=', ' ']) {
                    self.imports.insert(raw.into());
                }
                return;
            }
            "identifier" => (),
            _ => return,
        }
        let id = &s[n.byte_range()];
        if id.len() > 128 || !id.starts_with(char::is_uppercase) {
            return;
        }
        let Some(p) = n.parent() else { return };
        let declaration = class(p) && p.child_by_field_name("name") == Some(n);
        if !declaration {
            if p.kind() == "qualified_name" {
                if p.child_by_field_name("name") == Some(n)
                    && p.parent().is_some_and(|a| {
                        !matches!(
                            a.kind(),
                            "namespace_declaration"
                                | "file_scoped_namespace_declaration"
                                | "using_directive"
                                | "qualified_name"
                        )
                    })
                {
                    self.uses
                        .insert(s[p.byte_range()].trim_start_matches("global::").into());
                }
                return;
            }
            // Skip ordinary method names, property identifiers and local variables.
            if !["type", "returns", "expression"]
                .iter()
                .any(|f| p.child_by_field_name(f) == Some(n))
                && !matches!(
                    p.kind(),
                    "base_list"
                        | "type_argument_list"
                        | "generic_name"
                        | "nullable_type"
                        | "array_type"
                        | "typeof_expression"
                        | "attribute"
                        | "as_expression"
                        | "is_expression"
                )
            {
                return;
            }
        }
        let mut ns = vec![];
        let mut owner = p.parent();
        while let Some(a) = owner {
            if declaration && class(a) {
                return;
            }
            if a.kind() == "namespace_declaration" {
                if let Some(name) = a.child_by_field_name("name") {
                    ns.push(&s[name.byte_range()]);
                }
            }
            owner = a.parent();
        }
        ns.reverse();
        let namespace = if ns.is_empty() {
            self.file_namespace.clone()
        } else {
            ns.join(".")
        };
        let full = |prefix: &str| {
            if prefix.is_empty() {
                id.to_owned()
            } else {
                format!("{prefix}.{id}")
            }
        };
        if declaration {
            self.declarations.insert(full(&namespace));
        } else {
            let mut prefix = namespace.as_str();
            loop {
                self.uses.insert(full(prefix));
                if let Some((outer, _)) = prefix.rsplit_once('.') {
                    prefix = outer
                } else {
                    break;
                }
            }
            for using in &self.imports {
                self.uses.insert(full(using));
            }
        }
    }

    pub fn save(self, db: &Connection, path: &str) -> Result<()> {
        let mut declare = db.prepare_cached("insert or ignore into types values(?,?)")?;
        for key in self.declarations {
            declare.execute(params![key, path])?;
        }
        let mut reference = db.prepare_cached("insert or ignore into imports values(?,?,'cs')")?;
        for key in self.uses {
            reference.execute(params![path, key])?;
        }
        Ok(())
    }
}
