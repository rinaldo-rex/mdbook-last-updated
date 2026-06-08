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

/// Client-side script that turns `<span class="last-updated" data-date="...">` elements
/// into relative dates using the viewer's local clock. Works in page content and the sidebar.
const INLINE_SCRIPT: &str = r#"<script>
(function() {
  if (window.__mdbookLastUpdatedInit) return;
  window.__mdbookLastUpdatedInit = true;

  function plural(value, unit) {
    return value === 1 ? '1 ' + unit : value + ' ' + unit + 's';
  }

  function shortUnit(value, unit) {
    var suffixes = {day: 'd', week: 'w', month: 'mo', year: 'y'};
    return value + (suffixes[unit] || unit);
  }

  function coarseUnit(absDays, short) {
    var value, unit;
    if (absDays < 14) { value = absDays; unit = 'day'; }
    else if (absDays < 60) { value = Math.floor(absDays / 7); unit = 'week'; }
    else if (absDays < 365) { value = Math.floor(absDays / 30); unit = 'month'; }
    else { value = Math.floor(absDays / 365); unit = 'year'; }
    return short ? shortUnit(value, unit) : plural(value, unit);
  }

  function relativeText(targetDate, short) {
    var now = new Date();
    var today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
    var target = new Date(targetDate + 'T00:00:00');
    var diff = Math.round((today - target) / 86400000);
    var abs = Math.abs(diff);
    if (abs === 0) return 'today';
    var unitText = coarseUnit(abs, short === 'true');
    if (diff > 0) return unitText + ' ago';
    if (diff < 0) return 'in ' + unitText;
    return 'today';
  }

  function applyStyle(el, text, style) {
    el.textContent = '';
    if (style === 'subscript') {
      var sub = document.createElement('sub');
      sub.textContent = text;
      el.appendChild(sub);
    } else if (style === 'superscript') {
      var sup = document.createElement('sup');
      sup.textContent = text;
      el.appendChild(sup);
    } else {
      el.textContent = text;
    }
  }

  var MARKER_RE = /\u27e6lu:([^:\u27e6]+):([^:\u27e6]+):([^\u27e7]+)\u27e7/g;

  function upgradeMarkers(root) {
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    var textNodes = [];
    while (walker.nextNode()) textNodes.push(walker.currentNode);

    textNodes.forEach(function(node) {
      var text = node.textContent;
      if (text.indexOf('\u27e6lu:') === -1) return;

      var frag = document.createDocumentFragment();
      var last = 0;
      var match;
      MARKER_RE.lastIndex = 0;
      while ((match = MARKER_RE.exec(text)) !== null) {
        if (match.index > last) {
          frag.appendChild(document.createTextNode(text.slice(last, match.index)));
        }
        var span = document.createElement('span');
        span.className = 'last-updated';
        span.setAttribute('data-date', match[1]);
        span.setAttribute('data-short', match[2]);
        span.setAttribute('data-style', match[3]);
        span.textContent = match[1];
        frag.appendChild(span);
        last = match.index + match[0].length;
      }
      if (last < text.length) {
        frag.appendChild(document.createTextNode(text.slice(last)));
      }
      node.parentNode.replaceChild(frag, node);
    });
  }

  function replaceMarkersInString(text) {
    return text.replace(MARKER_RE, function(_, date, short, style) {
      return relativeText(date, short);
    });
  }

  function refresh() {
    upgradeMarkers(document.body);
    if (document.title.indexOf('\u27e6lu:') !== -1) {
      document.title = replaceMarkersInString(document.title);
    }
    document.querySelectorAll('.last-updated').forEach(function(el) {
      var dateStr = el.getAttribute('data-date');
      if (!dateStr) return;
      var text = relativeText(dateStr, el.getAttribute('data-short'));
      applyStyle(el, text, el.getAttribute('data-style') || 'normal');
    });
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', refresh);
  } else {
    refresh();
  }
})();
</script>"#;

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
        let fallback_date = Utc::now().date_naive();
        let book_src = ctx.config.book.src.clone();
        let short = ctx
            .config
            .get::<bool>("preprocessor.last-updated.short")?
            .unwrap_or(false);
        let default_style = script_style_from_config(ctx)?;
        let mut book_had_tokens = false;

        book.for_each_mut(|item| {
            if let BookItem::Chapter(chapter) = item {
                let chapter_path = chapter
                    .source_path
                    .clone()
                    .or_else(|| chapter.path.clone());
                let chapter_name = chapter.name.clone();

                let (content, content_had_tokens) = render_content(
                    &chapter.content,
                    chapter_name.as_str(),
                    chapter_path.as_deref(),
                    &ctx.root,
                    &book_src,
                    fallback_date,
                    short,
                    default_style,
                    RenderTarget::Content,
                );
                chapter.content = content;

                let (name, name_had_tokens) = render_content(
                    &chapter.name,
                    chapter_name.as_str(),
                    chapter_path.as_deref(),
                    &ctx.root,
                    &book_src,
                    fallback_date,
                    short,
                    default_style,
                    RenderTarget::ChapterName,
                );
                chapter.name = name;

                if content_had_tokens || name_had_tokens {
                    book_had_tokens = true;
                }
            }
        });

        if book_had_tokens {
            append_client_script(&mut book);
        }

        Ok(book)
    }

    fn supports_renderer(&self, _renderer: &str) -> Result<bool> {
        Ok(true)
    }
}

