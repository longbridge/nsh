//! Output reporters for `nsh test`: machine-readable JSON (`--reporter json`)
//! and GitHub Actions workflow annotations + step summary
//! (`--reporter github-actions`).

use std::{fmt::Write as _, fs::OpenOptions, io::Write as _, path::Path, time::Duration};

use nsh_testing::{FailureLocation, TestResult, TestStatus};
use serde::Serialize;

/// Schema version of `nsh test --reporter json`.
pub(crate) const JSON_REPORT_VERSION: u32 = 1;

/// How `nsh test` reports results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Reporter {
    /// Human-readable terminal output on stderr.
    #[default]
    Default,
    /// Single versioned JSON document on stdout, for agents and tools.
    Json,
    /// GitHub Actions workflow commands (`::error`, `::notice`) on stdout,
    /// plus a Markdown summary appended to `GITHUB_STEP_SUMMARY` when set.
    #[value(name = "github-actions")]
    GithubActions,
}

/// Aggregate test counts passed to reporters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SummaryCounts {
    pub(crate) passed: usize,
    pub(crate) failed: usize,
    pub(crate) skipped: usize,
    pub(crate) todo: usize,
    pub(crate) flaky: usize,
}

impl SummaryCounts {
    pub(crate) fn total(&self) -> usize {
        self.passed + self.failed + self.skipped + self.todo
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    version: u32,
    ok: bool,
    summary: JsonSummary,
    files: Vec<JsonFile<'a>>,
}

#[derive(Serialize)]
struct JsonSummary {
    total: usize,
    passed: usize,
    failed: usize,
    skipped: usize,
    todo: usize,
    flaky: usize,
    elapsed_ms: u64,
}

#[derive(Serialize)]
struct JsonFile<'a> {
    file: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a str>,
    tests: Vec<JsonTest<'a>>,
}

#[derive(Serialize)]
struct JsonTest<'a> {
    name: &'a str,
    status: &'static str,
    elapsed_ms: u64,
    attempts: u32,
    flaky: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<JsonFailure<'a>>,
}

#[derive(Serialize)]
struct JsonFailure<'a> {
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<&'a FailureLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    matcher: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stack: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screen: Option<&'a [String]>,
}

/// Formats the test run as a single compact versioned JSON document.
pub(crate) fn json_report(
    counts: &SummaryCounts,
    files: &[(String, Vec<TestResult>, Option<String>)],
    elapsed: Duration,
) -> String {
    let report = JsonReport {
        version: JSON_REPORT_VERSION,
        ok: counts.failed == 0,
        summary: JsonSummary {
            total: counts.total(),
            passed: counts.passed,
            failed: counts.failed,
            skipped: counts.skipped,
            todo: counts.todo,
            flaky: counts.flaky,
            elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        },
        files: files
            .iter()
            .map(|(file, results, error)| JsonFile {
                file: file.as_str(),
                error: error.as_deref(),
                tests: results
                    .iter()
                    .map(|r| JsonTest {
                        name: r.name.as_str(),
                        status: match r.status {
                            TestStatus::Passed => "passed",
                            TestStatus::Failed => "failed",
                            TestStatus::Skipped => "skipped",
                            TestStatus::Todo => "todo",
                        },
                        elapsed_ms: u64::try_from(r.elapsed.as_millis()).unwrap_or(u64::MAX),
                        attempts: r.attempts,
                        flaky: r.status == TestStatus::Passed && r.attempts > 1,
                        failure: r.failure.as_ref().map(|f| JsonFailure {
                            message: f.message.as_str(),
                            location: f.location.as_ref(),
                            code: f.code.as_deref(),
                            matcher: f.matcher.as_deref(),
                            expected: f.expected.as_deref(),
                            actual: f.actual.as_deref(),
                            path: f.path.as_deref(),
                            stack: f.stack.as_deref(),
                            screen: f.screen.as_deref(),
                        }),
                    })
                    .collect(),
            })
            .collect(),
    };
    serde_json::to_string(&report).expect("test report serializes to JSON")
}

