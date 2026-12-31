//! Unified diffs (`git diff`, `git format-patch`, `diff -u`): reading their
//! files and hunks, the texts a diff view shows of them, and applying them.
//!
//! Patch lines are split at `\n` alone: the lines of a file with `\r\n`
//! line breaks keep their `\r` as content (what applying them needs), and
//! only the header lines lose it.

use std::borrow::Cow;

use super::model::Hunk;

/// One file of a unified diff (`git diff`, `diff -u`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct FilePatch {
    /// The file's path before (without git's `a/`); `None` for a file added (`/dev/null`).
    pub(crate) old_path: Option<String>,
    /// The file's path after (without git's `b/`); `None` for a file deleted (`/dev/null`).
    pub(crate) new_path: Option<String>,
    /// The changes, in order.
    pub(crate) hunks: Vec<PatchHunk>,
    /// A change of a binary file, whose lines git does not show (`Binary files … differ`, `GIT binary patch`).
    pub(crate) binary: bool,
    /// The file's mode before (`old mode`, `deleted file mode`), as git prints it ("100644").
    pub(crate) old_mode: Option<String>,
    /// The file's mode after (`new mode`, `new file mode`).
    pub(crate) new_mode: Option<String>,
    /// Git saw the file renamed (`rename from` / `rename to`).
    pub(crate) renamed: bool,
    /// Git saw the file copied (`copy from` / `copy to`).
    pub(crate) copied: bool,
    /// How alike the old and new files are, in percent, for a rename or copy (`similarity index`).
    pub(crate) similarity: Option<u32>,
    /// The patch writes the paths without git's prefixes: a `diff -u` file, or a git one of `--no-prefix`.
    whole_paths: bool,
}

/// One hunk of a [`FilePatch`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PatchHunk {
    /// The first old line, from 1, as in the header (the line before the hunk when `old_count` is 0).
    pub(crate) old_start: usize,
    /// How many old lines the hunk shows.
    pub(crate) old_count: usize,
    /// The first new line, from 1, as in the header (the line before the hunk when `new_count` is 0).
    pub(crate) new_start: usize,
    /// How many new lines the hunk shows.
    pub(crate) new_count: usize,
    /// The text after the second `@@` (the function the hunk is in), without the space before it.
    pub(crate) header: String,
    /// The lines, in order.
    pub(crate) lines: Vec<PatchLine>,
}

/// A line of a [`PatchHunk`], without its first character and its `\n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PatchLine {
    /// A line of both files (` `).
    Context(String),
    /// A line of the new file only (`+`).
    Added(String),
    /// A line of the old file only (`-`).
    Deleted(String),
    /// `\ No newline at end of file`: the line before it ends its file(s) without a line break.
    NoNewline,
}

/// Reads the files a unified diff changes, in order: those of `git diff` and `git format-patch` (renames, copies,
/// modes, new, deleted and binary files) and those of `diff -u`. Every file `git apply` would change is one of them,
/// one of a diff in a commit message too: git applies it as any other. Other text is skipped, as is a diff in a
/// message that is not whole, which git does not apply. The paths are those `git apply` changes; a patch without any
/// prefix (`-p0`) keeps its paths. Errors name the patch's line (from 1).
pub(crate) fn parse_patch(text: &str) -> Result<Vec<FilePatch>, String> {
    let lines = split_lines(text);
    let mut files: Vec<FilePatch> = Vec::new();
    // In the last file's git header, which the first line git does not know
    // ends.
    let mut header = false;
    // The last `diff --git` line, and whether other text followed at once.
    let mut named_at = 0;
    let mut lone = false;
    // In a mail of format-patch, before its first `diff --git`: what looks
    // like a diff may be a part of one the message quotes.
    let mut message = false;
    // The first hunk of a message that does not read. Without a git file
    // after it the mail's own diff is the broken one.
    let mut broken = None;
    // Where a message's hunk may start: after its file's names or a hunk.
    let mut hunk_at = 0;
    let mut i = 0;
    loop {
        if !header && lines.get(i).is_some_and(|line| !may_start(line)) {
            i += text_lines(&lines[i..]);
        }
        let Some(line) = lines.get(i).map(|line| trim_cr(line)) else {
            break;
        };
        let start = line.as_bytes().first_chunk();
        if header {
            // Names, modes, renames, copies, binary (the last line).
            if !matches!(start, Some(b"@@ -" | b"diff" | b"From"))
                && let Some(file) = files.last_mut()
                && extended_header(file, line)
            {
                header = !file.binary;
                if message {
                    message = false;
                    broken = None;
                }
                i += 1;
                continue;
            }
            header = false;
            lone = i == named_at + 1;
            if message {
                // Without another line of a header git takes the
                // `diff --git` of a message for text.
                files.pop();
                lone = false;
            }
        }
        match start {
            Some(b"From") if line.ends_with(" Mon Sep 17 00:00:00 2001") => message = true,
            Some(b"diff") => {
                if let Some(names) = line.strip_prefix("diff --git ") {
                    files.push(git_file(names));
                    header = true;
                    named_at = i;
                    lone = false;
                }
            }
            Some(b"--- ") => {
                if let Some(next) = lines.get(i + 1).map(|next| trim_cr(next))
                    && next.starts_with("+++ ")
                    && (!message
                        || lines
                            .get(i + 2)
                            .is_some_and(|next| next.starts_with("@@ -")))
                {
                    if let Some(file) = files
                        .last_mut()
                        .filter(|file| lone && file.hunks.is_empty())
                    {
                        // Other text came between the header's lines.
                        extended_header(file, line);
                        extended_header(file, next);
                    } else {
                        files.push(FilePatch {
                            old_path: patch_name(&line[4..]).map(Cow::into_owned),
                            new_path: patch_name(&next[4..]).map(Cow::into_owned),
                            whole_paths: true,
                            ..Default::default()
                        });
                    }
                    lone = false;
                    i += 1;
                    hunk_at = i + 1;
                }
            }
            Some(b"@@ -") if !message || i == hunk_at => {
                if files.is_empty() {
                    files.push(FilePatch {
                        whole_paths: true,
                        ..Default::default()
                    });
                }
                let file = files.last_mut().expect("a file exists");
                match read_hunk(&lines, i) {
                    Ok((hunk, end)) => {
                        file.hunks.push(hunk);
                        i = end;
                        hunk_at = i + 1;
                    }
                    Err(error) if message => {
                        if file.hunks.is_empty() {
                            files.pop();
                        }
                        broken.get_or_insert(error);
                    }
                    Err(error) => return Err(error),
                }
            }
            _ => {}
        }
        i += 1;
    }
    if header && message {
        files.pop();
    }
    if let Some(error) = broken {
        return Err(error);
    }
    // Git takes the same prefix off every path of a patch.
    if files.iter().any(|file| !file.whole_paths) {
        for file in files
            .iter_mut()
            .filter(|file| file.whole_paths && !file.moved())
        {
            for path in [&mut file.old_path, &mut file.new_path]
                .into_iter()
                .flatten()
            {
                let prefix = path.len() - without_prefix(path).len();
                path.drain(..prefix);
            }
        }
    }
    Ok(files)
}

