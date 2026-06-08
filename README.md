# mdbook-last-updated

An mdBook preprocessor that replaces `{{last-updated}}` with a human-readable relative date such as `2 days ago`, `10 weeks ago`, or `2 years ago`.

Relative text is computed in the **browser** when each page loads, using the viewer's local date. Build time only embeds each page's latest git commit date.

## Placeholder

```md
Last updated: {{last-updated}}
```

Whitespace inside the braces is allowed: `{{ last-updated }}`.

Works in chapter content and in `SUMMARY.md` link titles:

```md
- [Introduction {{last-updated}}](./introduction.md)
```

For `SUMMARY.md` entries, the date comes from the **linked page's** git history, not from `SUMMARY.md` itself.

If git metadata is unavailable, the preprocessor falls back to the build date and emits a warning.

## Configuration

Add the preprocessor to `book.toml`:

```toml
[preprocessor.last-updated]
command = "mdbook-last-updated"
# Optional: render `2w ago` instead of `2 weeks ago`.
# short = true
# Optional: render dates as subscript or superscript.
# subscript = true
# superscript = true
```

Per-token overrides take precedence over `book.toml`:

```md
Default: {{last-updated}}
Subscript: {{last-updated: subscript}}
Superscript: {{last-updated: superscript}}
```

For local development in this repository:

```toml
[preprocessor.last-updated]
command = "cargo run --quiet --manifest-path ../Cargo.toml --"
```

Install the binary:

```sh
cargo install --path .
```

## Example book

See the [`example/`](example/) directory for a minimal demo. From that directory:

```sh
mdbook build
mdbook serve
```

## How it works

1. At build time, the preprocessor looks up the latest git commit date for the current page (or linked page in `SUMMARY.md`).
2. It embeds that date in the output as a `<span class="last-updated" data-date="...">` in markdown content, or as a plain-text marker in chapter titles (mdBook escapes HTML in the sidebar).
3. A small script injected into each chapter upgrades markers and rewrites every `.last-updated` element using the viewer's current date.

## Git lookup

For each chapter, the preprocessor runs:

```sh
git -C <book-root> log -1 --format=%cI -- <book-src>/<page-path>
```

The commit timestamp is converted to a UTC date. The relative phrase is calculated client-side.

## Compatibility

Targets mdBook `0.5.x` via the `mdbook-preprocessor` crate.
