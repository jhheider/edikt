# edikt roadmap

Backlog and direction. The design contract (invariants, CLI, architecture) lives
in [`docs/design/contract.md`](./docs/design/contract.md); this file is the
sequencing.

## Status

- ✅ **M0** - CST-fidelity spike (rowan+logos lossless edit proven).
- ✅ **M1** - query mode on JSONC end-to-end: workspace + CI, `edikt-core`
  (Value, Feature, expression language, evaluator), `edikt-syntax` + `edikt-jsonc`
  (lossless CST, `Document` seam), and the `edikt` CLI.
- ✅ **M2 - Mutation.** `set` (`=`, `|=`), `del()`, `+=`/append - all
  format-preserving via the rowan splice, plus `-i` and a format-agnostic CLI.
- ✅ **M4 - INI.** Line-oriented lossless CST, `.section.key` paths, inline
  comments, set/del, `FEATURES = [Comments, Sections]`.
- ✅ **M5 - `.env` / `.properties`.** Flat, string-valued, line-level editing,
  interpret-nothing; `.env` dotfile detection; `FEATURES = [Comments]`.
- ✅ **M6 - Conversion (`-T`).** Parse -> value -> emit target (JSON pretty, INI,
  env); Feature-driven warnings (comments dropped, nesting/arrays flattened),
  `--strict` promotes to error; `-e` converts a subtree.

## Milestones (upcoming, in order)

Release infra is intentionally **last**: build the capability, then ship it.

- ✅ **Small fixes.** New-key creation for INI (section-aware),
  `-i.bak` backups, iterate-in-assignment (`.a[] = x`).
- ✅ **`-i.bak` backups and iterate-in-assignment.** `-i.SUFFIX` writes the
  pre-edit bytes to `FILE.SUFFIX` (sed/perl style; bare `-i` still backs
  nothing up); `--in-place=SUFFIX` too, and `-i` never swallows the expression
  that follows it. `.a[] = x`, `.a[] |= f`, and `.a[] += x` now map `f` over
  array elements / object values format-preservingly (one node changed per
  element, comments and layout around them untouched) across JSONC/JSON5, TOML,
  and YAML, via a shared `expand_iter_paths` in `edikt-core`; nested iterates
  (`.a[].b |= f`) work; creating elements through `[]` still errors. INI/`.env`
  and KDL keep their clean errors (no arrays there).
- ✅ **`del(.[])` fan-out delete.** `del(.a[])` now deletes **every** iterated
  element/member, jq-correct and format-preserving, across the structural
  formats: JSONC/JSON5 (`{"a":[1,2]}` -> `{"a":[]}`, one clean line splice per
  element, comments between elements untouched), TOML (`xs = [1, 2, 3]` ->
  `xs = []`; `[[bin]]` array-of-tables all removed), YAML (a block sequence or
  mapping rewritten to its inline empty form `a: []`/`o: {}` - jq's `[]`/`{}`,
  not a dangling `a:`-null; the trailing-newline shape survives), and KDL
  (`.n[]` removes every repeated occurrence; `del(.layout[])` empties a single
  node to `layout {}`, the object-iterate analogue of jq). Nested fan-outs
  (`del(.a[].b)`) compose the per-item deletes back-to-front via a shared
  `expand_delete_paths` in `edikt-core` (the `expand_iter_paths` expansion,
  reversed so indices stay valid as the collection shrinks). A missing target or
  empty collection stays a no-op; an empty root (`del(.[])` -> `[]`) is
  reachable too. Along the way: fixed a pre-existing KDL bug where
  `del(.node[i])` on a single occurrence silently no-oped for any `i > 0` (the
  index was resolved against the occurrence count, not the argument count) -
  single-occurrence indexes now correctly address arguments, and a repeated
  name's `del(.name[])` is decided by the actual DOM node count (a repeated
  single-arg node projects identically to a single multi-arg node in the value
  model, so the value shape alone can't tell them apart).
