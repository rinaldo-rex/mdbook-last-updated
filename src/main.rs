use std::io;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::OnceLock;

use chrono::{DateTime, NaiveDate, Utc};
use mdbook_preprocessor::book::{Book, BookItem};
use mdbook_preprocessor::errors::{Error, Result};
use mdbook_preprocessor::{parse_input, Preprocessor, PreprocessorContext};
use regex::{Captures, Regex};
use semver::{Version, VersionReq};

const TOKEN_RE: &str = r"\{\{\s*last-updated(?:\s*:\s*(\w+))?\s*\}\}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ScriptStyle {
    #[default]
    Normal,
    Subscript,
    Superscript,
}

fn main() {
    let preprocessor = LastUpdatedPreprocessor;

    if let Err(err) = run(&preprocessor) {
        eprintln!("last-updated preprocessor failed: {err}");
        process::exit(1);
    }
}

fn run(preprocessor: &dyn Preprocessor) -> Result<()> {
    let mut args = std::env::args();
    let _program = args.next();

    if let Some(command) = args.next() {
        match command.as_str() {
            "supports" => {
                let renderer = args.next().unwrap_or_default();
                process::exit(if preprocessor.supports_renderer(&renderer)? {
                    0
                } else {
                    1
                });
            }
            unknown => {
                return Err(Error::msg(format!("unknown command: {unknown}")));
            }
        }
    }

    let (ctx, book) = parse_input(io::stdin())?;
    check_mdbook_version(&ctx)?;
    let processed_book = preprocessor.run(&ctx, book)?;
    serde_json::to_writer(io::stdout(), &processed_book)?;

    Ok(())
}

#[derive(Default)]
struct LastUpdatedPreprocessor;

impl Preprocessor for LastUpdatedPreprocessor {
    fn name(&self) -> &str {
        "last-updated"
    }

    fn run(&self, ctx: &PreprocessorContext, mut book: Book) -> Result<Book> {
        let today = Utc::now().date_naive();
        let book_src = ctx.config.book.src.clone();
        let short = ctx
            .config
            .get::<bool>("preprocessor.last-updated.short")?
            .unwrap_or(false);
        let default_style = script_style_from_config(ctx)?;

        book.for_each_mut(|item| {
            if let BookItem::Chapter(chapter) = item {
                let chapter_path = chapter
                    .source_path
                    .clone()
                    .or_else(|| chapter.path.clone());
                let chapter_name = chapter.name.clone();

                chapter.content = render_content(
                    &chapter.content,
                    chapter_name.as_str(),
                    chapter_path.as_deref(),
                    &ctx.root,
                    &book_src,
                    today,
                    short,
                    default_style,
                    true,
                );

                chapter.name = render_content(
                    &chapter.name,
                    chapter_name.as_str(),
                    chapter_path.as_deref(),
                    &ctx.root,
                    &book_src,
                    today,
                    short,
                    default_style,
                    false,
                );
            }
        });

        Ok(book)
    }

    fn supports_renderer(&self, _renderer: &str) -> Result<bool> {
        Ok(true)
    }
}

fn check_mdbook_version(ctx: &PreprocessorContext) -> Result<()> {
    let Some(mdbook_version) = Version::parse(&ctx.mdbook_version).ok() else {
        return Ok(());
    };

    let version_req = VersionReq::parse("^0.5")?;
    if !version_req.matches(&mdbook_version) {
        eprintln!(
            "warning: mdbook-last-updated was built for mdBook 0.5.x, but mdBook {} is running",
            ctx.mdbook_version
        );
    }

    Ok(())
}

fn script_style_from_config(ctx: &PreprocessorContext) -> Result<ScriptStyle> {
    let subscript = ctx
        .config
        .get::<bool>("preprocessor.last-updated.subscript")?
        .unwrap_or(false);
    let superscript = ctx
        .config
        .get::<bool>("preprocessor.last-updated.superscript")?
        .unwrap_or(false);

    if superscript {
        Ok(ScriptStyle::Superscript)
    } else if subscript {
        Ok(ScriptStyle::Subscript)
    } else {
        Ok(ScriptStyle::Normal)
    }
}

fn parse_script_style(value: &str) -> Option<ScriptStyle> {
    match value.trim().to_ascii_lowercase().as_str() {
        "subscript" => Some(ScriptStyle::Subscript),
        "superscript" => Some(ScriptStyle::Superscript),
        _ => None,
    }
}