/// The text's lines. Its own function, as [`text_lines`]: their loops are slower inside of the parser's.
#[inline(never)]
fn split_lines(mut text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    while let Some((line, rest)) = text.split_once('\n') {
        lines.push(line);
        text = rest;
    }
    if !text.is_empty() {
        lines.push(text);
    }
    lines
}

/// How many lines there are before one a file, a hunk or a mail may start at: a message's, mostly.
#[inline(never)]
fn text_lines(lines: &[&str]) -> usize {
    lines
        .iter()
        .position(|line| may_start(line))
        .unwrap_or(lines.len())
}

/// Whether a file, a hunk or a mail may start at `line`: false for most of a message's lines, at little cost.
fn may_start(line: &str) -> bool {
    matches!(
        line.as_bytes().first_chunk(),
        Some(b"diff" | b"--- " | [b'@', b'@', b' ', _] | b"From")
    )
}

fn trim_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// Reads the hunk whose header is `lines[at]`, and gives the index of its last line.
fn read_hunk(lines: &[&str], at: usize) -> Result<(PatchHunk, usize), String> {
    let line = trim_cr(lines[at]);
    let mut i = at;
    let mut hunk = hunk_header(line).map_err(|error| format!("line {}: {error}", i + 1))?;
    let (mut old_left, mut new_left) = (hunk.old_count, hunk.new_count);
    while let Some(&next) = lines.get(i + 1) {
        if old_left == 0 && new_left == 0 && !next.starts_with('\\') {
            break;
        }
        let content = || next.get(1..).unwrap_or("").to_string();
        let parsed = match next.as_bytes().first() {
            Some(b'\\') => PatchLine::NoNewline,
            Some(b'+') => PatchLine::Added(content()),
            Some(b'-') => PatchLine::Deleted(content()),
            Some(b' ') => PatchLine::Context(content()),
            // A blank line of both files, whose space a tool stripped.
            None => PatchLine::Context(String::new()),
            Some(b'\r') if next == "\r" => PatchLine::Context(next.to_string()),
            _ => return Err(format!("line {}: unexpected {next:?} in a hunk", i + 2)),
        };
        let (old, new) = match parsed {
            PatchLine::Context(_) => (1, 1),
            PatchLine::Deleted(_) => (1, 0),
            PatchLine::Added(_) => (0, 1),
            PatchLine::NoNewline => (0, 0),
        };
        if old > old_left || new > new_left {
            return Err(format!(
                "line {}: the hunk at line {} has more lines than its header counts",
                i + 2,
                at + 1
            ));
        }
        (old_left, new_left) = (old_left - old, new_left - new);
        hunk.lines.push(parsed);
        i += 1;
    }
    if old_left > 0 || new_left > 0 {
        return Err(format!("line {}: the hunk {line:?} ends early", i + 1));
    }
    Ok((hunk, i))
}

impl FilePatch {
    /// Renamed or copied: the header's lines give both paths, without a prefix.
    fn moved(&self) -> bool {
        self.renamed || self.copied
    }

    /// The old and new texts the hunks show (only the hunks' lines, in order: what a pull request's diff gives
    /// without the files), and for each hunk the line its lines start at in the files, from 0 (to number the lines
    /// as in the files): `(old_text, new_text, Vec<(old_first_line_in_file, new_first_line_in_file)>)`. A line
    /// followed by "\ No newline at end of file" has no line break in the texts. [`FilePatch::text_starts`] gives
    /// where each hunk starts in the texts.
    pub(crate) fn texts(&self) -> (String, String, Vec<(usize, usize)>) {
        let (mut old, mut new) = (String::new(), String::new());
        let push = |text: &mut String, line: &str, newline: bool| {
            text.push_str(line);
            if newline {
                text.push('\n');
            }
        };
        for hunk in &self.hunks {
            let mut lines = hunk.lines.iter().peekable();
            while let Some(line) = lines.next() {
                let newline = !matches!(lines.peek(), Some(PatchLine::NoNewline));
                match line {
                    PatchLine::Context(line) => {
                        push(&mut old, line, newline);
                        push(&mut new, line, newline);
                    }
                    PatchLine::Deleted(line) => push(&mut old, line, newline),
                    PatchLine::Added(line) => push(&mut new, line, newline),
                    PatchLine::NoNewline => {}
                }
            }
        }
        let starts = self
            .hunks
            .iter()
            .map(|hunk| {
                (
                    file_line(hunk.old_start, hunk.old_count),
                    file_line(hunk.new_start, hunk.new_count),
                )
            })
            .collect();
        (old, new, starts)
    }

    /// The changed blocks of the texts of [`FilePatch::texts`]: each run of deleted and added lines between context
    /// lines, as the old and the new lines of the texts it spans (either may be empty). Hunks that touch (the
    /// headers leave no line between them on either side) make one block, as their lines do in the texts; a gap
    /// between the headers (lines the patch skips, as `git diff -U0` does) ends the block.
    pub(crate) fn blocks(&self) -> Vec<Hunk> {
        let (mut old, mut new) = (0, 0);
        let mut blocks = Vec::new();
        let mut block: Option<Hunk> = None;
        // Where the last hunk ends in the files.
        let mut end: Option<(usize, usize)> = None;
        for hunk in &self.hunks {
            let start = (
                file_line(hunk.old_start, hunk.old_count),
                file_line(hunk.new_start, hunk.new_count),
            );
            if end.is_some_and(|end| start.0 > end.0 || start.1 > end.1) {
                blocks.extend(block.take());
            }
            end = Some((
                start.0.saturating_add(hunk.old_count),
                start.1.saturating_add(hunk.new_count),
            ));
            for line in &hunk.lines {
                match line {
                    PatchLine::Context(_) => {
                        blocks.extend(block.take());
                        (old, new) = (old + 1, new + 1);
                    }
                    PatchLine::Deleted(_) => {
                        block
                            .get_or_insert(Hunk {
                                old: old..old,
                                new: new..new,
                            })
                            .old
                            .end = old + 1;
                        old += 1;
                    }
                    PatchLine::Added(_) => {
                        block
                            .get_or_insert(Hunk {
                                old: old..old,
                                new: new..new,
                            })
                            .new
                            .end = new + 1;
                        new += 1;
                    }
                    PatchLine::NoNewline => {}
                }
            }
        }
        blocks.extend(block);
        blocks
    }