- ✅ **JSON5 non-finite numbers, complete.** `Infinity`/`-Infinity`/`NaN` are now
  *literals* in the expression language (`.a = Infinity` parses), and assigning
  one is dialect-gated on the document: a JSON5-sourced file (any JSON5-only
  spelling - unquoted keys, single quotes, hex/`+`/leading-or-trailing-dot
  numbers, a non-finite literal already present, line continuations) writes the
  literal; a strict-JSON or comment-only-JSONC file **errors** rather than
  silently writing `null`. The comment/conversion path was already carried;
  this closes the mutation path (copying a non-finite key, or assigning from a
  literal). TOML (`inf`), YAML (`.inf`), and KDL write their own native
  spellings, round-trippable.
- ✅ **M8 - YAML & TOML** (newly in scope). ✅ **TOML**: full lossless edit via
  `toml_edit` (query + edit + convert), including a path that walks *through* an
  array index (`.bin[0].name = "z"` edits one `[[bin]]` block in place; an index
  was once usable only as a path's final step). ✅ **YAML**: **lossless in-place edit** +
  query + convert, **pure Rust** via `libyaml-safer` (safe port of the reference
  parser, zero transitive deps). One parse pass -> a span tree that is both the
  data model and the byte-splice edit map; set/`|=`/`+=`/`del`/new-key all
  preserve comments and layout, and a new mapping or sequence is written in
  the file's own layout (#83); merge keys (`<<`) resolve in queries. Replaced
  the serde floor; the greenfield-CST / `yqlib-sys` paths are moot.
- ✅ **Output follows the format.** A structural query result is returned in the
  document's format: a **pure-path** result (`.services`) as the original
  **source slice** (exact bytes, comments, layout; YAML blocks dedented; TOML
  tables with their sub-table headers re-rooted, #101); a
  **synthesized** result (`keys`, `.a + .b`) emitted via the output format's
  emitter. Output format = `-T`/`--json`/`--jsonc`/`--ini`/`--toml`/`--yaml` ->
  script `toFormat:` directive -> input format preserved. An unrepresentable
  result errors naming capable formats (from `Feature` sets). `json` vs `jsonc`
  are now distinct formats (JSON lacks Comments). `-o FILE` writes to a file,
  inferring the output format from its extension (`-T` wins; mutations treat it
  as a sink; nothing is written on a query miss).
- ✅ **Comment-preserving conversion.** Comments carry across `-T` via a **uniform
  comment model**: `Commented` in `edikt-core` (a `Value` enriched with per-node
  head / inline / foot comments), `Document::to_commented` extraction in all six
  formats, and per-format commented emitters that place each kind natively
  (`//`, `;`, `#`), remap a kind the grammar can't hold (env inline -> own line,
  warned), or drop for a `Comments`-less target (JSON, warned): the same
  Feature-subtraction path as other degradations. N-in + N-out against one
  model, not N×N per pair. Comments ride pure-path selections (aligned 1:1 with
  the evaluator); synthesized results have none, and converting a commented
  source through one still warns. YAML emits by splicing comments into the
  libyaml output at span-tree positions, so comment-free output stays
  byte-identical.
- ✅ **Language polish.** The regex family - `test`, `match` (jq match objects,
  codepoint offsets, `g` streams every match), `capture` (named groups), `sub`/
  `gsub` (`$name` capture references, sed-flavored, since the language has no
  string interpolation), plus `split` (literal 1-arg, regex 2-arg, jq's shape),
  `join`, `startswith`, `endswith`. Flags `g i x s m`; a bad regex or flag is a
  clean exit-2 error; a no-match `match`/`capture` is an empty stream (a miss).
  Driven by the `regex` crate. The registry still grows deliberately, never
  speculatively.
- ✅ **v0.2.0 - comments as first-class content** (query + edit + the bulk
  `comments` stream all **done**; see
  [`docs/design/comments-as-first-class.md`](./docs/design/comments-as-first-class.md)).
  Comments are **addressable and editable**, not just preserved/carried:
  query them (`.foo.#` -> head comment, `.foo.#.inline`, a document-wide
  `comments` stream), attach/edit/delete them format-preservingly
  (`.foo.# = "TODO"`, `.foo.# |= gsub(...)`), and search a comment back to the
  key it annotates. `#` is the terse 90% surface (collision-free; head by
  default). Reuses the `Commented` model; the real cost is (a) teaching the
  evaluator to see comments (it runs over the comment-free `Value` today,
  (b) per-format comment *write-back* via new `Document` methods (none exists
  yet; `to_commented` is read-only), reusing each format's own substrate, **not**
  a unified CST (YAML stays a span-tree byte-splice, no `yaml_edit` layer), and
  (c) key-carrying iteration for comment->path. Comment *kinds are the feature*: a
  format declares `COMMENT_KINDS: &[CommentKind]` (empty = none), subsuming the
  boolean, so `.env` inline and JSON comments error/remap through the same
  derived check conversion already uses. Multi-line comments are **wrapped
  strings** (not line arrays), wrapped to the file's own envelope -
  `clamp(longest source line, 80, 100)`, so a comment tracks the document's
  width without going tiny on a flat `.env` or huge on a wide file. A comment
  that a compact JSON object or a YAML flow list can't hold **errors cleanly**
  ("needs layout expansion") rather than reflowing untouched bytes: the
  auto-expand path was reconsidered and deferred. Sequenced query -> mutate ->
  bulk. An identity shift: "edit values, preserve comments" -> "edit the
  document, comments included."
- ⏸️ **Per-format feature flags - deferred.** The whole binary is ~1.5 MB
  stripped for all seven formats; the per-format delta doesn't justify a Cargo
  feature matrix + CI combinatorics. Revisit reactively (e.g. an `edikt-lite`
  build) if a concrete consumer needs a thinner binary.
- ✅ **Release infra.** Coverage job (cargo-llvm-cov -> Coveralls) on the test
  workflow; `release.yml` on a published GitHub Release: five-target binary
  matrix (linux x86_64/aarch64, macos x86_64/aarch64, windows x86_64) with the
  man page + bash/zsh/fish completions inside each unix archive, then
  `katyo/publish-crates` in dependency order, then a `bump-formula` job that
  refreshes the binary Homebrew formula on jhheider/homebrew-tap
  (`.github/scripts/bump-tap-formula.py` retags each per-platform URL and
  recomputes its sha). The binary is its own doc generator (hidden `--manpage` /
  `--completions SHELL` flags, for packagers); `--help` closes with examples.

  **✅ Shipped: v0.2.0**, dual-licensed MIT OR Apache-2.0, installable three ways:
  - **crates.io** - all nine crates published; `cargo install edikt`.
  - **Homebrew** - `brew install jhheider/tap/edikt`; a prebuilt binary formula,
    auto-refreshed on every release by the `bump-formula` job above.
  - **pkgx** - `pkgx install edikt` (`crates.io/edikt` in the pantry).

  Future releases are hands-off: `gh release create vX.Y.Z --generate-notes`
  cascades to binaries, crates, and the refreshed formula.

## Format coverage

edikt's niche is *lossless editing of key-value / config formats*. This tracks
every popular one. **In scope** = a format edikt can edit losslessly, and where
that lossless edit is its reason to exist. **Served** = already has a good
lossless editor; we don't rebuild it (we may still *read* it for conversion).
**Candidate** = plausible future addition, not yet committed.

| format | status | notes |
|---|---|---|
| JSONC / JSON5 | ✅ in scope (done) | the headline - `settings.json`, `tsconfig.json`, `devcontainer.json` |
| JSON | ✅ in scope (done) | read as a JSONC subset |
| INI | ✅ in scope (done) | `[section]` + `key = value`/`key : value`, inline comments |
| `.env` | ✅ in scope (done) | flat, line-level only, interpret nothing |
| `.properties` (Java) | ✅ in scope (done) | `key=value` / `key:value`, plus LF/CRLF backslash line continuations (`Dialect::Properties`) |
| flat `key = value` (`zoo.cfg`, `sysctl.conf`, `.npmrc`) | ✅ in scope (done) | handled by the env module (`-t env`) |
| TOML | ✅ in scope (done) | full lossless edit via `toml_edit` (comments, tables, layout) |
| YAML | ✅ in scope (done) | lossless edit + query + convert, pure Rust via `libyaml-safer`; merge keys (`<<`) resolve in queries |
| KDL | ✅ in scope (done) | lossless via `kdl-rs` (the `toml_edit` of KDL); zellij/niri configs. Args/props/children -> `Value` per the convention in docs/design/contract.md (`"-"` args key, repeats -> arrays) |
| XML (`.csproj`, `pom.xml`, `web.config`) | 🟡 candidate - demand-gated | lossless XML editing is a genuinely unserved niche, but the biggest CST yet: no `toml_edit`-analog in Rust, and attributes-vs-children need a design doc + new `Feature` variants. Scope to *data-XML*; XML-plist rides as a dialect if this lands |
| HCL (Terraform) | ⛔ served | `hcledit` already edits HCL losslessly; `terraform fmt` canonicalizes layout anyway; HCL values are *expressions* the `Value` model can't honestly project |
| plist | ⛔ out of scope | hand-edited plists ≈ only Xcode's `project.pbxproj`, whose emitter is a moving target (the `.env` bottomless-bug-queue trap). Only ever a thin XML dialect, never standalone |
| CSV / TSV | ⛔ served | tabular, not path-shaped; ~no comments/layout to preserve - the moat doesn't apply. Miller / qsv own it |

### INI dialects (one dialect-aware module)

The INI module (M4) should cover the INI-shaped formats people actually edit;
they differ in small ways (comment char, subsections, duplicate keys, quoting).
Capture each quirk as a fixture under `fixtures/ini/` as it comes up:

- Git config (`.gitconfig`, `.git/config`) - `[section "subsection"]` (`fixtures/ini/gitconfig.ini`, tab-indented insert preserved)
- systemd units (`.service`, `.timer`, ...) - duplicate keys allowed (`fixtures/ini/systemd.service`)
- `.editorconfig`, `php.ini`, XDG desktop entries (`.desktop`) (`fixtures/ini/desktop.desktop`)
- `pip.conf` / `pacman.conf` / `.gitmodules` / WireGuard `wg0.conf` (`fixtures/ini/wg0.conf`)

## Testing philosophy (applies to every milestone)

- **Roundtrip anything in our test space.** Every fixture under `fixtures/<fmt>/`
  must parse -> serialize byte-identically. New edge cases become new fixtures.
- **Surgically touch any internal piece.** For each format, prove we can `set`/
  `del` any node and change *only* that node's bytes (one-line diffs).
- **Query coverage.** Prove the query surface handles the common jq/yq-style
  navigations users reach for.
- **Lossless-edit proof.** Prove we can edit a commented `tsconfig`/
  `settings.json` and change only the targeted bytes: comments, layout, and
  trailing commas untouched.
- **Property-based testing (`proptest`).** All seven format crates run
  `proptest` round-trip, no-panic, and surgical-edit invariants alongside the
  fixture corpus.
- **Library crates get first-class coverage**, fixture-driven and doctest-verified.

## Conventions

- Crates live in `crates/`; fixtures in `fixtures/<format>/`.
- Shared dependencies go through `[workspace.dependencies]`; **crate versions are
  per-crate** so they can publish independently.
- CI is warnings-as-errors (`check`/`clippy`), `fmt --check`, and a cross-OS test
  matrix. Every change lands via branch -> PR -> green CI -> merge (not squash).
- **Apply formatting before committing** (`cargo fmt --all`, not just
  `--check`), and never gate on a *piped* check: `cargo fmt --check | tail &&
  echo ok` reports the pipe's exit status (0), not fmt's, which once masked
  unformatted code into CI. (`let`-chains format fine on rustfmt 1.9; the earlier
  "avoid them" note was a misdiagnosis of that masked check.)