/// Wrap relative text for mdBook's MathJax pass.
///
/// mdBook markdown strips one layer of backslashes, so delimiters and LaTeX
/// commands must be double-escaped in preprocessor output. See:
/// https://rust-lang.github.io/mdBook/format/mathjax.html
fn format_output(text: &str, style: ScriptStyle) -> String {
    let escaped = escape_latex_text(text);
    match style {
        ScriptStyle::Normal => text.to_string(),
        ScriptStyle::Subscript => format!(r"\\( _{{\\text{{{escaped}}}}} \\)"),
        ScriptStyle::Superscript => format!(r"\\( ^{{\\text{{{escaped}}}}} \\)"),
    }
}

fn escape_latex_text(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\\' => r"\\".to_string(),
            '{' => r"\{".to_string(),
            '}' => r"\}".to_string(),
            _ => c.to_string(),
        })
        .collect()
}

fn render_content(
    content: &str,
    chapter_name: &str,
    chapter_path: Option<&Path>,
    book_root: &Path,
    book_src: &Path,
    today: NaiveDate,
    short: bool,
    default_style: ScriptStyle,
    apply_style: bool,
) -> String {
    token_regex()
        .replace_all(content, |captures: &Captures<'_>| {
            let style = if apply_style {
                match captures.get(1).map(|m| m.as_str()) {
                    Some(modifier) => match parse_script_style(modifier) {
                        Some(style) => style,
                        None => {
                            warn(
                                chapter_name,
                                &format!(
                                    "unknown script style '{modifier}'; expected subscript or superscript"
                                ),
                            );
                            default_style
                        }
                    },
                    None => default_style,
                }
            } else {
                ScriptStyle::Normal
            };

            let target_date = page_git_date(book_root, book_src, chapter_path).unwrap_or_else(|| {
                warn(
                    chapter_name,
                    "could not read git commit date for this page; using build date",
                );
                today
            });

            let text = relative_date_text(today, target_date, short);
            format_output(&text, style)
        })
        .into_owned()
}

fn token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(TOKEN_RE).expect("token regex should compile"))
}

fn find_git_root(start: &Path) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        if dir.join(".git").exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn page_git_date(book_root: &Path, book_src: &Path, chapter_path: Option<&Path>) -> Option<NaiveDate> {
    let chapter_path = chapter_path?;
    let file_path = book_root.join(book_src).join(chapter_path);
    let git_root = find_git_root(book_root)?;
    let relative_path = file_path.strip_prefix(&git_root).ok()?;
    let git_path = normalize_git_path(relative_path.to_path_buf());

    let output = Command::new("git")
        .arg("-C")
        .arg(&git_root)
        .arg("log")
        .arg("-1")
        .arg("--format=%cI")
        .arg("--")
        .arg(git_path)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8(output.stdout).ok()?;
    let commit_date = stdout.trim();
    if commit_date.is_empty() {
        return None;
    }

    DateTime::parse_from_rfc3339(commit_date)
        .ok()
        .map(|date_time| date_time.with_timezone(&Utc).date_naive())
}

fn normalize_git_path(path: PathBuf) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn relative_date_text(today: NaiveDate, target: NaiveDate, short: bool) -> String {
    let days = (today - target).num_days();
    let abs_days = days.abs();

    if abs_days == 0 {
        return "today".to_string();
    }

    let unit_text = coarse_unit(abs_days, short);
    if days > 0 {
        format!("{unit_text} ago")
    } else {
        format!("in {unit_text}")
    }
}

fn coarse_unit(abs_days: i64, short: bool) -> String {
    let (value, unit) = if abs_days < 14 {
        (abs_days, "day")
    } else if abs_days < 60 {
        (abs_days / 7, "week")
    } else if abs_days < 365 {
        (abs_days / 30, "month")
    } else {
        (abs_days / 365, "year")
    };

    if short {
        short_unit(value, unit)
    } else {
        plural(value, unit)
    }
}

fn short_unit(value: i64, unit: &str) -> String {
    let suffix = match unit {
        "day" => "d",
        "week" => "w",
        "month" => "mo",
        "year" => "y",
        _ => unit,
    };
    format!("{value}{suffix}")
}

fn plural(value: i64, unit: &str) -> String {
    if value == 1 {
        format!("1 {unit}")
    } else {
        format!("{value} {unit}s")
    }
}

