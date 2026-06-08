# Introduction

This page demonstrates the `{{last-updated}}` placeholder.

Last updated: **{{last-updated}}**

The spaced form works too: {{ last-updated }}

Relative dates are computed in the browser from each page's git commit date, so they stay current after you open the book.

Override per token: superscript {{last-updated: superscript}}, subscript {{last-updated: subscript}}.

## How it works

At build time the preprocessor embeds the page's latest git commit date in a `<span>`. A small script updates every such span when the page loads, including titles in `SUMMARY.md`.