    /// Each contiguous run of hunks in the texts of [`FilePatch::texts`], context
    /// lines included: hunks that touch (the headers leave no line between them on
    /// either side) stay in one run, and a gap between the headers (lines the
    /// patch skips, as `git diff -U0` does) starts a new run.
    pub(crate) fn runs(&self) -> Vec<Hunk> {
        let (mut old, mut new) = (0, 0);
        let mut runs = Vec::new();
        let mut run: Option<Hunk> = None;
        // Where the last hunk ends in the files.
        let mut end: Option<(usize, usize)> = None;
        for hunk in &self.hunks {
            let start = (
                file_line(hunk.old_start, hunk.old_count),
                file_line(hunk.new_start, hunk.new_count),
            );
            if end.is_some_and(|end| start.0 > end.0 || start.1 > end.1) {
                runs.extend(run.take());
            }
            end = Some((
                start.0.saturating_add(hunk.old_count),
                start.1.saturating_add(hunk.new_count),
            ));
            let (old_start, new_start) = (old, new);
            for line in &hunk.lines {
                match line {
                    PatchLine::Context(_) => (old, new) = (old + 1, new + 1),
                    PatchLine::Deleted(_) => old += 1,
                    PatchLine::Added(_) => new += 1,
                    PatchLine::NoNewline => {}
                }
            }
            if old > old_start || new > new_start {
                let entry = run.get_or_insert(Hunk {
                    old: old_start..old_start,
                    new: new_start..new_start,
                });
                entry.old.end = old;
                entry.new.end = new;
            }
        }
        runs.extend(run);
        runs
    }

    /// For each hunk, the line (from 0) its lines start at in the old and the new text of [`FilePatch::texts`].
    pub(crate) fn text_starts(&self) -> Vec<(usize, usize)> {
        let (mut old, mut new) = (0, 0);
        self.hunks
            .iter()
            .map(|hunk| {
                let start = (old, new);
                for line in &hunk.lines {
                    match line {
                        PatchLine::Context(_) => (old, new) = (old + 1, new + 1),
                        PatchLine::Deleted(_) => old += 1,
                        PatchLine::Added(_) => new += 1,
                        PatchLine::NoNewline => {}
                    }
                }
                start
            })
            .collect()
    }

    /// Applies the patch to the old file's text: the new file's text. The lines the hunks show of the old file
    /// (context and deleted) must be where the headers say. The new text ends with a line break as the old one
    /// does, unless a hunk reaching the end of the file says otherwise ("\ No newline at end of file").
    #[cfg(test)]
    pub(crate) fn apply(&self, old: &str) -> Result<String, String> {
        if self.binary {
            return Err("a binary patch has no lines to apply".to_string());
        }
        let mut lines: Vec<&str> = if old.is_empty() {
            Vec::new()
        } else {
            old.split('\n').collect()
        };
        let old_newline = old.ends_with('\n');
        if old_newline {
            lines.pop();
        }
        let mut out: Vec<&str> = Vec::with_capacity(lines.len());
        let mut at = 0;
        let mut new_newline = old_newline || old.is_empty();
        for hunk in &self.hunks {
            let start = file_line(hunk.old_start, hunk.old_count);
            if start < at || start > lines.len() {
                return Err(format!(
                    "the hunk at old line {} is out of place",
                    hunk.old_start
                ));
            }
            out.extend_from_slice(&lines[at..start]);
            at = start;
            // Whether the last new line of the hunk so far ends the file
            // without a line break; None: the hunk has no new line yet.
            let mut last_new: Option<bool> = None;
            let mut previous_new = false;
            for line in &hunk.lines {
                match line {
                    PatchLine::Context(text) | PatchLine::Deleted(text) => {
                        if lines.get(at) != Some(&text.as_str()) {
                            return Err(format!(
                                "the hunk at old line {} does not match old line {}",
                                hunk.old_start,
                                at + 1
                            ));
                        }
                        at += 1;
                        previous_new = matches!(line, PatchLine::Context(_));
                        if previous_new {
                            out.push(text);
                            last_new = Some(false);
                        }
                    }
                    PatchLine::Added(text) => {
                        out.push(text);
                        last_new = Some(false);
                        previous_new = true;
                    }
                    PatchLine::NoNewline => {
                        if previous_new {
                            last_new = Some(true);
                        }
                    }
                }
            }
            if at == lines.len() {
                // The hunk reaches the end of the old file: it says how the
                // new one ends, or its new lines end where an earlier line
                // did, which has its line break.
                new_newline = !last_new.unwrap_or(false);
            }
        }
        out.extend_from_slice(&lines[at..]);
        let mut text = out.join("\n");
        if new_newline && !out.is_empty() {
            text.push('\n');
        }
        Ok(text)
    }
}

/// A hunk's first line in its file, from 0, from its header's start (from 1, or the line before an empty side).
fn file_line(start: usize, count: usize) -> usize {
    if count == 0 {
        start
    } else {
        start.saturating_sub(1)
    }
}

/// Reads a line of a git file's header after the first into `file`; false when `line` is not one.
fn extended_header(file: &mut FilePatch, line: &str) -> bool {
    let rest = |prefix: &str| line.strip_prefix(prefix);
    if let Some(mode) = rest("new file mode ") {
        file.old_path = None;
        file.new_mode = Some(mode.to_string());
    } else if let Some(mode) = rest("deleted file mode ") {
        file.new_path = None;
        file.old_mode = Some(mode.to_string());
    } else if let Some(mode) = rest("old mode ") {
        file.old_mode = Some(mode.to_string());
    } else if let Some(mode) = rest("new mode ") {
        file.new_mode = Some(mode.to_string());
    } else if line.starts_with("index ") || line.starts_with("dissimilarity index ") {
        // Nothing the view shows.
    } else if let Some(name) = rest("--- ") {
        if !file.moved() {
            header_name(&mut file.old_path, name, &mut file.whole_paths);
        }
    } else if let Some(name) = rest("+++ ") {
        if !file.moved() {
            header_name(&mut file.new_path, name, &mut file.whole_paths);
        }
    } else if let Some(name) = rest("rename from ").or_else(|| rest("rename old ")) {
        file.renamed = true;
        moved_name(&mut file.old_path, name);
    } else if let Some(name) = rest("rename to ").or_else(|| rest("rename new ")) {
        file.renamed = true;
        file.whole_paths = moved_name(&mut file.new_path, name);
    } else if let Some(name) = rest("copy from ") {
        file.copied = true;
        moved_name(&mut file.old_path, name);
    } else if let Some(name) = rest("copy to ") {
        file.copied = true;
        file.whole_paths = moved_name(&mut file.new_path, name);
    } else if let Some(index) = rest("similarity index ") {
        file.similarity = index.trim_end_matches('%').parse().ok();
    } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
        file.binary = true;
    } else {
        return false;
    }
    true
}

