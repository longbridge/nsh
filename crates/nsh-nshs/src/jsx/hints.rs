//! What a tag that names nothing likely meant.

use super::{Compiler, GLOBALS, PRIMITIVES};

/// `web-view` -> `WebView`: a lowercase tag as the PascalCase name it
/// likely meant.
fn pascal(tag: &str) -> String {
    tag.split(['-', '_'])
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |c| {
                c.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect()
}

/// The edit distance of `a` and `b`, ignoring case.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().map(|c| c.to_ascii_lowercase()).collect();
    let b: Vec<char> = b.chars().map(|c| c.to_ascii_lowercase()).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (prev + usize::from(ca != cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

impl Compiler<'_> {
    /// What a lowercase `tag` likely meant.
    pub(super) fn hint(&self, tag: &str) -> String {
        let wanted = pascal(tag);
        let mut names: Vec<&str> = GLOBALS.to_vec();
        for s in self.scopes.iter().rev() {
            names.extend(
                s.keys()
                    .map(String::as_str)
                    .filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase())),
            );
        }
        names.extend(PRIMITIVES.iter().map(|(_, export, _)| *export));
        names.extend(self.components.iter().map(|(export, _)| export.as_str()));
        let best = names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(&wanted))
            .or_else(|| names.iter().find(|n| n.starts_with(wanted.as_str())))
            .or_else(|| {
                names
                    .iter()
                    .map(|n| (distance(n, &wanted), n))
                    .filter(|(d, n)| *d <= 2.max(n.len() / 4))
                    .min_by_key(|(d, _)| *d)
                    .map(|(_, n)| n)
            });
        match best {
            Some(name) => format!(": write <{name}>{}", self.import_hint(name)),
            None => ": write the component's name (`<View>`, imported from \"nsh\")".to_owned(),
        }
    }

    fn import_hint(&self, name: &str) -> String {
        if self.binding(name).is_some() {
            return String::new();
        }
        if GLOBALS.contains(&name) {
            return " (a global: no import)".to_owned();
        }
        match self.module_of(name) {
            Some(module) => format!(" and `import {{ {name} }} from \"{module}\"`"),
            None => String::new(),
        }
    }

    pub(super) fn module_of(&self, name: &str) -> Option<&str> {
        PRIMITIVES
            .iter()
            .find(|(_, export, _)| *export == name)
            .map(|(module, ..)| *module)
            .or_else(|| {
                self.components
                    .iter()
                    .find(|(export, _)| export == name)
                    .map(|(_, module)| module.as_str())
            })
    }
}
