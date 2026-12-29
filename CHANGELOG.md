# Changelog

All notable changes to this project are documented in this file. The format is based on [Keep a Changelog](https://keepachangelog.com/) and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.6.1] - 2026-12-29

### Fixed

- Releases should include the Windows binary again. It was missing from 0.4.1, 0.5.0 and 0.6.0 because the Windows build failed.

### Security

- Updated `serde_json` and `url` to versions that fix RustSec advisories RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659 and RUSTSEC-2026-0592, and replaced yanked versions of `serde`, `serde_core`, `serde_derive` and `pin-project-lite`.

## [0.6.0] - 2026-12-29

### Added

- `render --toc` adds a table of contents sidebar to `html` output and highlights the section being read while scrolling. On narrow screens it is shown above the text, and it is left out when printing. A small inline script does the highlighting, so pages without `--toc` stay free of scripts. It cannot be combined with `--fragment`.

## [0.5.0] - 2026-12-29

### Added

- `render --diff` marks what changed since the last commit in `html`, `ansi` and `pdf` output, down to single words, with deleted content struck out in place. `--compare` picks another git revision, or a range such as `v1.0..v2.0`. It needs the `git` command, and the colors are set by `colors.diff.inserted` and `colors.diff.deleted` in the theme.
- `render --serve` shows a live HTML preview from a local web server on 127.0.0.1, and the page reloads itself after every change. Relative images and links work, and no temp file is written.
- `render --open --watch` keeps running after opening the result and renders it again whenever an input file changes. The app isn't opened again, so reload the file there if it doesn't do so itself.

### Fixed

- PDF output no longer drops a semicolon that directly follows inline code or other inline markup rendered as a Typst call.

## [0.4.1] - 2026-12-11

### Fixed

- PDF output no longer fails to compile when inline code is directly followed by an opening parenthesis, such as `code`(a.b). The parenthesis is now escaped so Typst doesn't read it as extra call arguments.

## [0.4.0] - 2026-12-04

### Added

- `mrq tasks stats` counts tasks per status (open, done and custom markers such as `[-]` and `[?]`) per file and in total, as text or JSON. `--toc` breaks the counts down by heading section (with `--depth`), `--case-sensitive` keeps `[x]` and `[X]` apart, and `--check` exits 1 while open tasks remain.
- `mrq config init` writes a commented reference config with every setting at its default. It writes to `.mrq.yaml` in the current directory (`--project`, the default), to the user config (`--user`), or to the global `--config` path. It won't overwrite an existing file unless you pass `--force`.

### Changed

- `mrq tasks stats` output is colored by status: open is yellow, done is green, and other markers are cyan. The `--toc` header is bold. Lines that sum other lines are dimmed, and counts that aren't sums use brighter colors. Color follows `--color` and `NO_COLOR`, and JSON is never colored.
- `mrq stats` now classifies tasks the same way as `mrq tasks stats`.

## [0.3.0] - 2026-11-14

### Added

- `--open` flag for `render` opens the result in the default app. Without `--out` or `--out-dir`, it renders to a temp file named after the inputs, with links rebased to work from there. `$MRQ_OPENER` overrides the platform opener (open, start, xdg-open).
- `render` now reports `INPUT -> OUTPUT` on stderr for each file written, including `--out`, `--out-dir` and the `--open` temp file. Stdin shows as `<stdin>`. Nothing is printed when rendering to stdout or with `--quiet`.

## [0.2.1] - 2026-11-12

### Fixed

- Emoji in PDF output now render correctly instead of as missing-glyph boxes, by bundling the Noto Color Emoji font (SIL OFL 1.1) as a fallback font.

## [0.2.0] - 2026-11-11

### Added

- Release binaries are now built with every optional feature (`pdf` and `mermaid`) enabled.

### Changed

- Homebrew formula renamed to `marquee`; install with `brew install mtrense/tap/marquee` (installs the `mrq` binary).

### Fixed

- `mrq fmt` is now idempotent for raw HTML (e.g. `</div>`) on paragraph continuation lines; such HTML is indented four columns in all wrap modes so it no longer re-parses as an HTML block.
- Release tooling (xtask) no longer fails clippy on Windows, and script output no longer surfaces as spurious GitHub annotations.