/// Reads a name of a renamed or copied file into `path`, so far the one of the `diff --git` line. It is always the
/// whole path: returns whether that line has it whole too, so has no prefixes.
fn moved_name(path: &mut Option<String>, name: &str) -> bool {
    let name = unquote_name(name);
    let whole = path.as_deref() != Some(&*name);
    if whole {
        *path = Some(name.into_owned());
    }
    whole
}

/// The file of a `diff --git` line. An unchanged path twice verbatim, even quoted, has no prefixes (`--no-prefix`).
fn git_file(names: &str) -> FilePatch {
    let mut file = FilePatch::default();
    if let Some((old, new)) = git_halves(names)
        && old == new
    {
        let path = unquote_name(old).into_owned();
        (file.old_path, file.new_path) = (Some(path.clone()), Some(path));
        file.whole_paths = true;
    } else {
        (file.old_path, file.new_path) = git_names(names).unzip();
    }
    file
}

/// For an unchanged path the separator is in the middle, even when the
/// path has spaces. The caller checks whether the two halves match.
fn git_halves(names: &str) -> Option<(&str, &str)> {
    let half = names.len() / 2;
    (names.len() % 2 == 1 && names.as_bytes()[half] == b' ')
        .then(|| (&names[..half], &names[half + 1..]))
}

/// With unequal prefixes the space between the two names can be off center.
/// In `before/path after/path` the slash after `after` is still the middle
/// slash once the first prefix is gone, even if the path contains ` b/`.
fn same_git_path(names: &str) -> Option<&str> {
    let (src, rest) = names.split_once('/')?;
    let slashes = || rest.bytes().enumerate().filter(|&(_, b)| b == b'/');
    let (at, _) = slashes().nth(slashes().count() / 2)?;
    let path = &rest[at + 1..];
    let dst = rest[..at].strip_prefix(path)?.strip_prefix(' ')?;
    (!src.is_empty() && !dst.is_empty() && !dst.contains('/') && !path.is_empty()).then_some(path)
}

/// The names of `diff --git a/x b/x`, without their prefixes.
fn git_names(names: &str) -> Option<(String, String)> {
    let paths = |old: &str, new: &str| {
        Some((
            without_prefix(old).to_string(),
            without_prefix(new).to_string(),
        ))
    };
    // Git quotes names, as C strings, when they hold quotes, control
    // characters or (by default) bytes past ASCII.
    if names.starts_with('"') {
        let (old, rest) = unquote(names)?;
        return paths(&old, &unquote_name(rest.strip_prefix(' ')?));
    }
    if let Some(at) = names.as_bytes().windows(2).position(|w| w == b" \"") {
        return paths(&names[..at], &unquote(&names[at + 1..])?.0);
    }
    if let Some((old, new)) = git_halves(names)
        && without_prefix(old) == without_prefix(new)
    {
        return paths(old, new);
    }
    let at = names.as_bytes().windows(3).position(|w| w == b" b/");
    // After `a/`, a literal ` b/` in an unchanged path with a longer
    // destination prefix ends before the midpoint and occurs in both copies.
    if let Some(at) = at
        && names.starts_with("a/")
        && (at + 3 >= names.len() / 2 || !names[at + 3..].contains(" b/"))
    {
        return paths(&names[..at], &names[at + 1..]);
    }
    let (old, new) = names.split_once(' ')?;
    if new.contains(' ') {
        if let Some(path) = same_git_path(names) {
            return Some((path.to_owned(), path.to_owned()));
        }
        let at = at?;
        return paths(&names[..at], &names[at + 1..]);
    }
    if at.is_some() || (old.contains('/') && new.contains('/')) {
        paths(old, new)
    } else {
        None
    }
}

/// A path without its first directory: git's `a/` or `b/`, or the prefix `diff.mnemonicPrefix` gives (`i/`, `w/`).
fn without_prefix(path: &str) -> &str {
    match path.find('/') {
        Some(at) if at > 0 => &path[at + 1..],
        _ => path,
    }
}

/// The name of a `---` or `+++` line: `None` for `/dev/null`, whatever follows it; a tab ends it (`diff -u` puts the
/// time after one).
fn patch_name(name: &str) -> Option<Cow<'_, str>> {
    let name = name.split('\t').next().unwrap_or(name);
    let none = name
        .strip_prefix("/dev/null")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '));
    (!none).then(|| unquote_name(name))
}

/// Reads the name of a `---` or `+++` line of a git header into `path`, so far the one of the `diff --git` line.
/// That one stays when only it has a prefix to leave out: git changes it. When only the name has one, the path is not
/// `whole`: the patch has prefixes.
fn header_name(path: &mut Option<String>, name: &str, whole: &mut bool) {
    let Some(name) = patch_name(name) else {
        *path = None;
        return;
    };
    let short = without_prefix(&name);
    if let Some(path) = path {
        if *whole && path != &*name && path == short {
            *whole = false;
        }
        if path == if *whole { &*name } else { short }
            || !name.contains('/') && (!*whole || path.contains('/'))
        {
            return;
        }
    }
    *path = Some(if *whole { &*name } else { short }.to_string());
}

/// A name git may have quoted: unquoted, or as it is.
fn unquote_name(name: &str) -> Cow<'_, str> {
    match unquote(name) {
        Some((unquoted, "")) => unquoted.into(),
        _ => name.into(),
    }
}

