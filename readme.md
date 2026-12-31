# `bake-license`

`bake-license` provides a Bake task for maintaining the license files and copyright headers of Rust projects released under the MIT License, with files ported from projects under other licenses.

## Motivation

Updating license text and copyright headers by hand is repetitive. This task uses the repository's Git history to keep them consistent with its authorship.

## Usage

Add `bake-license` to the private `bake/` task package:

```sh
cargo bake --regenerate
cargo add --manifest-path bake/Cargo.toml bake-license
cargo bake --regenerate
```

Run the updater:

```sh
cargo bake license:update
```

The task updates `license.md`, the license file of each origin of files under another license, and tracked Rust source headers, honoring `.mailmap` and `.git-blame-ignore-revs`. A commit counts for its author and for each co-author that its `Co-authored-by` trailers name, as GitHub writes them, `Name <email>`, mapped through `.mailmap` too, in the year of its author date in UTC, so that it counts the same wherever it was made. Reading the trailers needs Git 2.22 or later. It skips authors and co-authors that are not people: those with empty names, bot accounts whose names end in `[bot]`, and AI coding agents, by their emails as `.mailmap` gives them: GitHub App addresses, `ID+NAME[bot]@users.noreply.github.com`, which agents such as Devin and Jules write, and the addresses that Claude Code, Cursor, GitHub Copilot, OpenAI Codex, Aider and Warp write, which `src/identity.rs` lists with their sources. Gemini CLI writes no trailer, and the GitHub user address that some projects credit it with is not known to be Google's, so it is credited. An AI model is not a copyright holder, so a copyright line naming one would credit no one. Names are not matched, since a person may be named Claude, nor are people's GitHub addresses, `ID+USERNAME@users.noreply.github.com`. A repository that wants to credit an agent anyway maps its email to another in `.mailmap`, as `Claude <claude@example.com> <noreply@anthropic.com>` does. Existing Rust documentation comments are retained. The header goes at the top of each file, after any byte order mark and shebang line and before inner attributes such as `#![doc = ...]` and `//!` documentation, where `rustfmt` leaves it unchanged. Commit new files before running the task if they should receive copyright headers. Every tracked Rust file receives a header, including test fixtures such as trybuild compile-fail cases under `tests/ui/`; regenerate their compiler-output snapshots, for trybuild with `TRYBUILD=overwrite cargo test`, after a header changes their line numbers.

Check that nothing needs updating, without writing any file:

```sh
cargo bake license:check
```

The check fails when `license:update` would change `license.md`, an origin's license file, the README, or any Rust source header, naming each file and the command that fixes it, and when a package's `license` does not match its files' licenses. Run it in pull request CI, so a missing or stale header is fixed in the pull request that introduces it rather than by a later release. Copyright lines come from the Git history, so the check refuses a shallow clone; in GitHub Actions, check out the commits under review with `fetch-depth: 0`. The shared [Testing guide](https://github.com/base-rs/bake-test/blob/main/context/testing.md) gives the standard workflow job.

In a GitHub Actions run for a pull request, which sets `GITHUB_BASE_REF`, the check of a repository in the run's workspace, as its checkout is, takes the pull request as the squash merge onto its base branch, `origin/$GITHUB_BASE_REF`, that merging it makes: its commits that the base branch does not have, leaving out the base branch's commits even when they have been merged in, count as one commit, made now, by every one of their authors and co-authors, as GitHub credits them, that changes the files that differ between the merge base and the pull request, and those that `license:update` changes. The headers it passes with are then those that the base branch's history gives once the pull request is merged, so the merge queue's check of the squash commit passes too, as does the next update on the base branch. To write them, give the branch with `--squash-onto`:

```sh
cargo bake license:update --squash-onto origin/main
```

`license:check --squash-onto origin/main` checks them, anywhere. The check needs the base branch, which a checkout with `fetch-depth: 0` fetches, and fails, naming it, without it. A run for a merge group or a push checks the commits as they are, since the squash commit is one of them. A repository that merges pull requests with merge commits or by rebasing, which keep their commits, checks them as they are with `license:check --keep-commits`, as must a pull request that imports an origin's Git history, which a squash merge would leave out, and which the check refuses to squash.

A pull request checked in one year and merged in the next, or one that changes a file that the base branch has changed since the merge base, can still leave headers that the base branch's history does not give. The merge queue's check of the squash commit reports them; merge the base branch into the pull request, so that the merge base is its tip, and update the headers again. So does a squash commit whose author GitHub names otherwise than the pull request's commits do: GitHub writes it as by the pull request's author, with the name of their GitHub profile, which `.mailmap` can map to the name of their commits.