/// Escapes a GitHub Actions workflow command property value (`file`, `title`).
pub(crate) fn escape_gha_property(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\r' => out.push_str("%0D"),
            '\n' => out.push_str("%0A"),
            ':' => out.push_str("%3A"),
            ',' => out.push_str("%2C"),
            other => out.push(other),
        }
    }
    out
}

/// Escapes a GitHub Actions workflow command message body (after `::`).
pub(crate) fn escape_gha_data(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\r' => out.push_str("%0D"),
            '\n' => out.push_str("%0A"),
            other => out.push(other),
        }
    }
    out
}

/// Builds GitHub Actions workflow commands (`::error ...`, `::notice ...`) for
/// failed tests, file-level errors, and flaky passes.
pub(crate) fn github_actions_commands(
    files: &[(String, Vec<TestResult>, Option<String>)],
) -> Vec<String> {
    let mut lines = Vec::new();
    for (file, results, file_error) in files {
        for result in results {
            match result.status {
                TestStatus::Failed => {
                    let failure = result.failure.as_ref();
                    let loc = failure.and_then(|f| f.location.as_ref());
                    let loc_file = loc.map(|l| l.file.as_str()).unwrap_or(file.as_str());
                    let mut props = format!("file={}", escape_gha_property(loc_file));
                    if let Some(loc) = loc {
                        let _ = write!(props, ",line={}", loc.line);
                        if let Some(col) = loc.column {
                            let _ = write!(props, ",col={col}");
                        }
                    }
                    let _ = write!(props, ",title={}", escape_gha_property(&result.name));
                    let mut msg = failure
                        .map(|f| f.message.clone())
                        .unwrap_or_else(|| "test failed".to_owned());
                    if let Some(path) = failure.and_then(|f| f.path.as_deref()) {
                        let _ = write!(msg, " (at {path})");
                    }
                    if let Some(code) = failure.and_then(|f| f.code.as_deref())
                        && !msg.contains(code)
                    {
                        let _ = write!(msg, " [{code}]");
                    }
                    lines.push(format!("::error {props}::{}", escape_gha_data(&msg)));
                }
                TestStatus::Passed if result.attempts > 1 => {
                    let title = format!("{} (flaky)", result.name);
                    lines.push(format!(
                        "::notice file={},title={}::Passed on attempt {} (flaky)",
                        escape_gha_property(file),
                        escape_gha_property(&title),
                        result.attempts
                    ));
                }
                _ => {}
            }
        }
        if let Some(error) = file_error {
            let title = format!("Failed to load {file}");
            lines.push(format!(
                "::error file={},title={}::{}",
                escape_gha_property(file),
                escape_gha_property(&title),
                escape_gha_data(error)
            ));
        }
    }
    lines
}

