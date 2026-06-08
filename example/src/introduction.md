# Introduction

This page demonstrates the {{last-updated}} placeholder.

Last updated: **{{last-updated:superscript}}**

The spaced form works too: {{ last-updated:subscript}}

With `subscript = true` in `book.toml`, the default renders as subscript via MathJax.

Override per token: superscript {{last-updated: superscript}}, subscript {{last-updated: subscript}}.

## How it works

The preprocessor looks up the latest git commit date for this markdown file and renders a coarse relative date at build time.
