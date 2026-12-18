//! A repository's code as the Code page and `mek code view` show it: the tree at main with a mark
//! on each folder and file (coverage, open changes, owners, a rule that fails), and the one thing
//! worth knowing about the entry you opened, asked first (PRODUCT.md, "One question, then
//! choices").

/// One folder or file of the tree at main.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its path; a folder's ends in `/`.
    pub path: &'static str,
    /// Share of its lines a test runs on main, in percent.
    pub covered: u8,
    /// Open changes that touch it.
    pub changes: &'static [u32],
    /// Who owns it.
    pub owners: &'static str,
    /// The merged change that made one of its lines fail a check on main: the change, the line
    /// and the check.
    pub broke: Option<(u32, u32, &'static str)>,
}

impl Entry {
    /// A folder, not a file.
    pub fn is_dir(&self) -> bool {
        self.path.ends_with('/')
    }

    /// Its name, without the folders it is in: `invoice.rs`, `billing/`.
    pub fn name(&self) -> &'static str {
        let p = self.path.strip_suffix('/').unwrap_or(self.path);
        let start = p.rfind('/').map_or(0, |i| i.saturating_add(1));
        self.path.get(start..).unwrap_or(self.path)
    }

    /// How deep in the tree it sits: 0 for a top folder.
    pub fn depth(&self) -> usize {
        self.path.strip_suffix('/').unwrap_or(self.path).matches('/').count()
    }

    /// The mark beside it, in words: "87% · #412, #415", "64% · fails lint on main".
    pub fn marks(&self) -> String {
        let mut parts = vec![format!("{}%", self.covered)];
        if let Some((_, _, check)) = self.broke {
            parts.push(format!("fails {check} on main"));
        }
        if !self.changes.is_empty() {
            parts.push(self.changes.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", "));
        }
        parts.join(" · ")
    }

    /// The mark, for a folder counting what is under it: "81% · 2 open changes · 1 fails a check".
    pub fn marks_with(&self, under: &[Entry]) -> String {
        if !self.is_dir() {
            return self.marks();
        }
        let mut parts = vec![format!("{}%", self.covered)];
        match open_changes(under).len() {
            0 => {}
            1 => parts.push("1 open change".to_string()),
            n => parts.push(format!("{n} open changes")),
        }
        match under.iter().filter(|e| e.broke.is_some()).count() {
            0 => {}
            n => parts.push(format!("{n} fails a check")),
        }
        parts.join(" · ")
    }

    /// Whether it, or anything under it, fails a check on main.
    pub fn alarm(&self, under: &[Entry]) -> bool {
        self.broke.is_some() || under.iter().any(|e| e.broke.is_some())
    }

    /// The one thing worth knowing about it, asked first: a folder by its path, a file by its name.
    pub fn question(&self, under: &[Entry]) -> String {
        let name = self.name();
        if self.is_dir() {
            let name = self.path;
            let open = open_changes(under);
            let least = under.iter().filter(|e| !e.is_dir()).min_by_key(|e| e.covered);
            let changes = match open.len() {
                0 => "no open changes".to_string(),
                1 => "1 open change".to_string(),
                n => format!("{n} open changes"),
            };
            if let Some(f) = under.iter().find(|e| e.broke.is_some())
                && let Some((_, _, check)) = f.broke
            {
                return format!("{name} has {changes}; {} fails {check} on main.", f.name());
            }
            return match least {
                Some(f) => format!("{name} has {changes}; {} is the least covered, at {}%.", f.name(), f.covered),
                None => format!("{name} has {changes}."),
            };
        }
        match (self.broke, self.changes) {
            (Some((change, line, check)), _) => {
                format!("{name} is {}% covered; line {line} changed in #{change}, which broke {check}.", self.covered)
            }
            (None, []) => format!("{name} is {}% covered; nothing open touches it.", self.covered),
            (None, [one]) => format!("{name} is {}% covered; #{one} is changing it.", self.covered),
            (None, many) => format!("{name} is {}% covered; {} open changes touch it.", self.covered, many.len()),
        }
    }
}

/// The open changes touching any of `entries`, each once.
fn open_changes(entries: &[Entry]) -> Vec<u32> {
    let mut v = Vec::new();
    for n in entries.iter().flat_map(|e| e.changes.iter().copied()) {
        if !v.contains(&n) {
            v.push(n);
        }
    }
    v
}

/// The entries under a folder at `i` in a tree listed in order: those after it whose path it starts.
pub fn under(tree: &[Entry], i: usize) -> &[Entry] {
    let Some(dir) = tree.get(i) else { return &[] };
    if !dir.is_dir() {
        return &[];
    }
    let rest = tree.get(i.saturating_add(1)..).unwrap_or(&[]);
    let n = rest.iter().take_while(|e| e.path.starts_with(dir.path)).count();
    rest.get(..n).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn e(path: &'static str, covered: u8, changes: &'static [u32], broke: Option<(u32, u32, &'static str)>) -> Entry {
        Entry { path, covered, changes, owners: "", broke }
    }

    const TREE: &[Entry] = &[
        e("src/billing/", 81, &[], None),
        e("src/billing/invoice.rs", 87, &[412, 415], None),
        e("src/billing/period.rs", 64, &[], Some((409, 41, "lint"))),
        e("src/billing/refund.rs", 93, &[412], None),
        e("src/export/", 98, &[], None),
        e("src/export/csv.rs", 98, &[], None),
        e("src/export/json.rs", 91, &[], None),
    ];

    #[test]
    fn a_folder_asks_about_its_changes_and_least_covered_file() {
        assert_eq!(under(TREE, 0).len(), 3);
        assert_eq!(TREE[0].question(under(TREE, 0)), "src/billing/ has 2 open changes; period.rs fails lint on main.");
        assert_eq!(TREE[0].marks_with(under(TREE, 0)), "81% · 2 open changes · 1 fails a check");
        assert!(TREE[0].alarm(under(TREE, 0)) && !TREE[4].alarm(under(TREE, 4)));
        assert_eq!(TREE[4].question(under(TREE, 4)), "src/export/ has no open changes; json.rs is the least covered, at 91%.");
    }

    #[test]
    fn a_file_asks_about_what_broke_or_what_changes_it() {
        assert_eq!(TREE[2].question(&[]), "period.rs is 64% covered; line 41 changed in #409, which broke lint.");
        assert_eq!(TREE[1].question(&[]), "invoice.rs is 87% covered; 2 open changes touch it.");
        assert_eq!(TREE[3].question(&[]), "refund.rs is 93% covered; #412 is changing it.");
        assert_eq!(TREE[1].marks(), "87% · #412, #415");
        assert_eq!(TREE[2].marks(), "64% · fails lint on main");
        assert_eq!((TREE[1].name(), TREE[1].depth(), TREE[0].name(), TREE[0].depth()), ("invoice.rs", 2, "billing/", 1));
    }
}