/// Renders a concise Markdown summary suitable for `GITHUB_STEP_SUMMARY`.
pub(crate) fn github_step_summary(
    counts: &SummaryCounts,
    files: &[(String, Vec<TestResult>, Option<String>)],
    elapsed: Duration,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## nsh test\n");
    let _ = writeln!(
        out,
        "| Total | Passed | Failed | Skipped | Todo | Flaky | Duration |"
    );
    let _ = writeln!(out, "| ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} | {} | {} |",
        counts.total(),
        counts.passed,
        counts.failed,
        counts.skipped,
        counts.todo,
        counts.flaky,
        crate::ui::duration(elapsed),
    );

    let mut failed_rows: Vec<(String, String, String)> = Vec::new();
    let mut flaky_rows: Vec<(String, String, u32)> = Vec::new();
    for (file, results, file_error) in files {
        for result in results {
            if result.status == TestStatus::Failed {
                let failure = result.failure.as_ref();
                let location = match failure.and_then(|f| f.location.as_ref()) {
                    Some(loc) => match loc.column {
                        Some(col) => format!("{}:{}:{}", loc.file, loc.line, col),
                        None => format!("{}:{}", loc.file, loc.line),
                    },
                    None => file.clone(),
                };
                let mut detail = failure
                    .map(|f| {
                        f.message
                            .lines()
                            .next()
                            .unwrap_or(f.message.as_str())
                            .to_owned()
                    })
                    .unwrap_or_else(|| "test failed".to_owned());
                if let Some(path) = failure.and_then(|f| f.path.as_deref()) {
                    let _ = write!(detail, " (at `{path}`)");
                }
                if let Some(code) = failure.and_then(|f| f.code.as_deref())
                    && !detail.contains(code)
                {
                    let _ = write!(detail, " (`{code}`)");
                }
                failed_rows.push((result.name.clone(), location, detail));
            } else if result.status == TestStatus::Passed && result.attempts > 1 {
                flaky_rows.push((result.name.clone(), file.clone(), result.attempts));
            }
        }
        if let Some(error) = file_error {
            let first_line = error.lines().next().unwrap_or(error.as_str()).to_owned();
            failed_rows.push((format!("{file} (load error)"), file.clone(), first_line));
        }
    }

    if !failed_rows.is_empty() {
        let _ = writeln!(out, "\n### Failed tests\n");
        let _ = writeln!(out, "| Test | Location | Details |");
        let _ = writeln!(out, "| --- | --- | --- |");
        for (name, location, detail) in failed_rows {
            let _ = writeln!(
                out,
                "| {} | `{}` | {} |",
                escape_md_cell(&name),
                escape_md_cell(&location),
                escape_md_cell(&detail),
            );
        }
    }

    if !flaky_rows.is_empty() {
        let _ = writeln!(out, "\n### Flaky tests\n");
        let _ = writeln!(out, "| Test | File | Attempts |");
        let _ = writeln!(out, "| --- | --- | ---: |");
        for (name, file, attempts) in flaky_rows {
            let _ = writeln!(
                out,
                "| {} | `{}` | {} |",
                escape_md_cell(&name),
                escape_md_cell(&file),
                attempts,
            );
        }
    }

    out
}

/// Appends `markdown` to the `GITHUB_STEP_SUMMARY` file at `path`.
pub(crate) fn append_github_step_summary(path: &Path, markdown: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(markdown.as_bytes())
}