`license.md` is written as `base_markdown::normalize_markdown` writes it, so normalizing it afterwards, as the Base project release hook does, does not make the check fail.

### Contributions outside the Git history

Existing copyright lines are replaced with lines derived from authorship, so work that predates the repository, such as code ported from another project, needs recording. List it in `.contributors.toml` at the repository root, one `[[contribution]]` per contribution:

```toml
[[contribution]]
path = "src/timers.rs"
time = 2021-02-12T12:19:44+01:00
author = { name = "Wander Hillen", email = "wjw.hillen@gmail.com" }
```

Each contribution counts like a commit by its author in that year, taken in UTC when `time` gives an offset. One naming a `path`, or several files as `paths = ["src/a.rs", "src/b.rs"]`, adds to each file's header; paths are relative to the repository root and must name tracked files, so update them when a file is renamed. One without a path adds only to `license.md`, which counts every contribution without an `origin`. `time` is a TOML date or date-time. Names and emails are trimmed and may not contain control characters. Authors with an `email` are mapped through `.mailmap`, and bots and AI coding agents are skipped, as for commits. Malformed entries and untracked paths fail the update, naming the contribution. The format follows the Ruby `bake-modernize` task's `.contributors.yaml`.

### Files under another license

Every file is released under the MIT License unless the contribution that brought it into the repository says where it came from and under which license, with `origin` and `license`:

```toml
[[contribution]]
paths = ["crates/suite/src/autobahn.rs", "crates/suite/data/data1.json"]
origin = "autobahn"
license = "Apache-2.0"
time = 2011-11-01
author = { name = "typedef int GmbH" }
```

`license` is an SPDX identifier that bake-license knows: `Apache-2.0`, `Zlib`, or `MIT`, the default, which needs no entry. `origin` names the project the files came from, and a contribution carries it when its work is under the origin's license, whoever its author is, such as an earlier change to the upstream files made outside Git. The name is written in lowercase ASCII letters and digits joined by single hyphens, as it names their license file. A file has one license, so it can come from one origin only, and every contribution from an origin gives it the same license. A contribution without an origin is MIT work, even when it names an origin's file, such as MIT code from a third project ported into it: it adds its author to the file's header and to `license.md`, with the MIT License's permission notice that its license requires copies to keep, but not to the origin's license file. bake-license writes only the root `license.md`, so a package with its own hand-written `license.md`, which it publishes, must list such authors there too.

A file from an origin gets its license's header, such as `// Released under the Apache License 2.0.`, with its copyright lines; comments after the header, such as a note on where the file was ported from and how it was changed, are kept. Such a note is how a file under the zlib License meets its second restriction, that altered source versions be plainly marked as such. Keep the upstream copyright notice there, as the license requires, in its own words: the update replaces every line of the header that starts with `Copyright,`. Its files must be the project's own, not under `vendor`, `target` or `.git`, which bake-license leaves out. The origin's contributions are listed in its license file rather than in `license.md`, and commits that change only its files do not count toward `license.md`, by the names the files had then, which `git log --follow` follows back to the commit that added each, or copied it from another file; the commits before that count, such as those on a file of the same name before it, or on the file itself before it was deleted and restored. A commit on a branch that `--follow` does not walk, through a merge, still counts.

When the repository keeps the origin's own Git history, as a fork that keeps its upstream's commits does, give the newest commit taken from it as `history` on one of the origin's contributions, such as `history = "ead6f425b038de4a274cc51efafa9a968c5cc6cd"`. That commit and its ancestors are the origin's work, so none of them counts toward `license.md`, whatever files they changed, such as upstream files the repository has since deleted, while the origin's files keep the authors their histories give them, in their headers and license file. So does any other file whose history, as `git log --follow` follows it, reaches into the imported history, such as one at a path an upstream file once had, or one renamed or copied from an upstream file: its header lists the upstream authors of that history, though `license.md` does not. `history` needs an `origin`, and applies to the whole repository, whoever the contribution's author is, so only one contribution may give it. It must be the commit's full name, 40 lowercase hexadecimal digits, or 64 in a SHA-256 repository, as `git rev-parse` writes it, not a branch, a tag or an abbreviation, which could come to name another commit, and the update fails unless the current branch has that commit, which a shallow clone may lack. When upstream history is merged again, move `history` to the newest upstream commit merged: the upstream commits after it count toward `license.md` until it is moved, as do the merges, which are the repository's own. An upstream commit cherry-picked onto the repository's history is a commit of its own, not one of the ancestors of `history`, so it counts like any other unless it changes only the origin's files.

