use crate::db::AppError;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

/// Minimal account metadata for ancestor-path walks and hierarchy queries.
pub struct AccountMeta {
    pub name: String,
    pub parent_guid: Option<String>,
    pub account_type: String,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by Wave 2 callers replacing reports::AccountMeta"
        )
    )]
    pub description: Option<String>,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by Wave 2 callers replacing reports::AccountMeta"
        )
    )]
    pub code: Option<String>,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by Wave 2 callers replacing reports::AccountMeta"
        )
    )]
    pub placeholder: bool,
}

/// Load every account's path metadata in one query so ancestor walks are
/// in-memory instead of one query per level.
pub fn load_account_metas(conn: &Connection) -> Result<HashMap<String, AccountMeta>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT guid, name, parent_guid, account_type, description, code, COALESCE(placeholder, 0)
         FROM accounts",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                AccountMeta {
                    name: row.get(1)?,
                    parent_guid: row.get(2)?,
                    account_type: row.get(3)?,
                    description: row.get(4)?,
                    code: row.get(5)?,
                    placeholder: row.get::<_, i64>(6)? != 0,
                },
            ))
        })?
        .collect::<Result<HashMap<_, _>, _>>()?;
    Ok(rows)
}

/// Zero-copy iterator over strict non-ROOT ancestors of `guid` (parent,
/// grandparent, …), stopping at ROOT, missing links, a cycle, or 100 hops.
pub fn ancestors<'a>(
    guid: &str,
    metas: &'a HashMap<String, AccountMeta>,
) -> impl Iterator<Item = &'a str> {
    let mut current: Option<&'a str> = metas.get(guid).and_then(|m| m.parent_guid.as_deref());
    let start: Option<&'a str> = metas.get_key_value(guid).map(|(k, _)| k.as_str());
    let mut visited: Vec<&'a str> = Vec::new();
    std::iter::from_fn(move || {
        let g = current?;
        if visited.len() >= 100 || start == Some(g) || visited.contains(&g) {
            current = None;
            return None;
        }
        let meta = metas.get(g)?;
        if meta.account_type == "ROOT" {
            current = None;
            return None;
        }
        visited.push(g);
        current = meta.parent_guid.as_deref();
        Some(g)
    })
}

/// Loaded account hierarchy (`guid -> AccountMeta`) with zero-copy ancestor
/// iteration for callers that walk parent chains repeatedly.
pub struct AccountHierarchy {
    metas: HashMap<String, AccountMeta>,
}

impl AccountHierarchy {
    pub fn load(conn: &Connection) -> Result<Self, AppError> {
        Ok(Self {
            metas: load_account_metas(conn)?,
        })
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "used by Wave 2 callers constructing from maps")
    )]
    pub fn from_map(metas: HashMap<String, AccountMeta>) -> Self {
        Self { metas }
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by Wave 2 callers replacing reports::AccountMeta"
        )
    )]
    pub fn get(&self, guid: &str) -> Option<&AccountMeta> {
        self.metas.get(guid)
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used by Wave 2 callers replacing reports::AccountMeta"
        )
    )]
    pub fn as_map(&self) -> &HashMap<String, AccountMeta> {
        &self.metas
    }

    /// Zero-copy iterator over strict non-ROOT ancestors of `guid`.
    pub fn ancestors<'a>(&'a self, guid: &str) -> impl Iterator<Item = &'a str> {
        ancestors(guid, &self.metas)
    }

    /// `separator`-joined account path, skipping the internal ROOT ancestor.
    pub fn full_path(&self, guid: &str, separator: &str) -> String {
        let Some(meta) = self.metas.get(guid) else {
            return String::new();
        };
        let mut parts: Vec<&str> = Vec::new();
        if meta.account_type != "ROOT" {
            parts.push(meta.name.as_str());
        }
        for anc in self.ancestors(guid) {
            parts.push(self.metas[anc].name.as_str());
        }
        parts.reverse();
        parts.join(separator)
    }
}

/// `separator`-joined account path, skipping the internal ROOT ancestor. The
/// visited set guards against `parent_guid` cycles in corrupt books.
pub fn full_account_path(
    guid: &str,
    metas: &HashMap<String, AccountMeta>,
    separator: &str,
) -> String {
    let Some(meta) = metas.get(guid) else {
        return String::new();
    };
    let mut parts: Vec<&str> = Vec::new();
    if meta.account_type != "ROOT" {
        parts.push(meta.name.as_str());
    }
    for anc in ancestors(guid, metas) {
        parts.push(metas[anc].name.as_str());
    }
    parts.reverse();
    parts.join(separator)
}

/// Parent→children adjacency plus root GUIDs for a set of tree nodes.
/// All lists are sorted by node name so traversal order is stable.
pub struct TreeIndex {
    pub children: HashMap<String, Vec<String>>,
    pub roots: Vec<String>,
}

