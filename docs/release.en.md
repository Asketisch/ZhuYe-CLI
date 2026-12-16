# Release Process

<p align="center">  <a href="release.md">中文</a> · <b>English</b>  </p>

> The full pipeline from pre-release review through tagging, packaging, and
> installation. For the development and test environment see
> [development.md](development.en.md); changelog conventions are in
> section 2 below.

## 1. Pre-Release Review

Before a release, run one full review pass covering the **compile surface +
behavior surface + full-link gateway + coverage audit**:

```bash
make release-check
```

It runs, in order:

1. `./tests/run_all.sh` — the Rust compile surface (`cargo test` /
   `clippy -D warnings` / `fmt` / `doc`) + the capability coverage layer
   (behavior assertions against the real binary over a pty + the CLI argument
   matrix);
2. `./tests/run_all.sh e2e-gateway` — the real HTTP/SSE full-link gateway gate
   (local fake provider, 8 groups / 20 scenarios, zero tokens);
3. `tests/tools/coverage_audit.py --strict` — confirms that every declared
   slash command has a behavior-level test case.

If any of these fails, you **should not release**. Review and packaging are
two steps: `make release-check` first, then package.

To also cover cross-platform checks and the nightly items in one go, use the
local full sequential run `./scripts/verify_all.sh` (or `make verify-all`). In
fastest-to-slowest order it runs the static gates, the CI-equivalent host
compile surface, the real-binary functional suite + gateway gate, local
packaging + artifact review, the Docker Linux / Windows cross checks, the
offline nightly items (performance / soak / version differential), and finally
verifies the archive checksums and that the worktree was left untouched. The
first failing stage stops the run and prints a `--from <stage>` resume command;
logs go to `target/verify-all/`. It **does not trigger GitHub Actions and does
not push tags** — remote drills and tagging still follow the two-stage flow in
section 3 below. `./scripts/verify_all.sh --list` prints every stage plus the
deliberately excluded items; `--dry-run` only previews the commands,
`--ci-only` mirrors CI alone (skips repackaging and Nightly), and
`--no-docker` skips the container stages.

## 2. CHANGELOG Conventions (mechanically parsed — do not change the format)

`CHANGELOG.md` follows the Keep a Changelog framework with a Chinese body:

- Unreleased changes go under the `## [Unreleased]` section;
- version headers are fixed as `## [x.y.z] — YYYY-MM-DD` (em-dash separated);
- the empty-section placeholder is fixed as `(无)` ("none", in Chinese);
- at release time `create_tag.sh` **promotes** the `[Unreleased]` contents
  into a new version section — the script parses `CHANGELOG.md`
  **mechanically** against those markers; changing the header language,
  version-header format, or placeholder breaks the release flow outright.

## 3. Two-Stage Tagging (`./scripts/create_tag.sh`)

Keep daily development free of extra rebuilds; releases use a two-stage flow so the exact commit SHA verified in CI and release rehearsal is tagged in-place:

```bash
# Stage 1: local preflight + version bump + CHANGELOG promotion + push main + trigger release.yml rehearsal (no tag yet)
./scripts/create_tag.sh --prepare --dispatch
# Add --full for full release-check; add --dry-run to preview

# Check whether HEAD is green on both ci and release workflows
./scripts/create_tag.sh --status

# Stage 2: once ci and release are green on HEAD, tag & push in-place
./scripts/create_tag.sh --tag
```

- The `pre-push` hook installed via `./scripts/git_pre_push_tag_gate.sh --install` lets normal branch pushes pass immediately and only gates `v*` tag pushes;
- verifies that the pinned `zhuye-agent` submodule gitlink is merged into its tracked upstream branch and has passed upstream `CI` / `docs-gate`;
- if `Cargo.toml` is already at an untagged version whose `CHANGELOG.md` section is not promoted yet, pass `--prepare <cur> --dispatch` (or `--allow-current`) to promote it cleanly;
- for pure TUI tweaks unrelated to packaging/submodule, `--skip-release-drill` allows tagging directly once `ci` and upstream checks pass;
- the version bump and CHANGELOG promotion still happen in the same commit during `--prepare`;
- pushing a `v*` tag triggers the `.github/workflows/release.yml` release publish;
- **never push a real tag from a test environment**.

## 4. Packaging and Installation

`./scripts/build.sh` (cross-platform build):

- `--fast`: release-fast profile (no LTO, fast incremental builds);
- `--dist`: build + package current-platform artifacts (tar.gz / zip) into
  `dist/` (gitignored; verifies the submodule is initialized before
  packaging);
- `--target=<triple>`: cross-compilation; `--install`: install after
  building; `--dry-run`: preview.
- Artifact names look like `zhuye-cli-<version>-<triple>.tar.gz`.

`./scripts/install.sh` (global installation):

- Prefers an existing `target/release/zhuye-cli` (builds automatically if
  missing);
- defaults to `/usr/local/bin`; `--local` → `~/.local/bin`; `--install-dir`
  for a custom location.

## 5. Release Pipeline (release.yml)

The CI (`.github/workflows/release.yml`) only triggers on a `v*` tag and
builds distribution packages in parallel on macOS / Linux / Windows; the
submodule must be checked out recursively. Releases are built with
`build.sh --dist`, which only builds and packages — it does **not** run
tests, which is why the review must complete before the tag is created.