fn escape_md_cell(text: &str) -> String {
    text.replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use nsh_testing::Failure;

    use super::*;

    fn sample_files() -> Vec<(String, Vec<TestResult>, Option<String>)> {
        let mut fail = Failure::new(
            "expected {\"items\":[{\"price\":10}]} to equal {\"items\":[{\"price\":20}]}",
        );
        fail.location = Some(FailureLocation::new("App.test.tsx", 12, Some(5)));
        fail.matcher = Some("toEqual".into());
        fail.expected = Some(r#"{"items":[{"price":20}]}"#.into());
        fail.actual = Some(r#"{"items":[{"price":10}]}"#.into());
        fail.path = Some("$.items[0].price".into());
        fail.code = Some("ERR_NSH_TEST_DISABLED".into());
        fail.stack = Some("    at <anonymous> (App.test.tsx:12:5)".into());

        let mut flaky = TestResult::new(
            "Cart › retries",
            Duration::from_millis(80),
            TestStatus::Passed,
            None,
        );
        flaky.attempts = 2;

        vec![(
            "App.test.tsx".into(),
            vec![
                TestResult::new(
                    "Cart › adds",
                    Duration::from_millis(12),
                    TestStatus::Passed,
                    None,
                ),
                flaky,
                TestResult::new(
                    "Cart › price",
                    Duration::from_millis(30),
                    TestStatus::Failed,
                    Some(fail),
                ),
                TestResult::new("Cart › skipped", Duration::ZERO, TestStatus::Skipped, None),
                TestResult::new("Cart › todo", Duration::ZERO, TestStatus::Todo, None),
            ],
            None,
        )]
    }

    #[test]
    fn json_report_contains_version_counts_attempts_and_structured_failure() {
        let counts = SummaryCounts {
            passed: 2,
            failed: 1,
            skipped: 1,
            todo: 1,
            flaky: 1,
        };
        let files = sample_files();
        let raw = json_report(&counts, &files, Duration::from_millis(150));
        let v: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(v["version"], 1);
        assert_eq!(v["ok"], false);
        assert_eq!(v["summary"]["total"], 5);
        assert_eq!(v["summary"]["passed"], 2);
        assert_eq!(v["summary"]["failed"], 1);
        assert_eq!(v["summary"]["skipped"], 1);
        assert_eq!(v["summary"]["todo"], 1);
        assert_eq!(v["summary"]["flaky"], 1);
        assert_eq!(v["summary"]["elapsed_ms"], 150);

        let tests = v["files"][0]["tests"].as_array().unwrap();
        assert_eq!(tests[1]["name"], "Cart › retries");
        assert_eq!(tests[1]["status"], "passed");
        assert_eq!(tests[1]["attempts"], 2);
        assert_eq!(tests[1]["flaky"], true);

        let failure = &tests[2]["failure"];
        assert_eq!(failure["location"]["file"], "App.test.tsx");
        assert_eq!(failure["location"]["line"], 12);
        assert_eq!(failure["location"]["column"], 5);
        assert_eq!(failure["code"], "ERR_NSH_TEST_DISABLED");
        assert_eq!(failure["matcher"], "toEqual");
        assert_eq!(failure["path"], "$.items[0].price");
        assert_eq!(failure["expected"], r#"{"items":[{"price":20}]}"#);
        assert_eq!(failure["actual"], r#"{"items":[{"price":10}]}"#);
    }

    #[test]
    fn gha_escaping_handles_special_characters() {
        assert_eq!(
            escape_gha_property("a:b,c%d\ne\rf"),
            "a%3Ab%2Cc%25d%0Ae%0Df"
        );
        assert_eq!(
            escape_gha_data("100% failed\nline2\r"),
            "100%25 failed%0Aline2%0D"
        );
    }

    #[test]
    fn github_actions_commands_emit_escaped_error_and_flaky_notice() {
        let mut fail = Failure::new("100% broken\nsecond line");
        fail.location = Some(FailureLocation::new("dir/a,b:c.test.tsx", 7, Some(3)));
        fail.path = Some("$.items[2].price".into());
        fail.code = Some("ERR_NSH_TEST_NOT_FOUND".into());

        let mut flaky = TestResult::new(
            "flaky: case, 1",
            Duration::from_millis(50),
            TestStatus::Passed,
            None,
        );
        flaky.attempts = 3;

        let files = vec![(
            "dir/a,b:c.test.tsx".into(),
            vec![
                flaky,
                TestResult::new(
                    "broken: case, 2",
                    Duration::from_millis(10),
                    TestStatus::Failed,
                    Some(fail),
                ),
            ],
            None,
        )];

        let cmds = github_actions_commands(&files);
        assert_eq!(cmds.len(), 2);
        assert_eq!(
            cmds[0],
            "::notice file=dir/a%2Cb%3Ac.test.tsx,title=flaky%3A case%2C 1 (flaky)::Passed on attempt 3 (flaky)"
        );
        assert_eq!(
            cmds[1],
            "::error file=dir/a%2Cb%3Ac.test.tsx,line=7,col=3,title=broken%3A case%2C 2::100%25 broken%0Asecond line (at $.items[2].price) [ERR_NSH_TEST_NOT_FOUND]"
        );
    }

    #[test]
    fn github_step_summary_renders_tables_and_appends_to_file() {
        let counts = SummaryCounts {
            passed: 2,
            failed: 1,
            skipped: 1,
            todo: 1,
            flaky: 1,
        };
        let files = sample_files();
        let md = github_step_summary(&counts, &files, Duration::from_millis(250));
        assert!(md.contains("## nsh test"), "{md}");
        assert!(md.contains("| 5 | 2 | 1 | 1 | 1 | 1 |"), "{md}");
        assert!(md.contains("### Failed tests"), "{md}");
        assert!(md.contains("`App.test.tsx:12:5`"), "{md}");
        assert!(md.contains("`$.items[0].price`"), "{md}");
        assert!(md.contains("### Flaky tests"), "{md}");
        assert!(md.contains("Cart › retries"), "{md}");

        let dir = std::env::temp_dir().join(format!("nsh-gha-summary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let summary_path = dir.join("summary.md");
        append_github_step_summary(&summary_path, &md).unwrap();
        let written = std::fs::read_to_string(&summary_path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(written, md);
    }
}