/// Build adjacency and roots from `(guid, parent_guid, name)` triples.
///
/// A node becomes a child only when its parent is itself among the included
/// guids; otherwise (no parent, corrupt or filtered-out parent) it is a root.
pub fn build_index<I>(rows: I) -> TreeIndex
where
    I: IntoIterator<Item = (String, Option<String>, String)>,
{
    let mut names: HashMap<String, String> = HashMap::new();
    let mut included: HashSet<String> = HashSet::new();
    let mut edges: Vec<(String, String)> = Vec::new();
    let mut roots: Vec<String> = Vec::new();

    for (guid, parent, name) in rows {
        names.insert(guid.clone(), name);
        included.insert(guid.clone());
        match parent {
            Some(p) => edges.push((p, guid)),
            None => roots.push(guid),
        }
    }

    let mut children: HashMap<String, Vec<String>> =
        included.iter().map(|g| (g.clone(), Vec::new())).collect();
    for (parent, child) in edges {
        match children.get_mut(&parent) {
            Some(kids) => kids.push(child),
            None => roots.push(child),
        }
    }

    let by_name = |a: &String, b: &String| names[a].cmp(&names[b]);
    roots.sort_by(by_name);
    for kids in children.values_mut() {
        kids.sort_by(by_name);
    }

    TreeIndex { children, roots }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(rows: Vec<(&str, Option<&str>, &str)>) -> TreeIndex {
        build_index(
            rows.into_iter()
                .map(|(g, p, n)| (g.to_string(), p.map(str::to_string), n.to_string())),
        )
    }

    #[test]
    fn builds_name_sorted_adjacency() {
        let idx = index(vec![
            ("root", None, "Root"),
            ("b", Some("root"), "Beta"),
            ("a", Some("root"), "Alpha"),
            ("c", Some("b"), "Gamma"),
        ]);
        assert_eq!(idx.roots, vec!["root".to_string()]);
        assert_eq!(idx.children["root"], vec!["a".to_string(), "b".to_string()]);
        assert_eq!(idx.children["b"], vec!["c".to_string()]);
    }

    #[test]
    fn orphaned_parents_become_roots() {
        let idx = index(vec![("x", Some("missing"), "X"), ("y", None, "Y")]);
        // `missing` is not in the included set, so `x` is promoted to a root.
        assert_eq!(idx.roots, vec!["x".to_string(), "y".to_string()]);
    }

    #[test]
    fn parent_cycles_do_not_hang_or_lose_nodes() {
        // Corrupt book: a <-> b cycle. Both stay reachable via `children`
        // (they reference each other); neither silently disappears.
        let idx = index(vec![("a", Some("b"), "A"), ("b", Some("a"), "B")]);
        assert!(idx.children.contains_key("a"));
        assert!(idx.children.contains_key("b"));
        assert_eq!(idx.roots.len(), 0);
    }

    fn meta(name: &str, parent: Option<&str>, account_type: &str) -> AccountMeta {
        AccountMeta {
            name: name.to_string(),
            parent_guid: parent.map(str::to_string),
            account_type: account_type.to_string(),
            description: None,
            code: None,
            placeholder: false,
        }
    }

    #[test]
    fn ancestors_iterates_zero_copy_stopping_at_root_and_cycles() {
        let mut map = HashMap::new();
        map.insert("root".into(), meta("Root", None, "ROOT"));
        map.insert("exp".into(), meta("Expenses", Some("root"), "EXPENSE"));
        map.insert("food".into(), meta("Food", Some("exp"), "EXPENSE"));
        map.insert("gro".into(), meta("Groceries", Some("food"), "EXPENSE"));
        // Corrupt 2-node cycle and self-loop.
        map.insert("c1".into(), meta("C1", Some("c2"), "ASSET"));
        map.insert("c2".into(), meta("C2", Some("c1"), "ASSET"));
        map.insert("self".into(), meta("Self", Some("self"), "ASSET"));
        let hierarchy = AccountHierarchy::from_map(map);

        let ancs: Vec<&str> = hierarchy.ancestors("gro").collect();
        assert_eq!(ancs, vec!["food", "exp"]);
        assert_eq!(
            hierarchy.full_path("gro", " : "),
            "Expenses : Food : Groceries"
        );
        assert_eq!(
            hierarchy.full_path("gro", " : "),
            full_account_path("gro", hierarchy.as_map(), " : ")
        );
        assert!(hierarchy.ancestors("exp").next().is_none());
        assert!(hierarchy.ancestors("missing").next().is_none());
        assert_eq!(hierarchy.ancestors("c1").collect::<Vec<_>>(), vec!["c2"]);
        assert!(hierarchy.ancestors("self").next().is_none());
        let gro = hierarchy.get("gro").unwrap();
        assert_eq!(gro.name, "Groceries");
        assert_eq!(gro.description, None);
        assert_eq!(gro.code, None);
        assert!(!gro.placeholder);
    }
}