/// The C-style quoted string `text` starts with (git's quoting: `\"`, `\\`, `\t`, `\n`, octal bytes such as
/// `\346\226\207`), and the rest after its closing quote.
fn unquote(text: &str) -> Option<(String, &str)> {
    let body = text.strip_prefix('"')?;
    let bytes = body.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some((String::from_utf8_lossy(&out).into_owned(), &body[i + 1..])),
            b'\\' => {
                let escape = *bytes.get(i + 1)?;
                i += 2;
                out.push(match escape {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'f' => 0x0C,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0B,
                    b'0'..=b'7' => {
                        let mut value = u32::from(escape - b'0');
                        for _ in 0..2 {
                            match bytes.get(i) {
                                Some(&digit @ b'0'..=b'7') => {
                                    value = value * 8 + u32::from(digit - b'0');
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        u8::try_from(value).ok()?
                    }
                    other => other,
                });
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    None
}

/// Reads `@@ -a,b +c,d @@ header`.
fn hunk_header(line: &str) -> Result<PatchHunk, String> {
    let malformed = || format!("malformed hunk header {line:?}");
    let body = line.strip_prefix("@@ ").ok_or_else(malformed)?;
    let end = body.find(" @@").ok_or_else(malformed)?;
    let mut ranges = body[..end].split_ascii_whitespace();
    let (Some(old), Some(new), None) = (ranges.next(), ranges.next(), ranges.next()) else {
        return Err(malformed());
    };
    let range = |text: Option<&str>| -> Result<(usize, usize), String> {
        let text = text.ok_or_else(malformed)?;
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        // The same hunks read on the web, where `usize` has 32 bits.
        let number = |text: &str| match text.parse::<u64>() {
            Ok(number) => Ok(usize::try_from(number).unwrap_or(usize::MAX)),
            Err(_) => Err(malformed()),
        };
        Ok((number(start)?, number(count)?))
    };
    let (old_start, old_count) = range(old.strip_prefix('-'))?;
    let (new_start, new_count) = range(new.strip_prefix('+'))?;
    let header = &body[end + 3..];
    Ok(PatchHunk {
        old_start,
        old_count,
        new_start,
        new_count,
        header: header.strip_prefix(' ').unwrap_or(header).to_string(),
        lines: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(line: &str) -> PatchLine {
        PatchLine::Context(line.to_string())
    }
    fn added(line: &str) -> PatchLine {
        PatchLine::Added(line.to_string())
    }
    fn deleted(line: &str) -> PatchLine {
        PatchLine::Deleted(line.to_string())
    }
    fn one(patch: &str) -> FilePatch {
        let mut files = parse_patch(patch).unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        files.remove(0)
    }

    const MODIFIED: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
index 3b18e51..a8c2f3d 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,4 +1,5 @@ fn main() {
 fn main() {
-    let x = 1;
+    let x = 2;
+    let y = 3;
     println!(\"{x}\");
 }
@@ -10,2 +11,2 @@ fn other() {
 a
-b
+B
";

    const MODIFIED_OLD: &str =
        "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n5\n6\n7\n8\n9\na\nb\n";

    #[test]
    fn a_modified_file() {
        let file = one(MODIFIED);
        assert_eq!(file.old_path.as_deref(), Some("src/lib.rs"));
        assert_eq!(file.new_path.as_deref(), Some("src/lib.rs"));
        assert!(!file.binary && !file.renamed);
        assert_eq!(file.hunks.len(), 2);
        let hunk = &file.hunks[0];
        assert_eq!(
            (
                hunk.old_start,
                hunk.old_count,
                hunk.new_start,
                hunk.new_count
            ),
            (1, 4, 1, 5)
        );
        assert_eq!(hunk.header, "fn main() {");
        assert_eq!(
            hunk.lines,
            vec![
                context("fn main() {"),
                deleted("    let x = 1;"),
                added("    let x = 2;"),
                added("    let y = 3;"),
                context("    println!(\"{x}\");"),
                context("}"),
            ]
        );
        let (old, new, starts) = file.texts();
        assert_eq!(
            old,
            "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\na\nb\n"
        );
        assert_eq!(
            new,
            "fn main() {\n    let x = 2;\n    let y = 3;\n    println!(\"{x}\");\n}\na\nB\n"
        );
        assert_eq!(starts, vec![(0, 0), (9, 10)]);
        assert_eq!(file.text_starts(), vec![(0, 0), (4, 5)]);
        assert_eq!(
            file.apply(MODIFIED_OLD).unwrap(),
            "fn main() {\n    let x = 2;\n    let y = 3;\n    println!(\"{x}\");\n}\n5\n6\n7\n8\n9\na\nB\n"
        );
    }

    #[test]
    fn texts_diff_as_the_hunks_show() {
        let (old, new, _) = one(MODIFIED).texts();
        let model = crate::diff::model::DiffModel::compute(&old, &new);
        assert_eq!(model.stats(), (3, 2));
    }

    #[test]
    fn blocks_are_the_runs_of_changed_lines() {
        use std::ops::Range;
        let blocks = |patch: &str| -> Vec<(Range<usize>, Range<usize>)> {
            one(patch)
                .blocks()
                .into_iter()
                .map(|b| (b.old, b.new))
                .collect()
        };
        assert_eq!(blocks(MODIFIED), vec![(1..2, 1..3), (5..6, 6..7)]);
        // Hunks that touch make one block.
        let adjacent = "--- a/u\n+++ b/u\n@@ -2 +2 @@\n-b\n+B\n@@ -3 +3,2 @@\n-c\n+C\n+D\n";
        assert_eq!(blocks(adjacent), vec![(0..2, 0..3)]);
        // A one-sided block, and one with "\ No newline at end of file".
        let ends = "--- a/e\n+++ b/e\n@@ -1,2 +1,2 @@\n-x\n a\n+y\n\\ No newline at end of file\n";
        assert_eq!(blocks(ends), vec![(0..1, 0..0), (2..2, 1..2)]);
        // Hunks with skipped lines between their headers (`git diff -U0`) make blocks of their own.
        let moved =
            "--- a/m\n+++ b/m\n@@ -2 +1,0 @@ head\n-move me\n@@ -5,0 +5 @@ anchor c\n+move me\n";
        assert_eq!(blocks(moved), vec![(0..1, 0..0), (1..1, 0..1)]);
    }

    #[test]
    fn new_and_deleted_files() {
        let patch = "\
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..e69de29
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+one
+two
diff --git a/gone.txt b/gone.txt
deleted file mode 100755
index e69de29..0000000
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
";
        let files = parse_patch(patch).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(
            (files[0].old_path.as_deref(), files[0].new_path.as_deref()),
            (None, Some("new.txt"))
        );
        assert_eq!(files[0].new_mode.as_deref(), Some("100644"));
        assert_eq!(files[0].apply("").unwrap(), "one\ntwo\n");
        assert_eq!(files[0].texts().2, vec![(0, 0)]);
        assert_eq!(
            (files[1].old_path.as_deref(), files[1].new_path.as_deref()),
            (Some("gone.txt"), None)
        );
        assert_eq!(files[1].old_mode.as_deref(), Some("100755"));
        assert_eq!(files[1].hunks[0].old_count, 1);
        assert_eq!(files[1].apply("bye\n").unwrap(), "");
        let (old, new, starts) = files[1].texts();
        assert_eq!((old.as_str(), new.as_str()), ("bye\n", ""));
        assert_eq!(starts, vec![(0, 0)]);
    }

    #[test]
    fn an_empty_new_file_and_a_mode_change() {
        let patch = "\
diff --git a/empty b/empty
new file mode 100644
index 0000000..e69de29
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
";
        let files = parse_patch(patch).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(
            (files[0].old_path.as_deref(), files[0].new_path.as_deref()),
            (None, Some("empty"))
        );
        assert!(files[0].hunks.is_empty());
        assert_eq!(files[0].apply("").unwrap(), "");
        assert_eq!(files[1].old_path.as_deref(), Some("run.sh"));
        assert_eq!(
            (files[1].old_mode.as_deref(), files[1].new_mode.as_deref()),
            (Some("100644"), Some("100755"))
        );
        assert_eq!(files[1].apply("echo\n").unwrap(), "echo\n");
    }

    #[test]
    fn renames_and_copies() {
        let patch = "\
diff --git a/old name.txt b/new name.txt
similarity index 90%
rename from old name.txt
rename to new name.txt
index 1111111..2222222 100644
--- a/old name.txt
+++ b/new name.txt
@@ -1 +1 @@
-hello
+hello!
diff --git a/a.txt b/c.txt
similarity index 100%
copy from a.txt
copy to c.txt
";
        let files = parse_patch(patch).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files[0].renamed);
        assert_eq!(files[0].similarity, Some(90));
        assert_eq!(files[0].old_path.as_deref(), Some("old name.txt"));
        assert_eq!(files[0].new_path.as_deref(), Some("new name.txt"));
        assert_eq!(files[0].hunks.len(), 1);
        assert_eq!(files[0].apply("hello\n").unwrap(), "hello!\n");
        assert!(files[1].copied && files[1].hunks.is_empty());
        assert_eq!(
            (files[1].old_path.as_deref(), files[1].new_path.as_deref()),
            (Some("a.txt"), Some("c.txt"))
        );
        assert_eq!(files[1].similarity, Some(100));
    }

    #[test]
    fn binary_files() {
        let patch = "\
diff --git a/logo.png b/logo.png
index 1111111..2222222 100644
Binary files a/logo.png and b/logo.png differ
diff --git a/x.bin b/x.bin
new file mode 100644
index 0000000..1234567
GIT binary patch
literal 4
LcmZQzWMT#Y01f~L

literal 0
HcmV?d00001

";
        let files = parse_patch(patch).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files[0].binary && files[1].binary);
        assert!(files[0].hunks.is_empty() && files[1].hunks.is_empty());
        assert_eq!(files[0].old_path.as_deref(), Some("logo.png"));
        assert!(files[0].apply("").is_err());
        assert_eq!(files[0].texts(), (String::new(), String::new(), vec![]));
    }

    #[test]
    fn quoted_names() {
        let patch = "\
diff --git \"a/\\346\\226\\207 \\\"q\\\".txt\" \"b/\\346\\226\\207 \\\"q\\\".txt\"
index 1111111..2222222 100644
--- \"a/\\346\\226\\207 \\\"q\\\".txt\"
+++ \"b/\\346\\226\\207 \\\"q\\\".txt\"
@@ -1 +1 @@
-a
+b
";
        let file = one(patch);
        assert_eq!(file.old_path.as_deref(), Some("文 \"q\".txt"));
        assert_eq!(file.new_path.as_deref(), Some("文 \"q\".txt"));
        assert_eq!(
            git_names("a/x \"b/y\\tz\""),
            Some(("x".to_string(), "y\tz".to_string()))
        );
        assert_eq!(
            git_names("a/x b/y"),
            Some(("x".to_string(), "y".to_string()))
        );
        assert_eq!(
            git_names("a/a b c b/a b c"),
            Some(("a b c".to_string(), "a b c".to_string()))
        );
    }

    #[test]
    fn git_no_prefix_keeps_directories_named_a_and_b() {
        let patch = r#"diff --git a/old file a/old file
deleted file mode 100644
--- a/old file
+++ /dev/null
@@ -1 +0,0 @@
-old
diff --git "b/\346\226\207.txt" "b/\346\226\207.txt"
--- "b/\346\226\207.txt"
+++ "b/\346\226\207.txt"
@@ -1 +1 @@
-a
+b
diff --git b/data.bin b/data.bin
Binary files b/data.bin and b/data.bin differ
diff --git a/old b/new
similarity index 80%
rename from a/old
rename to b/new
--- a/old
+++ b/new
@@ -1 +1 @@
-a
+b
diff --git a/source b/copy
similarity index 80%
copy from a/source
copy to b/copy
--- a/source
+++ b/copy
@@ -1 +1 @@
-a
+b
"#;
        let files = parse_patch(patch).unwrap();
        let paths: Vec<_> = files
            .iter()
            .map(|f| (f.old_path.as_deref(), f.new_path.as_deref()))
            .collect();
        assert_eq!(
            paths,
            [
                (Some("a/old file"), None),
                (Some("b/文.txt"), Some("b/文.txt")),
                (Some("b/data.bin"), Some("b/data.bin")),
                (Some("a/old"), Some("b/new")),
                (Some("a/source"), Some("b/copy")),
            ]
        );
    }

    #[test]
    fn no_newline_at_end_of_file() {
        // The old file lacks the final line break, the new one has it.
        let patch = "\
--- a.txt
+++ b.txt
@@ -1,2 +1,2 @@
 a
-b
\\ No newline at end of file
+b
";
        let file = one(patch);
        assert_eq!(
            file.hunks[0].lines,
            vec![context("a"), deleted("b"), PatchLine::NoNewline, added("b")]
        );
        assert_eq!(file.apply("a\nb").unwrap(), "a\nb\n");
        let (old, new, _) = file.texts();
        assert_eq!((old.as_str(), new.as_str()), ("a\nb", "a\nb\n"));

        // The new one loses it.
        let patch = "\
--- a.txt
+++ b.txt
@@ -1,2 +1,2 @@
 a
-b
+b
\\ No newline at end of file
";
        let file = one(patch);
        assert_eq!(file.apply("a\nb\n").unwrap(), "a\nb");
        let (old, new, _) = file.texts();
        assert_eq!((old.as_str(), new.as_str()), ("a\nb\n", "a\nb"));

        // Neither has it: the last line of both.
        let patch = "\
--- a.txt
+++ b.txt
@@ -1,2 +1,2 @@
-x
+y
 end
\\ No newline at end of file
";
        let file = one(patch);
        assert_eq!(file.apply("x\nend").unwrap(), "y\nend");
        let (old, new, _) = file.texts();
        assert_eq!((old.as_str(), new.as_str()), ("x\nend", "y\nend"));

        // Lines deleted from the end of a file without a final line break.
        let patch = "\
--- a.txt
+++ b.txt
@@ -2 +1,0 @@
-b
\\ No newline at end of file
";
        assert_eq!(one(patch).apply("a\nb").unwrap(), "a\n");
    }

    #[test]
    fn plain_unified_diffs() {
        let patch = "\
--- old/notes.txt\t2024-01-02 10:00:00.000000000 +0800
+++ new/notes.txt\t2024-01-02 10:05:00.000000000 +0800
@@ -1,3 +1,3 @@
 one
-two
+deux
 three
--- other.txt
+++ other.txt
@@ -1 +1 @@
-x
+y
";
        let files = parse_patch(patch).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].old_path.as_deref(), Some("old/notes.txt"));
        assert_eq!(files[0].new_path.as_deref(), Some("new/notes.txt"));
        assert_eq!(
            files[0].apply("one\ntwo\nthree\n").unwrap(),
            "one\ndeux\nthree\n"
        );
        assert_eq!(files[1].apply("x\n").unwrap(), "y\n");
    }

    /// Each file's paths and how many hunks it has.
    fn listed(patch: &str) -> Vec<(Option<String>, Option<String>, usize)> {
        let files = parse_patch(patch).unwrap();
        files
            .into_iter()
            .map(|file| (file.old_path, file.new_path, file.hunks.len()))
            .collect()
    }
    fn modified(path: &str) -> (Option<String>, Option<String>, usize) {
        (Some(path.to_string()), Some(path.to_string()), 1)
    }

    const HUNK: &str = "@@ -1 +1 @@\n-old\n+new\n";

    #[test]
    fn format_patch_lists_a_diff_in_the_commit_message() {
        // `git apply` and `git am` change `config` too.
        let mail = format!(
            "\
From 1234 Mon Sep 17 00:00:00 2001
Subject: [PATCH] Explain a previous change

The earlier change was:

--- a/config
+++ b/config
{HUNK}---
 file | 2 +-
 1 file changed, 1 insertion(+), 1 deletion(-)

diff --git a/file b/file
--- a/file
+++ b/file
{HUNK}-- 
2.50.0

"
        );
        let expected = [modified("config"), modified("file")];
        assert_eq!(listed(&mail), expected);
        assert_eq!(listed(&mail.replace('\n', "\r\n")), expected);
        assert_eq!(listed(&mail.repeat(2)), [&expected[..], &expected].concat());

        // After a file, without any message.
        let patch = format!(
            "\
diff --git a/file b/file
--- a/file
+++ b/file
{HUNK}From 1234 Mon Sep 17 00:00:00 2001
--- a/config
+++ b/config
{HUNK}diff --git a/other b/other
--- a/other
+++ b/other
{HUNK}"
        );
        assert_eq!(
            listed(&patch),
            [modified("file"), modified("config"), modified("other")]
        );
    }

    #[test]
    fn format_patch_skips_a_part_of_a_diff_in_the_commit_message() {
        for quote in [
            // Only its names, a hunk without them, or a `diff --git` line.
            "--- before\n+++ after\n",
            "@@ -1 +1 @@\n-old\n+new\n",
            "@@ something @@\n",
            "--- before\n+++ after\n@@ ... @@\n-old\n+new\n",
            "diff --git a/quoted b/quoted\n",
            // A hunk git cannot read.
            "--- before\n+++ after\n@@ -1,9 +1,9 @@\n-old\n+new\n...\n",
            "--- before\n+++ after\n@@ -... @@\n-old\n+new\n",
        ] {
            let mail = format!(
                "\
From 1234 Mon Sep 17 00:00:00 2001
Subject: [PATCH] Explain a previous change

{quote}
---
diff --git a/file b/file
--- a/file
+++ b/file
{HUNK}"
            );
            assert_eq!(listed(&mail), [modified("file")], "{quote}");
        }
    }

    #[test]
    fn a_broken_hunk_is_an_error_where_a_file_has_it() {
        let git =
            "From 1234 Mon Sep 17 00:00:00 2001\n\ndiff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -bad\n";
        assert!(parse_patch(git).unwrap_err().starts_with("line 6:"));
        // The mail's own diff, when no git file follows.
        let plain = "From 1234 Mon Sep 17 00:00:00 2001\n\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n a\n";
        assert!(parse_patch(plain).unwrap_err().contains("ends early"));
    }

    #[test]
    fn a_git_header_ends_at_a_line_git_does_not_know() {
        // The mode change is one file, the plain diff after it another.
        for between in [
            "\n",
            "From 1234 Mon Sep 17 00:00:00 2001\nrename to message\n\n",
        ] {
            let patch = format!(
                "\
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
{between}--- a/config
+++ b/config
{HUNK}"
            );
            let files = parse_patch(&patch).unwrap();
            assert_eq!(files.len(), 2, "{files:?}");
            assert_eq!(files[0].new_path.as_deref(), Some("run.sh"));
            assert_eq!(files[0].new_mode.as_deref(), Some("100755"));
            assert_eq!(files[1].new_path.as_deref(), Some("config"));
            assert_eq!(
                (files[1].new_mode.as_deref(), files[1].hunks.len()),
                (None, 1)
            );
        }
        // So are a binary file and a plain diff.
        let patch = format!(
            "diff --git a/none b/none\ndiff --git a/logo b/logo\nindex 1..2 100644\nBinary files a/logo and b/logo differ\n\
             --- a/config\n+++ b/config\n{HUNK}"
        );
        assert_eq!(
            listed(&patch),
            [
                (Some("none".into()), Some("none".into()), 0),
                (Some("logo".into()), Some("logo".into()), 0),
                modified("config")
            ]
        );
        // Not without another line: the names after other text are its own.
        let patch = format!("diff --git a/x b/x\n\n--- a/x\n+++ b/x\n{HUNK}");
        assert_eq!(listed(&patch), [modified("x")]);
        // The names are header lines as the others, in any order.
        let patch = format!(
            "\
diff --git a/x b/x
--- a/config
old mode 100644
+++ b/config
new mode 100755
{HUNK}"
        );
        assert_eq!(listed(&patch), [modified("config")]);
        assert_eq!(one(&patch).new_mode.as_deref(), Some("100755"));
    }

    #[test]
    fn mode_changes_with_unequal_git_prefixes_keep_spaces_in_the_path() {
        // A mode-only diff has no --- / +++ lines to supply the name.
        for (src, path) in [
            ("before", "docs/start here.sh"),
            ("before", "one two"),
            ("before", "dir b/start here.sh"),
            ("a", "dir b/start here.sh"),
        ] {
            let patch =
                format!("diff --git {src}/{path} after/{path}\nold mode 100644\nnew mode 100755\n");
            assert_eq!(listed(&patch), [(Some(path.into()), Some(path.into()), 0)]);
        }
    }

    #[test]
    fn git_names_keep_a_new_directory_in_the_destination() {
        assert_eq!(
            git_names("a/start.sh b/docs/start.sh"),
            Some(("start.sh".into(), "docs/start.sh".into()))
        );
    }

    #[test]
    fn paths_are_those_git_changes() {
        let file =
            |old: &str, new: &str| format!("diff --git {old} {new}\n--- {old}\n+++ {new}\n{HUNK}");
        // `git apply` takes the first directory off every path of a patch.
        let patch = [
            file("a/a/x", "b/a/x"),
            file("a/config", "a/config"),
            file("src/y", "src/y"),
            format!("--- a/plain\n+++ b/plain\n{HUNK}"),
        ]
        .concat();
        assert_eq!(
            listed(&patch),
            ["a/x", "config", "y", "plain"].map(modified)
        );
        // A rename has prefixes too, in its first line.
        for names in ["a/x b/y", "i/x w/y"] {
            let patch = format!(
                "diff --git {names}\nrename from x\nrename to y\n{}",
                file("a/z", "a/z")
            );
            assert_eq!(
                listed(&patch),
                [(Some("x".into()), Some("y".into()), 0), modified("z")]
            );
        }
        // Only the names have them.
        let patch = format!(
            "diff --git src/x src/x\n--- a/src/x\n+++ b/src/x\n{HUNK}{}",
            file("a/z", "a/z")
        );
        assert_eq!(listed(&patch), ["src/x", "z"].map(modified));
        // `diff.mnemonicPrefix`.
        assert_eq!(listed(&file("i/src/x", "w/src/x")), [modified("src/x")]);
        assert_eq!(
            listed("diff --git i/run.sh w/run.sh\nold mode 100644\nnew mode 100755\n"),
            [(Some("run.sh".into()), Some("run.sh".into()), 0)]
        );
        // A file deleted, with the time after a space.
        let patch = "--- config\n+++ /dev/null 1970-01-01 00:00:00 +0000\n@@ -1 +0,0 @@\n-old\n";
        assert_eq!(listed(patch), [(Some("config".into()), None, 1)]);
        // Without prefixes at all the patch needs `-p0`.
        let patch = [file("a/x", "a/x"), file("src/y", "src/y")].concat();
        assert_eq!(listed(&patch), ["a/x", "src/y"].map(modified));
    }

    #[test]
    fn mail_without_a_git_header_keeps_its_unified_diff() {
        let patch = "\
From 1234 Mon Sep 17 00:00:00 2001
Subject: [PATCH] Edited mail

--- before
+++ after
@@ -1 +1 @@
-old
+new
";
        let file = one(patch);
        assert_eq!(file.new_path.as_deref(), Some("after"));
        assert_eq!(file.apply("old\n").unwrap(), "new\n");
    }

    #[test]
    fn format_patch_preamble_and_odd_lines() {
        let patch = "\
From 1234 Mon Sep 17 00:00:00 2001
From: Someone <someone@example.com>
Subject: [PATCH] Change things

---
 f | 2 +-
 1 file changed, 1 insertion(+), 1 deletion(-)

diff --git a/f b/f
index 1..2 100644
--- a/f
+++ b/f
@@ -1,4 +1,4 @@
 --- not a header
--- deleted dashes
+++ added pluses

 last
--
2.40.0
";
        let file = one(patch);
        assert_eq!(
            file.hunks[0].lines,
            vec![
                context("--- not a header"),
                deleted("-- deleted dashes"),
                added("++ added pluses"),
                context(""),
                context("last")
            ]
        );
        assert_eq!(
            file.apply("--- not a header\n-- deleted dashes\n\nlast\n")
                .unwrap(),
            "--- not a header\n++ added pluses\n\nlast\n"
        );
    }

    #[test]
    fn a_blank_context_line_without_its_space() {
        let patch = "--- a\n+++ b\n@@ -1,3 +1,3 @@\n x\n\n-y\n+z\n";
        let file = one(patch);
        assert_eq!(
            file.hunks[0].lines,
            vec![context("x"), context(""), deleted("y"), added("z")]
        );
        assert_eq!(file.apply("x\n\ny\n").unwrap(), "x\n\nz\n");
    }

    #[test]
    fn crlf_lines_keep_their_cr() {
        let patch = "diff --git a/w.txt b/w.txt\r\n--- a/w.txt\r\n+++ b/w.txt\r\n@@ -1,2 +1,2 @@\r\n one\r\n-two\r\n+TWO\r\n";
        let file = one(patch);
        assert_eq!(file.new_path.as_deref(), Some("w.txt"));
        assert_eq!(
            file.hunks[0].lines,
            vec![context("one\r"), deleted("two\r"), added("TWO\r")]
        );
        assert_eq!(file.apply("one\r\ntwo\r\n").unwrap(), "one\r\nTWO\r\n");
        let (old, new, _) = file.texts();
        assert_eq!(
            (old.as_str(), new.as_str()),
            ("one\r\ntwo\r\n", "one\r\nTWO\r\n")
        );
    }

    #[test]
    fn hunk_headers() {
        let hunk = hunk_header("@@ -3 +4,0 @@").unwrap();
        assert_eq!(
            (
                hunk.old_start,
                hunk.old_count,
                hunk.new_start,
                hunk.new_count
            ),
            (3, 1, 4, 0)
        );
        assert_eq!(hunk.header, "");
        let hunk = hunk_header("@@ -1,2 +1,3 @@ impl Foo {").unwrap();
        assert_eq!(hunk.header, "impl Foo {");
        assert!(hunk_header("@@ -1,2 @@").is_err());
        assert!(hunk_header("@@ -a +1 @@").is_err());
        assert!(hunk_header("@@ -1 +1").is_err());
        assert!(
            parse_patch("--- a\n+++ b\n@@ -x +1 @@\n")
                .unwrap_err()
                .starts_with("line 3:")
        );
    }

    #[test]
    fn malformed_hunks() {
        let early = parse_patch("--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\n").unwrap_err();
        assert!(early.contains("ends early"), "{early}");
        let unexpected = parse_patch("--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\n?b\n").unwrap_err();
        assert!(unexpected.starts_with("line 5:"), "{unexpected}");
        let more = parse_patch("--- a\n+++ b\n@@ -1 +1 @@\n-a\n-b\n+c\n").unwrap_err();
        assert!(more.starts_with("line 5:"), "{more}");
        assert_eq!(parse_patch("").unwrap(), vec![]);
        assert_eq!(parse_patch("just some text\n").unwrap(), vec![]);
    }

    #[test]
    fn apply_checks_the_old_lines() {
        let file = one(MODIFIED);
        let error = file.apply("fn main() {\n    let x = 5;\n").unwrap_err();
        assert!(error.contains("old line 2"), "{error}");
        let file = one("--- a\n+++ b\n@@ -5 +5 @@\n-x\n+y\n");
        assert!(file.apply("a\n").unwrap_err().contains("out of place"));
        let file = one("--- a\n+++ b\n@@ -1 +1 @@\n-é日本\n+🎉\n");
        assert_eq!(file.apply("é日本\nrest").unwrap(), "🎉\nrest");
    }

    #[test]
    fn apply_appends_and_keeps_the_end() {
        // Adding after a last line without a line break changes that line.
        let file = one("--- a\n+++ b\n@@ -1 +1,2 @@\n-a\n\\ No newline at end of file\n+a\n+b\n");
        assert_eq!(file.apply("a").unwrap(), "a\nb\n");
        // A hunk away from the end keeps how the file ends.
        let file = one("--- a\n+++ b\n@@ -1 +1 @@\n-a\n+A\n");
        assert_eq!(file.apply("a\nb").unwrap(), "A\nb");
        assert_eq!(file.apply("a\nb\n").unwrap(), "A\nb\n");
    }
}