fn append_client_script(book: &mut Book) {
    book.for_each_mut(|item| {
        if let BookItem::Chapter(chapter) = item {
            if chapter.content.contains("window.__mdbookLastUpdatedInit") {
                return;
            }
            chapter.content.push_str("\n\n");
            chapter.content.push_str(INLINE_SCRIPT);
        }
    });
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

fn script_style_attr(style: ScriptStyle) -> &'static str {
    match style {
        ScriptStyle::Normal => "normal",
        ScriptStyle::Subscript => "subscript",
        ScriptStyle::Superscript => "superscript",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderTarget {
    Content,
    ChapterName,
}

fn format_span(date: NaiveDate, short: bool, style: ScriptStyle) -> String {
    let iso = date.format("%Y-%m-%d").to_string();
    format!(
        r#"<span class="last-updated" data-date="{iso}" data-short="{short}" data-style="{}">{iso}</span>"#,
        script_style_attr(style)
    )
}

/// Plain-text marker for SUMMARY chapter titles. mdBook HTML-escapes tags in the sidebar,
/// so titles use this marker and the client script upgrades it to a span at runtime.
fn format_marker(date: NaiveDate, short: bool, style: ScriptStyle) -> String {
    format!(
        "\u{27e6}lu:{}:{}:{}\u{27e7}",
        date.format("%Y-%m-%d"),
        short,
        script_style_attr(style)
    )
}

fn format_token(date: NaiveDate, short: bool, style: ScriptStyle, target: RenderTarget) -> String {
    match target {
        RenderTarget::Content => format_span(date, short, style),
        RenderTarget::ChapterName => format_marker(date, short, style),
    }
}

fn render_content(
    content: &str,
    chapter_name: &str,
    chapter_path: Option<&Path>,
    book_root: &Path,
    book_src: &Path,
    fallback_date: NaiveDate,
    short: bool,
    default_style: ScriptStyle,
    target: RenderTarget,
) -> (String, bool) {
    let mut replaced = false;

    let output = token_regex()
        .replace_all(content, |captures: &Captures<'_>| {
            let style = match captures.get(1).map(|m| m.as_str()) {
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
            };

            let target_date =
                page_git_date(book_root, book_src, chapter_path).unwrap_or_else(|| {
                    warn(
                        chapter_name,
                        "could not read git commit date for this page; using build date",
                    );
                    fallback_date
                });

            replaced = true;
            format_token(target_date, short, style, target)
        })
        .into_owned();

    (output, replaced)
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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
    fn renders_last_updated_tokens_as_client_spans() {
        let fallback = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let (rendered, replaced) = render_content(
            "Last updated {{last-updated}} and {{ last-updated }}.",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            fallback,
            false,
            ScriptStyle::Normal,
            RenderTarget::Content,
        );

        assert!(replaced);
        assert_eq!(
            rendered,
            format!(
                "Last updated {} and {}.",
                format_span(fallback, false, ScriptStyle::Normal),
                format_span(fallback, false, ScriptStyle::Normal),
            )
        );
    }

    #[test]
    fn renders_subscript_span_from_config() {
        let fallback = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let (rendered, replaced) = render_content(
            "Updated {{last-updated}}.",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            fallback,
            false,
            ScriptStyle::Subscript,
            RenderTarget::Content,
        );

        assert!(replaced);
        assert_eq!(
            rendered,
            format!("Updated {}.", format_span(fallback, false, ScriptStyle::Subscript))
        );
    }

    #[test]
    fn per_token_style_overrides_config() {
        let fallback = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let (rendered, replaced) = render_content(
            "Default {{last-updated}}, sub {{last-updated: subscript}}, super {{last-updated: superscript}}.",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            fallback,
            false,
            ScriptStyle::Superscript,
            RenderTarget::Content,
        );

        assert!(replaced);
        assert_eq!(
            rendered,
            format!(
                "Default {}, sub {}, super {}.",
                format_span(fallback, false, ScriptStyle::Superscript),
                format_span(fallback, false, ScriptStyle::Subscript),
                format_span(fallback, false, ScriptStyle::Superscript),
            )
        );
    }

    #[test]
    fn chapter_names_use_markers_for_sidebar() {
        let fallback = NaiveDate::from_ymd_opt(2026, 6, 8).unwrap();
        let (rendered, replaced) = render_content(
            "Introduction {{last-updated: subscript}}",
            "Test",
            None,
            Path::new("."),
            Path::new("src"),
            fallback,
            false,
            ScriptStyle::Normal,
            RenderTarget::ChapterName,
        );

        assert!(replaced);
        assert_eq!(
            rendered,
            format!(
                "Introduction {}",
                format_marker(fallback, false, ScriptStyle::Subscript)
            )
        );
    }

    #[test]
    fn chapter_names_use_linked_page_git_date_spans() {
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

        let page_date = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        let (rendered, replaced) = render_content(
            "Page {{last-updated}}",
            "Test",
            Some(Path::new("page.md")),
            &repo,
            Path::new("src"),
            NaiveDate::from_ymd_opt(2026, 6, 8).unwrap(),
            false,
            ScriptStyle::Normal,
            RenderTarget::ChapterName,
        );

        assert!(replaced);
        assert_eq!(
            rendered,
            format!("Page {}", format_marker(page_date, false, ScriptStyle::Normal))
        );

        let _ = std::fs::remove_dir_all(&repo);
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
