# mdbook-last-updated

An mdBook preprocessor that replaces `{{last-updated}}` with a human-readable relative date such as `2 days ago`, `10 weeks ago`, or `2 years ago`.

## Placeholder

```md
Last updated: {{last-updated}}
```

Whitespace inside the braces is allowed: `{{ last-updated }}`.

The date comes from the latest git commit that touched the current page. If git metadata is unavailable, the preprocessor falls back to the build date and emits a warning.

## Configuration

Add the preprocessor to `book.toml`:

```toml
[preprocessor.last-updated]
command = "mdbook-last-updated"
# Optional: render `2w ago` instead of `2 weeks ago`.
# short = true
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

## Git lookup

For each chapter, the preprocessor runs:

```sh
git -C <book-root> log -1 --format=%cI -- <book-src>/<page-path>
```

The commit timestamp is converted to a UTC date before the relative text is calculated.

## Compatibility

Targets mdBook `0.5.x` via the `mdbook-preprocessor` crate.