fn warn(chapter_name: &str, message: &str) {
    eprintln!("warning: chapter '{chapter_name}': {message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_last_updated_tokens() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let rendered = render_content(
            "Last updated {{last-updated}} and {{ last-updated }}.",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            today,
            false,
            ScriptStyle::Normal,
            true,
        );

        assert_eq!(rendered, "Last updated today and today.");
    }

    #[test]
    fn renders_subscript_from_config() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let rendered = render_content(
            "Updated {{last-updated}}.",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            today,
            false,
            ScriptStyle::Subscript,
            true,
        );

        assert_eq!(rendered, "Updated \\\\( _{\\\\text{today}} \\\\).");
    }

    #[test]
    fn renders_superscript_from_config() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let rendered = render_content(
            "Updated {{last-updated}}.",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            today,
            false,
            ScriptStyle::Superscript,
            true,
        );

        assert_eq!(rendered, "Updated \\\\( ^{\\\\text{today}} \\\\).");
    }

    #[test]
    fn per_token_style_overrides_config() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let rendered = render_content(
            "Default {{last-updated}}, sub {{last-updated: subscript}}, super {{last-updated: superscript}}.",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            today,
            false,
            ScriptStyle::Superscript,
            true,
        );

        assert_eq!(
            rendered,
            "Default \\\\( ^{\\\\text{today}} \\\\), sub \\\\( _{\\\\text{today}} \\\\), super \\\\( ^{\\\\text{today}} \\\\)."
        );
    }

    #[test]
    fn chapter_names_stay_plain_text() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let rendered = render_content(
            "Page {{last-updated: subscript}}",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            today,
            false,
            ScriptStyle::Subscript,
            false,
        );

        assert_eq!(rendered, "Page today");
    }

    #[test]
    fn renders_coarse_units() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();

        assert_eq!(
            relative_date_text(today, NaiveDate::from_ymd_opt(2026, 6, 6).unwrap(), false),
            "2 days ago"
        );
        assert_eq!(
            relative_date_text(today, NaiveDate::from_ymd_opt(2026, 4, 13).unwrap(), false),
            "8 weeks ago"
        );
        assert_eq!(
            relative_date_text(today, NaiveDate::from_ymd_opt(2024, 6, 8).unwrap(), false),
            "2 years ago"
        );
    }

    #[test]
    fn renders_short_coarse_units() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();

        assert_eq!(
            relative_date_text(today, NaiveDate::from_ymd_opt(2026, 6, 6).unwrap(), true),
            "2d ago"
        );
        assert_eq!(
            relative_date_text(today, NaiveDate::from_ymd_opt(2026, 4, 13).unwrap(), true),
            "8w ago"
        );
        assert_eq!(
            relative_date_text(today, NaiveDate::from_ymd_opt(2024, 6, 8).unwrap(), true),
            "2y ago"
        );
    }

    #[test]
    fn current_for_summary_title_uses_linked_page_git_date_not_summary_date() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }

        let repo = std::env::temp_dir().join(format!(
            "mdbook-last-updated-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join("src")).unwrap();

        run_git(&repo, &["init", "-q"]).unwrap();
        run_git(&repo, &["config", "user.email", "test@example.com"]).unwrap();
        run_git(&repo, &["config", "user.name", "Test User"]).unwrap();

        std::fs::write(repo.join("src/page.md"), "# Page\n").unwrap();
        run_git(&repo, &["add", "src/page.md"]).unwrap();
        run_git_with_date(&repo, &["commit", "-q", "-m", "page"], "2026-05-01T12:00:00Z").unwrap();

        std::fs::write(
            repo.join("src/SUMMARY.md"),
            "# Summary\n\n- [Page {{last-updated}}](./page.md)\n",
        )
        .unwrap();
        run_git(&repo, &["add", "src/SUMMARY.md"]).unwrap();
        run_git_with_date(&repo, &["commit", "-q", "-m", "summary"], "2026-06-08T12:00:00Z").unwrap();

        let date = page_git_date(&repo, Path::new("src"), Some(Path::new("page.md"))).unwrap();
        assert_eq!(date, NaiveDate::from_ymd_opt(2026, 5, 1).unwrap());

        let _ = std::fs::remove_dir_all(&repo);
    }

    fn run_git(repo: &Path, args: &[&str]) -> std::io::Result<()> {
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .status()?;
        assert!(status.success(), "git command failed: {args:?}");
        Ok(())
    }

    fn run_git_with_date(repo: &Path, args: &[&str], date: &str) -> std::io::Result<()> {
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .status()?;
        assert!(status.success(), "git command failed: {args:?}");
        Ok(())
    }
}