`license:update` writes `license-<origin>.md` at the repository root, for all the origin's files, and in each package directory that holds some of them, for those, with paths relative to it. Each holds the license's title as its heading, with its version, such as `Version 2.0, January 2004`, the copyright lines of the Git authors of the files it covers and of the origin's contributions that name them, the license's terms, followed, for the zlib License, by a line reading "End of terms and conditions", and the list of the files. It ends with a comment after which the update keeps whatever follows, so notices the license requires can be written below it, such as the Apache License's statement of the changes made to the files, and the attribution notices of the origin's `NOTICE` file, if it has one, which bake-license does not read. `license.md` ends with a comment naming the root license files when there are any. GitHub's license detection ignores comments, and what follows a line reading "End of terms and conditions", which ends the Apache License's terms, so it detects `license.md` as MIT and each `license-<origin>.md` as its license, and lists both licenses on the repository's page. The update refuses to replace a `license-<origin>.md` that it did not write, and fails on one it wrote, wherever it is, whose origin no longer has files there, so that it is removed.

Each package that declares a `license`, or inherits its workspace's, must declare every license bake-license knows among those its files are released under, joined by `AND`, such as `license = "MIT AND Apache-2.0"`; a file belongs to the package whose directory is nearest above it. The check ignores licenses that bake-license does not know, since they cover files it does not track: a package with `license = "MIT AND CC-BY-4.0"`, whose code is MIT and whose sounds are CC BY 4.0, passes when its files are all MIT, as does one with `OFL-1.1` for its fonts. An expression with `OR` or `WITH` is refused, since each file has one license, as is `+`, "or any later version", which offers a choice too, and a known license written in another case, such as `mit`, which must be written as it is in the table, `MIT`. A package that inherits its license is fixed in its workspace's `[workspace.package]`. Every tracked `Cargo.toml` with a `[package]` table is checked, test fixtures included, except one that is not valid UTF-8 or TOML. Add each `license-<origin>.md` to the package's `include`, if it has one, so that the published package holds it; the check does not read `include`.

## Releasing

Prepare a release with `cargo bake cargo:release:patch` (or `minor`, `major`, or `bump --version X.Y.Z`) from a clean checkout of `main`; it bumps the version, commits, validates the candidate, and opens the pull request. Merging the pull request releases it: GitHub Actions publishes the packages, tags the commit, and creates the matching GitHub Release from `releases.md`. Follow the shared [Releasing skill](https://github.com/base-rs/base-project/blob/main/context/releasing.md) for the standard process.

## Releases

<!-- bake-readme:releases:start -->

See [releases.md](releases.md) for the full release history.

### v0.4.0

**Breaking changes**

- headers and `license.md` now credit the co-authors that `Co-authored-by` trailers name, and take years in UTC, so `license:check` can fail on a default branch after upgrading until `license:update` runs. Authors and co-authors whose emails are AI coding agents' are skipped, so a header that credits one loses it at the next update; a repository that wants to credit one maps its email to another in `.mailmap`. ([#65](https://github.com/base-rs/bake-license/pull/65))
- `license:check` in a GitHub Actions run for a pull request checks it as the squash merge onto its base branch, which the checkout must have, as `fetch-depth: 0` gives it. Write the headers it expects with `cargo bake license:update --squash-onto origin/main`. A repository that merges pull requests with merge commits or by rebasing passes `--keep-commits`, as does a pull request that imports an origin's Git history, which the check refuses to squash. ([#65](https://github.com/base-rs/bake-license/pull/65))
- the task functions `refresh` and `verify` take the new options as parameters; a Rust caller passes `None`, and `None, false`. ([#65](https://github.com/base-rs/bake-license/pull/65))

**Changes**

- Credit co-authors, take years in UTC, and check a pull request as the squash merge that merging it makes. ([#65](https://github.com/base-rs/bake-license/pull/65))

### v0.3.1

- Add the zlib License, and leave the commits of an origin's imported Git history out of `license.md`. ([#63](https://github.com/base-rs/bake-license/pull/63))
- Update base-project to 0.2.0 and bake-cargo to 0.16.0. ([#62](https://github.com/base-rs/bake-license/pull/62))
- Update serde to 1.0.230, replacing the yanked 1.0.229, and base-project to 0.1.20, bake-test to 0.4.3 and bake to 0.30.1. ([#61](https://github.com/base-rs/bake-license/pull/61))

### v0.3.0

**Breaking changes**

- `license:update` and `license:check` now check each package's Cargo `license`, or the one it inherits from `[workspace.package]`, against its files: the licenses bake-license knows among those files must be the ones it declares, joined by `AND`, so a package that declares Apache-2.0 without recording which files come from an origin fails, naming the manifest and the expression to use, as does an expression with `OR`, `WITH`, `/`, parentheses or `+`, and a known identifier in another case, such as `mit`. Identifiers bake-license does not know, such as `CC-BY-4.0` for assets, are ignored. ([#59](https://github.com/base-rs/bake-license/pull/59))
- `license:update` and `license:check` fail on a tracked `license-<origin>.md` holding the marker comment that no current origin's files explain, so that a stale generated license file is removed rather than left describing files it no longer covers. ([#59](https://github.com/base-rs/bake-license/pull/59))

**Changes**

- Release a file under another license than the MIT License when the `.contributors.toml` contribution that brought it in gives its `origin` and `license`, the SPDX identifier `Apache-2.0`. Its Rust header names that license, such as `// Released under the Apache License 2.0.`, and `license:update` writes `license-<origin>.md` at the repository root and in each package directory with some of its files: the license's title and version, the copyright lines of the files' Git authors and of the origin's contributions, its terms and their list, followed by notices written by hand after the comment that ends it, which the update keeps. `license.md` lists contributions without an origin, which are MIT work, even in an origin's file, but not the origin's contributions, nor commits that change only its files, by the names they had then, back to the commit that added or copied each, and ends with a comment naming the other license files, which GitHub's license detection ignores, so it still detects `license.md` as MIT and each `license-<origin>.md` as its license.
- Accept `paths`, an array of tracked files, in a contribution, in place of `path`, so that one contribution can cover several files.
- Check that each package's `license`, or its workspace's, names exactly the licenses bake-license knows among those its files are released under, joined by `AND`; `license:update` and `license:check` fail, naming the manifest and the expression to use, when it does not, and refuse `OR` and `WITH`, `+`, and a known license in another case, such as `mit`. Identifiers bake-license does not know, such as `CC-BY-4.0`, are left alone. Every tracked manifest with a `[package]` table is checked, including test fixtures, but not one that is not valid UTF-8 or TOML.
- Accept any `bake` from 0.20, without an upper bound, so that a task package and the task libraries it links keep resolving to one `bake` when a new major version is released, rather than registering tasks with two.
- Release files from another origin under its own license, with a license file per origin. ([#59](https://github.com/base-rs/bake-license/pull/59))
- Publish each release when its pull request merges, using Bake Cargo 0.15.0. ([#58](https://github.com/base-rs/bake-license/pull/58))
- Update bake to 0.30 and bake-cargo to 0.14. ([#57](https://github.com/base-rs/bake-license/pull/57))
- Update the task tooling to bake 0.25, bake-cargo 0.13.1, and base-project 0.1.16. ([#56](https://github.com/base-rs/bake-license/pull/56))
- Run tasks with bake::main(), which reports errors through base-console. ([#55](https://github.com/base-rs/bake-license/pull/55))
- Accept any `bake` from 0.20, without an upper bound. ([#54](https://github.com/base-rs/bake-license/pull/54))
- Test that a temporary license file that cannot be persisted is reported. ([#53](https://github.com/base-rs/bake-license/pull/53))

<!-- bake-readme:releases:end -->

## See Also

- [Bake](https://github.com/base-rs/bake) — composable development tasks for Rust projects.

- [base-project](https://github.com/base-rs/base-project) — shared project tasks and conventions for Base Rust crates.

## Contributing

Please open an issue or pull request on [GitHub](https://github.com/base-rs/bake-license).

### Agent Context

Run `cargo bake agent:context:install` to install shared context and skills. Read `.agents/context/index.md` to find relevant guides, follow `agents.md` if present, and apply skills under `.agents/skills/`. The installer preserves repository-owned `agents.md`; it does not create or regenerate that file.

[Agent Context guide]: https://github.com/base-rs/bake-agent-context/blob/main/context/agent-context.md
