// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use crate::contributors::{Contribution, Contributors};
use bake::{Error, Result};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Copyright {
    first_year: u16,
    last_year: u16,
    author: String,
}

impl Copyright {
    pub(crate) fn new(first_year: u16, last_year: u16, author: impl Into<String>) -> Self {
        Self {
            first_year,
            last_year,
            author: author.into(),
        }
    }

    pub(crate) fn statement(&self) -> String {
        let years = if self.first_year == self.last_year {
            self.first_year.to_string()
        } else {
            format!("{}-{}", self.first_year, self.last_year)
        };

        let punctuation = if self.author.ends_with('.') { "" } else { "." };
        format!("Copyright, {years}, by {}{punctuation}", self.author)
    }

    /// A contribution's copyright: its author in its year.
    pub(crate) fn of(contribution: &Contribution) -> Self {
        Self::new(
            contribution.year(),
            contribution.year(),
            contribution.author(),
        )
    }

    pub(crate) fn source_comment(&self) -> String {
        format!("// {}", self.statement())
    }
}

/// The copyright of the repository's MIT work: its Git history, apart from commits that only change the `excluded` files, and every recorded contribution without an origin.
///
/// `excluded` are the files that come from another origin, by their current names. A commit is left out when it changed only such files, by the names they had then, which `git log --follow` finds through their renames, back to the commit that added each, or copied it from another file: a commit that changed one before it was renamed, or renamed it, does not count, while one that changed the file it was copied from, or an earlier file of the same name, still does. They are under another license, whose authors are not holders of the MIT License's copyright for them; the origin's contributions are listed in its own license file. A contribution without an origin is MIT work, even in such a file, such as MIT code ported into it from a third project, so it is listed here, with the MIT License's permission notice, which its license requires copies to keep.
pub(crate) fn repository(
    root: &Path,
    contributors: &Contributors,
    excluded: &BTreeSet<String>,
) -> Result<Vec<Copyright>> {
    let skipped = origin_only_revisions(root, excluded, "git")?;
    let mut years = collect_with_git(root, None, contributors.history_end(), &skipped, "git")?;
    for contribution in contributors.repository() {
        if contribution.origin().is_none() {
            years.add(contribution.author(), contribution.year());
        }
    }
    Ok(years.into_copyrights())
}

/// Merge copyright lists, giving each author one line, from their first year in any of them to their last.
pub(crate) fn merge<'a>(copyrights: impl IntoIterator<Item = &'a Copyright>) -> Vec<Copyright> {
    let mut years = Years::default();
    for copyright in copyrights {
        years.add(&copyright.author, copyright.first_year);
        years.add(&copyright.author, copyright.last_year);
    }
    years.into_copyrights()
}

/// A file's Git history, following renames; its header adds the recorded contributions naming it.
pub(crate) fn history(root: &Path, path: &Path) -> Result<Vec<Copyright>> {
    Ok(collect_with_git(root, Some(path), None, &HashSet::new(), "git")?.into_copyrights())
}

/// Whether `root` is a shallow clone, whose history, and so its authorship, is incomplete.
pub(crate) fn is_shallow(root: &Path) -> Result<bool> {
    is_shallow_with_git(root, "git")
}

fn is_shallow_with_git(root: &Path, executable: &str) -> Result<bool> {
    let output = git_command(root, executable)
        .args(["rev-parse", "--is-shallow-repository"])
        .output()?;
    ensure_success(&output.status, &output.stderr, "git rev-parse")?;
    Ok(String::from_utf8_lossy(&output.stdout).trim() == "true")
}

pub(crate) fn rust_files(root: &Path) -> Result<Vec<String>> {
    rust_files_with_git(root, "git")
}

fn rust_files_with_git(root: &Path, executable: &str) -> Result<Vec<String>> {
    let output = list_files(root, executable, &["*.rs"])?;
    parse_rust_paths(&output)
}

/// Every tracked file outside `.git`, `target` and `vendor` directories, as for Rust files, whose path is UTF-8.
///
/// A path that is not UTF-8 cannot be named in `.contributors.toml`, so it can only be an MIT file, and is left out rather than failing the update, as only Rust paths did before.
pub(crate) fn tracked_files(root: &Path) -> Result<Vec<String>> {
    tracked_files_with_git(root, "git")
}

fn tracked_files_with_git(root: &Path, executable: &str) -> Result<Vec<String>> {
    let output = list_files(root, executable, &[])?;
    Ok(paths(&output)
        .filter_map(|path| std::str::from_utf8(path).ok())
        .filter(|path| is_project_path(path))
        .map(str::to_owned)
        .collect())
}

fn list_files(root: &Path, executable: &str, pathspecs: &[&str]) -> Result<Vec<u8>> {
    let output = git_command(root, executable)
        .args(["ls-files", "--cached", "-z", "--"])
        .args(pathspecs)
        .output()?;
    ensure_success(&output.status, &output.stderr, "git ls-files")?;
    Ok(output.stdout)
}

fn paths(output: &[u8]) -> impl Iterator<Item = &[u8]> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
}

fn is_project_path(path: &str) -> bool {
    !path
        .split('/')
        .any(|part| matches!(part, ".git" | "target" | "vendor"))
}

fn parse_rust_paths(output: &[u8]) -> Result<Vec<String>> {
    let mut rust_paths = Vec::new();
    for path in paths(output) {
        let path = std::str::from_utf8(path)
            .map_err(|error| Error::new(format!("tracked Rust path is not UTF-8: {error}")))?;
        if is_project_path(path) {
            rust_paths.push(path.to_owned());
        }
    }

    Ok(rust_paths)
}

/// The years of the authors of the commits on `path`, or on the whole repository, apart from `history_end` and its ancestors, the Git history imported from an origin, which `Contributors` has checked HEAD has.
fn collect_with_git(
    root: &Path,
    path: Option<&Path>,
    history_end: Option<&str>,
    skipped: &HashSet<String>,
    executable: &str,
) -> Result<Years> {
    let ignored = ignored_revisions(root)?;
    let mut command = git_command(root, executable);
    command.args(["log", "--format=%H%x00%aN%x00%aI"]);
    if path.is_some() {
        command.arg("--follow");
    }
    if let Some(history_end) = history_end {
        command.args(["HEAD", &format!("^{history_end}")]);
    }
    command
        .arg("--")
        .arg(path.unwrap_or_else(|| Path::new(".")));

    let output = command.output()?;
    ensure_success(&output.status, &output.stderr, "git log")?;

    Ok(parse_git_log(&output.stdout, &ignored, skipped))
}

/// Each author's first and last year of contribution.
#[derive(Default)]
struct Years(BTreeMap<String, (u16, u16)>);

impl Years {
    fn add(&mut self, author: &str, year: u16) {
        self.0
            .entry(author.to_owned())
            .and_modify(|(first_year, last_year)| {
                *first_year = (*first_year).min(year);
                *last_year = (*last_year).max(year);
            })
            .or_insert((year, year));
    }

    fn into_copyrights(self) -> Vec<Copyright> {
        let mut copyrights: Vec<_> = self
            .0
            .into_iter()
            .map(|(author, (first_year, last_year))| Copyright::new(first_year, last_year, author))
            .collect();
        copyrights.sort();
        copyrights
    }
}

/// The years of each author of the commits in `git log` output, apart from bots, the `ignored` revisions, which may be abbreviated, as `.git-blame-ignore-revs` may write them, and the `skipped` ones, by their full hashes.
fn parse_git_log(output: &[u8], ignored: &HashSet<String>, skipped: &HashSet<String>) -> Years {
    let output = String::from_utf8_lossy(output);
    let mut years = Years::default();

    for record in output.lines().filter(|line| !line.is_empty()) {
        let mut fields = record.split('\0');
        let revision = fields.next().unwrap_or_default();
        let Some(author) = fields.next() else {
            continue;
        };
        let Some(date) = fields.next() else {
            continue;
        };

        if skipped.contains(revision)
            || ignored
                .iter()
                .any(|ignored_revision| revision.starts_with(ignored_revision))
            || author.ends_with("[bot]")
            || author.is_empty()
        {
            continue;
        }

        let Some(year) = date.get(..4).and_then(|year| year.parse::<u16>().ok()) else {
            continue;
        };

        years.add(author, year);
    }

    years
}

/// A change that `--name-status -z` lists: its status letter, its path, and, for a rename or copy, the path it came from.
#[derive(Debug, Eq, PartialEq)]
struct Change {
    status: u8,
    path: Vec<u8>,
    from: Option<Vec<u8>>,
}

/// The commits of `git log --name-status -z --format=%x01%H` output, each with its changes, in order. Paths are kept as bytes, so a name that is not UTF-8 matches only itself.
///
/// Each commit is a field holding `\x01` and its hash, then its changes: a status, after a line break for the first, then the path it came from, for a rename or copy, and its path, each in a field of its own. A merge lists none.
fn commits_with_changes(output: &[u8]) -> Vec<(String, Vec<Change>)> {
    let mut commits: Vec<(String, Vec<Change>)> = Vec::new();
    let mut fields = output.split(|byte| *byte == 0);
    while let Some(field) = fields.next() {
        if let Some(revision) = field.strip_prefix(b"\x01") {
            commits.push((String::from_utf8_lossy(revision).into_owned(), Vec::new()));
            continue;
        }
        let status = field.strip_prefix(b"\n").unwrap_or(field);
        let (Some(&status), Some((_, changes))) = (status.first(), commits.last_mut()) else {
            continue;
        };
        let from = if matches!(status, b'R' | b'C') {
            fields.next().map(<[u8]>::to_vec)
        } else {
            None
        };
        let Some(path) = fields.next().filter(|path| !path.is_empty()) else {
            break;
        };
        changes.push(Change {
            status,
            path: path.to_vec(),
            from,
        });
    }
    commits
}

/// The commits that changed only the `excluded` files, by the names they had then, which `license.md` leaves out.
fn origin_only_revisions(
    root: &Path,
    excluded: &BTreeSet<String>,
    executable: &str,
) -> Result<HashSet<String>> {
    let lineage = origin_lineage(root, excluded, executable)?;
    lineage_only_revisions(root, &lineage, executable)
}

/// Each commit in the history of some origin files, with the paths it could change that are theirs: the name each had then, and whether only its deletion is theirs, as for the old name of a rename.
type Lineage = BTreeMap<String, Vec<(Vec<u8>, bool)>>;

/// The paths each commit changed in the history of the `excluded` files, by the names they had in it, as `git log --follow` follows them: for a rename, the new name, and the old one as a deletion.
///
/// A file's history ends at the commit that added it, or copied it from another file, whose earlier history is that file's, as is that of an earlier file of the same name, which `--follow` would go on to.
fn origin_lineage(root: &Path, excluded: &BTreeSet<String>, executable: &str) -> Result<Lineage> {
    let mut lineage = Lineage::new();
    for path in excluded {
        let output = git_command(root, executable)
            .args([
                "log",
                "--follow",
                "--name-status",
                "-z",
                "--format=%x01%H",
                "--",
            ])
            .arg(format!(":(literal){path}"))
            .output()?;
        ensure_success(&output.status, &output.stderr, "git log")?;
        for (revision, changes) in commits_with_changes(&output.stdout) {
            let names = lineage.entry(revision).or_default();
            let mut created = false;
            for change in changes {
                if change.status == b'R' {
                    names.extend(change.from.map(|from| (from, true)));
                }
                created |= matches!(change.status, b'A' | b'C');
                names.push((change.path, false));
            }
            if created {
                break;
            }
        }
    }
    Ok(lineage)
}

/// The commits of the `lineage` that changed nothing else: each of their paths is one of its names then, a deletion where it must be one. A commit that lists no changes, such as a merge, is kept.
fn lineage_only_revisions(
    root: &Path,
    lineage: &Lineage,
    executable: &str,
) -> Result<HashSet<String>> {
    let revisions: Vec<&String> = lineage.keys().collect();
    let mut commits = Vec::new();
    // In chunks, to keep each command line well within Windows' limit.
    for chunk in revisions.chunks(500) {
        let output = git_command(root, executable)
            .args([
                "log",
                "--no-walk=unsorted",
                "--no-renames",
                "--name-status",
                "-z",
                "--format=%x01%H",
            ])
            .args(chunk)
            .arg("--")
            .output()?;
        ensure_success(&output.status, &output.stderr, "git log")?;
        commits.extend(commits_with_changes(&output.stdout));
    }
    Ok(commits
        .into_iter()
        .filter(|(revision, changes)| {
            // A commit it was not asked for, or one that lists no changes, such as a merge, is kept.
            let Some(names) = lineage.get(revision) else {
                return false;
            };
            !changes.is_empty()
                && changes.iter().all(|change| {
                    names.iter().any(|(name, deletion)| {
                        *name == change.path && (!deletion || change.status == b'D')
                    })
                })
        })
        .map(|(revision, _)| revision)
        .collect())
}

fn ignored_revisions(root: &Path) -> Result<HashSet<String>> {
    let path = root.join(".git-blame-ignore-revs");
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HashSet::new());
        }
        Err(error) => return Err(Error::from(error)),
    };

    Ok(contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect())
}

/// A Git command in `root`, reading pathspecs as Git does by default, whatever the environment asks: the literal paths of origin files, and `*.rs`, depend on it.
fn git_command(root: &Path, executable: &str) -> Command {
    let mut command = Command::new(executable);
    command.current_dir(root);
    for variable in [
        "GIT_LITERAL_PATHSPECS",
        "GIT_GLOB_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
    ] {
        command.env_remove(variable);
    }
    command
}

fn ensure_success(status: &std::process::ExitStatus, stderr: &[u8], operation: &str) -> Result<()> {
    if status.success() {
        return Ok(());
    }

    Err(Error::new(format!(
        "{operation} failed: {}",
        String::from_utf8_lossy(stderr).trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{GitRepository, assert_success};
    use std::fs;

    fn commit(repository: &GitRepository, author: &str, email: &str, date: &str) -> String {
        repository.commit(author, email, date, "Update source")
    }

    #[test]
    fn formats_single_year_ranges_and_source_comments() {
        let single = Copyright::new(2020, 2020, "Alice");
        let range = Copyright::new(2019, 2024, "Bob.");

        assert_eq!(single.statement(), "Copyright, 2020, by Alice.");
        assert_eq!(single.source_comment(), "// Copyright, 2020, by Alice.");
        assert_eq!(range.statement(), "Copyright, 2019-2024, by Bob.");
    }

    #[test]
    fn collects_mailmapped_authors_and_ignores_bots_and_listed_revisions() {
        let repository = GitRepository::new();
        repository.write(
            ".mailmap",
            "Alice <alice@example.com> <alice-old@example.com>\n",
        );
        repository.write("src/lib.rs", "pub fn first() {}\n");
        commit(
            &repository,
            "Alice Old",
            "alice-old@example.com",
            "2018-01-02T03:04:05+00:00",
        );

        repository.write("src/lib.rs", "pub fn ignored() {}\n");
        let ignored = commit(
            &repository,
            "Bob",
            "bob@example.com",
            "2020-02-03T04:05:06+00:00",
        );
        repository.write(
            ".git-blame-ignore-revs",
            format!("# ignored\n\n{}\n", &ignored[..8]),
        );

        repository.write("src/lib.rs", "pub fn last() {}\n");
        commit(
            &repository,
            "Alice Old",
            "alice-old@example.com",
            "2023-03-04T05:06:07+00:00",
        );
        repository.write("src/generated.rs", "pub fn generated() {}\n");
        commit(
            &repository,
            "build[bot]",
            "bot@example.com",
            "2024-04-05T06:07:08+00:00",
        );

        let copyrights = super::repository(
            repository.root(),
            &Contributors::default(),
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(copyrights.len(), 1);
        assert_eq!(copyrights[0].statement(), "Copyright, 2018-2023, by Alice.");
    }

    #[test]
    fn collects_only_a_files_history_and_follows_renames() {
        let repository = GitRepository::new();
        repository.write("src/old.rs", "pub fn original() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2019-01-02T03:04:05+00:00",
        );

        assert_success(&repository.git(&["mv", "src/old.rs", "src/new.rs"]));
        commit(
            &repository,
            "Bob",
            "bob@example.com",
            "2022-02-03T04:05:06+00:00",
        );
        repository.write("src/other.rs", "pub fn unrelated() {}\n");
        commit(
            &repository,
            "Carol",
            "carol@example.com",
            "2024-03-04T05:06:07+00:00",
        );

        let copyrights = history(repository.root(), Path::new("src/new.rs")).unwrap();
        assert_eq!(
            copyrights
                .iter()
                .map(Copyright::statement)
                .collect::<Vec<_>>(),
            ["Copyright, 2019, by Alice.", "Copyright, 2022, by Bob.",]
        );
    }

    #[test]
    fn lists_tracked_rust_files_without_vendor_or_target_paths() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn library() {}\n");
        repository.write("tests/integration.rs", "#[test] fn test() {}\n");
        repository.write("vendor/dependency/src/lib.rs", "pub fn vendor() {}\n");
        repository.write("target/debug/build/generated.rs", "pub fn target() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
            "Add tracked Rust files",
        );

        assert_eq!(
            rust_files(repository.root()).unwrap(),
            ["src/lib.rs", "tests/integration.rs"]
        );
    }

    #[test]
    fn detects_shallow_clones() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn first() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        repository.write("src/lib.rs", "pub fn second() {}\n");
        commit(
            &repository,
            "Bob",
            "bob@example.com",
            "2021-01-02T03:04:05+00:00",
        );
        assert!(!is_shallow(repository.root()).unwrap());

        let directory = tempfile::tempdir().unwrap();
        let clone = directory.path().join("clone");
        let source = format!("file://{}", repository.root().display());
        assert_success(
            &std::process::Command::new("git")
                .args(["clone", "--quiet", "--depth", "1", &source])
                .arg(&clone)
                .output()
                .unwrap(),
        );
        assert!(is_shallow(&clone).unwrap());

        assert!(is_shallow(directory.path()).is_err());
        assert!(is_shallow_with_git(repository.root(), "missing-git-for-test").is_err());
    }

    #[test]
    fn rejects_tracked_rust_paths_that_are_not_utf8() {
        assert!(
            parse_rust_paths(b"src/non-utf8-\xff.rs\0")
                .unwrap_err()
                .to_string()
                .contains("tracked Rust path is not UTF-8")
        );

        assert_eq!(parse_rust_paths(b"\0src/lib.rs\0").unwrap(), ["src/lib.rs"]);
    }

    #[test]
    fn reports_git_and_ignore_file_failures() {
        let directory = tempfile::tempdir().unwrap();
        assert!(repository(directory.path(), &Contributors::default(), &BTreeSet::new()).is_err());
        assert!(rust_files(directory.path()).is_err());
        assert!(rust_files_with_git(directory.path(), "missing-git-for-test").is_err());
        assert!(tracked_files(directory.path()).is_err());
        assert!(history(directory.path(), Path::new("src/lib.rs")).is_err());
        assert!(tracked_files_with_git(directory.path(), "missing-git-for-test").is_err());
        // Outside a repository, `git log` fails, and so does following an excluded file's history.
        let excluded = BTreeSet::from(["src/lib.rs".to_owned()]);
        assert!(origin_lineage(directory.path(), &excluded, "git").is_err());
        assert!(origin_lineage(directory.path(), &excluded, "missing-git-for-test").is_err());
        let lineage = Lineage::from([("0".repeat(40), Vec::new())]);
        assert!(lineage_only_revisions(directory.path(), &lineage, "git").is_err());
        assert!(
            lineage_only_revisions(directory.path(), &lineage, "missing-git-for-test").is_err()
        );
        assert!(
            repository(
                directory.path(),
                &Contributors::default(),
                &BTreeSet::from(["src/lib.rs".to_owned()])
            )
            .is_err()
        );
        assert!(
            collect_with_git(
                directory.path(),
                None,
                None,
                &HashSet::new(),
                "missing-git-for-test"
            )
            .is_err()
        );

        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn fixture() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
            "Add fixture",
        );
        fs::create_dir(repository.root().join(".git-blame-ignore-revs")).unwrap();

        assert!(
            super::repository(
                repository.root(),
                &Contributors::default(),
                &BTreeSet::new()
            )
            .is_err()
        );
    }

    #[test]
    fn ignores_malformed_history_records_and_invalid_years() {
        let output = concat!(
            "short record\n",
            "missing-date\0Alice\n",
            "empty-author\0\02020-01-01T00:00:00+00:00\n",
            "bad-year\0Bob\0year-01-01T00:00:00+00:00\n",
            "ignored-revision\0Carol\02020-01-01T00:00:00+00:00\n",
            "bot-revision\0builder[bot]\02021-01-01T00:00:00+00:00\n",
            "accepted-revision\0Dana\02022-01-01T00:00:00+00:00\n",
        );
        let ignored = HashSet::from(["ignored".to_owned()]);

        let copyrights =
            parse_git_log(output.as_bytes(), &ignored, &HashSet::new()).into_copyrights();

        assert_eq!(copyrights.len(), 1);
        assert_eq!(copyrights[0].statement(), "Copyright, 2022, by Dana.");
    }

    #[test]
    fn merges_recorded_contributions_with_a_files_history() {
        let file = |root: &Path, path: &Path, contributors: &Contributors| {
            let mut copyrights = history(root, path).unwrap();
            copyrights.extend(contributors.file(path).map(Copyright::of));
            merge(&copyrights)
        };
        let repository = GitRepository::new();
        repository.write("src/heap.rs", "pub fn heap() {}\n");
        commit(
            &repository,
            "Samuel",
            "samuel@example.com",
            "2026-01-02T03:04:05+00:00",
        );
        repository.write("src/other.rs", "pub fn other() {}\n");
        commit(
            &repository,
            "Carol",
            "carol@example.com",
            "2026-02-03T04:05:06+00:00",
        );
        repository.write(
            ".contributors.toml",
            concat!(
                "[[contribution]]\npath = \"src/heap.rs\"\ntime = 2021-02-12T12:19:44+01:00\n",
                "author = { name = \"Wander\", email = \"wander@example.com\" }\n\n",
                "[[contribution]]\npath = \"src/heap.rs\"\ntime = 2021-08-01\n",
                "author = { name = \"Samuel\", email = \"samuel@example.com\" }\n\n",
                "[[contribution]]\ntime = 2018-05-06\nauthor = { name = \"Dana\" }\n",
            ),
        );
        let contributors = Contributors::load(repository.root()).unwrap();

        let statements = |copyrights: Vec<Copyright>| {
            copyrights
                .iter()
                .map(Copyright::statement)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            statements(file(
                repository.root(),
                Path::new("src/heap.rs"),
                &contributors
            )),
            [
                "Copyright, 2021, by Wander.",
                "Copyright, 2021-2026, by Samuel."
            ]
        );
        assert_eq!(
            statements(file(
                repository.root(),
                Path::new("src/other.rs"),
                &contributors
            )),
            ["Copyright, 2026, by Carol."]
        );
        assert_eq!(
            statements(
                super::repository(repository.root(), &contributors, &BTreeSet::new()).unwrap()
            ),
            [
                "Copyright, 2018, by Dana.",
                "Copyright, 2021, by Wander.",
                "Copyright, 2021-2026, by Samuel.",
                "Copyright, 2026, by Carol.",
            ]
        );
    }

    #[test]
    fn lists_every_tracked_project_file_with_a_utf8_path() {
        let repository = GitRepository::new();
        repository.write("Cargo.toml", "[package]\n");
        repository.write("data/a.json", "{}\n");
        repository.write("vendor/dependency/Cargo.toml", "[package]\n");
        repository.write("target/out.txt", "\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
            "Add files",
        );
        assert_eq!(
            tracked_files(repository.root()).unwrap(),
            ["Cargo.toml", "data/a.json"]
        );
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::OsStr::from_bytes(b"data/\xff.json");
            fs::write(repository.root().join(name), "{}\n").unwrap();
            assert_success(&repository.git(&["add", "--all"]));
            assert_eq!(
                tracked_files(repository.root()).unwrap(),
                ["Cargo.toml", "data/a.json"]
            );
        }
    }

    #[test]
    fn leaves_out_the_commits_of_an_origins_history() {
        let repository = GitRepository::new();
        repository.write("readme.md", "Upstream.\n");
        repository.write("src/ported.rs", "pub fn ported() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2019-01-02T03:04:05+00:00",
        );
        repository.write("readme.md", "Upstream, changed.\n");
        let imported = commit(
            &repository,
            "Bob",
            "bob@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        repository.write("readme.md", "Our own.\n");
        commit(
            &repository,
            "Carol",
            "carol@example.com",
            "2021-01-02T03:04:05+00:00",
        );
        repository.write(
            ".contributors.toml",
            format!(
                "[[contribution]]\npath = \"src/ported.rs\"\ntime = 2018-01-01\norigin = \"upstream\"\nlicense = \"Apache-2.0\"\nhistory = \"{imported}\"\nauthor = {{ name = \"Upstream\" }}\n"
            ),
        );
        let contributors = Contributors::load(repository.root()).unwrap();
        let excluded = BTreeSet::from(["src/ported.rs".to_owned()]);
        // Alice's and Bob's commits changed a file that is not the origin's, but they are the origin's history.
        assert_eq!(
            statements_of(super::repository(repository.root(), &contributors, &excluded).unwrap()),
            ["Copyright, 2021, by Carol."]
        );
        // The origin's files keep the authors of their history.
        assert_eq!(
            statements_of(super::history(repository.root(), Path::new("src/ported.rs")).unwrap()),
            ["Copyright, 2019, by Alice."]
        );

        // Upstream commits merged after `history`, on a branch from it, are not part of it, so they count, as does the merge.
        assert_success(&repository.git(&["checkout", "--quiet", "-b", "upstream", &imported]));
        repository.write("notes.md", "Upstream, later.\n");
        commit(
            &repository,
            "Dave",
            "dave@example.com",
            "2022-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["checkout", "--quiet", "-"]));
        assert_success(
            &std::process::Command::new("git")
                .current_dir(repository.root())
                .args([
                    "-c",
                    "user.name=Erin",
                    "-c",
                    "user.email=erin@example.com",
                    "-c",
                    "commit.gpgsign=false",
                    "merge",
                    "--quiet",
                    "--no-ff",
                    "--no-edit",
                    "upstream",
                ])
                .env("GIT_AUTHOR_DATE", "2023-01-02T03:04:05+00:00")
                .env("GIT_COMMITTER_DATE", "2023-01-02T03:04:05+00:00")
                .output()
                .unwrap(),
        );
        assert_eq!(
            statements_of(super::repository(repository.root(), &contributors, &excluded).unwrap()),
            [
                "Copyright, 2021, by Carol.",
                "Copyright, 2022, by Dave.",
                "Copyright, 2023, by Erin."
            ]
        );

        // A history that another repository does not have fails there.
        let other = GitRepository::new();
        assert!(super::repository(other.root(), &contributors, &BTreeSet::new()).is_err());
    }

    #[test]
    fn leaves_out_origins_contributions_and_commits_on_excluded_files_only() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        repository.write("src/ported[1].rs", "pub fn ported() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        repository.write("src/ported[1].rs", "pub fn changed() {}\n");
        commit(
            &repository,
            "Bob",
            "bob@example.com",
            "2021-01-02T03:04:05+00:00",
        );
        // A glob would match this file too, so the exclusion must be literal.
        repository.write("src/ported1.rs", "pub fn other() {}\n");
        commit(
            &repository,
            "Carol",
            "carol@example.com",
            "2022-01-02T03:04:05+00:00",
        );
        repository.write(
            ".contributors.toml",
            concat!(
                "[[contribution]]\npath = \"src/ported[1].rs\"\ntime = 2010-01-01\n",
                "origin = \"upstream\"\nlicense = \"Apache-2.0\"\nauthor = { name = \"Upstream\" }\n\n",
                "[[contribution]]\npaths = [\"src/ported[1].rs\", \"src/lib.rs\"]\ntime = 2011-01-01\n",
                "author = { name = \"Both\" }\n\n",
                "[[contribution]]\ntime = 2012-01-01\nauthor = { name = \"Everywhere\" }\n",
            ),
        );
        let contributors = Contributors::load(repository.root()).unwrap();
        let statements = |copyrights: Vec<Copyright>| {
            copyrights
                .iter()
                .map(Copyright::statement)
                .collect::<Vec<_>>()
        };
        let excluded = BTreeSet::from(["src/ported[1].rs".to_owned()]);
        assert_eq!(
            statements(super::repository(repository.root(), &contributors, &excluded).unwrap()),
            [
                "Copyright, 2011, by Both.",
                "Copyright, 2012, by Everywhere.",
                "Copyright, 2020, by Alice.",
                "Copyright, 2022, by Carol.",
            ]
        );
        // An origin's contributions never count, even where no file is excluded.
        assert_eq!(
            statements(
                super::repository(repository.root(), &contributors, &BTreeSet::new()).unwrap()
            ),
            [
                "Copyright, 2011, by Both.",
                "Copyright, 2012, by Everywhere.",
                "Copyright, 2020, by Alice.",
                "Copyright, 2021, by Bob.",
                "Copyright, 2022, by Carol.",
            ]
        );
    }

    fn statements_of(copyrights: Vec<Copyright>) -> Vec<String> {
        copyrights.iter().map(Copyright::statement).collect()
    }

    #[test]
    fn leaves_out_commits_on_an_excluded_files_earlier_names() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        commit(
            &repository,
            "Mit",
            "mit@example.com",
            "2021-01-02T03:04:05+00:00",
        );
        repository.write("src/old[1].rs", "pub fn ported() {}\n");
        commit(
            &repository,
            "Porter",
            "porter@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["mv", "src/old[1].rs", "src/ported.rs"]));
        commit(
            &repository,
            "Porter",
            "porter@example.com",
            "2022-01-02T03:04:05+00:00",
        );
        // A glob would match this file, so the history is followed literally.
        repository.write("src/old1.rs", "pub fn other() {}\n");
        commit(
            &repository,
            "Other",
            "other@example.com",
            "2023-01-02T03:04:05+00:00",
        );
        // The earlier name, reused by a new MIT file, is that file's from then on.
        repository.write("src/old[1].rs", "pub fn reused() {}\n");
        commit(
            &repository,
            "Reuser",
            "reuser@example.com",
            "2024-01-02T03:04:05+00:00",
        );

        let excluded = BTreeSet::from(["src/ported.rs".to_owned()]);
        assert_eq!(
            statements_of(
                super::repository(repository.root(), &Contributors::default(), &excluded).unwrap()
            ),
            [
                "Copyright, 2021, by Mit.",
                "Copyright, 2023, by Other.",
                "Copyright, 2024, by Reuser."
            ]
        );
    }

    #[test]
    fn counts_commits_on_the_file_an_excluded_file_was_copied_from_or_replaced() {
        let repository = GitRepository::new();
        let text: String = (1..=40).map(|line| format!("// line {line}\n")).collect();
        repository.write("src/mit.rs", &text);
        repository.write("src/ported.rs", "pub fn first() {}\n");
        commit(
            &repository,
            "MitAuthor",
            "mit@example.com",
            "2019-01-02T03:04:05+00:00",
        );
        // An earlier file of the same name, removed, then a copy of the MIT file in its place.
        assert_success(&repository.git(&["rm", "--quiet", "src/ported.rs"]));
        commit(
            &repository,
            "Remover",
            "remover@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        repository.write("src/ported.rs", format!("{text}// ported\n"));
        commit(
            &repository,
            "Porter",
            "porter@example.com",
            "2024-01-02T03:04:05+00:00",
        );
        repository.write("src/ported.rs", format!("{text}// ported again\n"));
        commit(
            &repository,
            "Porter",
            "porter@example.com",
            "2025-01-02T03:04:05+00:00",
        );

        let excluded = BTreeSet::from(["src/ported.rs".to_owned()]);
        let lineage = origin_lineage(repository.root(), &excluded, "git").unwrap();
        assert_eq!(lineage.len(), 2, "{lineage:?}");
        assert_eq!(
            statements_of(
                super::repository(repository.root(), &Contributors::default(), &excluded).unwrap()
            ),
            [
                "Copyright, 2019, by MitAuthor.",
                "Copyright, 2020, by Remover."
            ]
        );
    }

    #[test]
    fn reads_commits_and_their_changes() {
        let change = |status, path: &[u8], from: Option<&[u8]>| Change {
            status,
            path: path.to_vec(),
            from: from.map(<[u8]>::to_vec),
        };
        // Changes before any commit, and one cut short, are left out; a path may start with a line break or hold `\x01`, since only a status follows the line break after the hash.
        assert_eq!(
            commits_with_changes(
                b"M\0before.rs\0\x01abc\0\nR100\0a.rs\0b.rs\0M\0c\xff\x01.rs\0\x01merge\0\x01def\0\nA\0\nd.rs\0\x01ghi\0\nM\0"
            ),
            [
                (
                    "abc".to_owned(),
                    vec![
                        change(b'R', b"b.rs", Some(b"a.rs")),
                        change(b'M', b"c\xff\x01.rs", None),
                    ]
                ),
                ("merge".to_owned(), Vec::new()),
                ("def".to_owned(), vec![change(b'A', b"\nd.rs", None)]),
                ("ghi".to_owned(), Vec::new()),
            ]
        );
        assert!(commits_with_changes(b"").is_empty());
    }

    #[test]
    fn keeps_commits_git_names_differently_from_the_lineage() {
        let repository = GitRepository::new();
        repository.write("src/ported.rs", "pub fn ported() {}\n");
        commit(
            &repository,
            "Porter",
            "porter@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        // Git prints the full hash of a revision named otherwise, which is then not one of the lineage's.
        let lineage =
            Lineage::from([("HEAD".to_owned(), vec![(b"src/ported.rs".to_vec(), false)])]);
        assert!(
            lineage_only_revisions(repository.root(), &lineage, "git")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn merges_copyright_lists_by_author() {
        let merged = merge(&[
            Copyright::new(2020, 2021, "Alice"),
            Copyright::new(2024, 2024, "Bob"),
            Copyright::new(2018, 2019, "Alice"),
        ]);
        assert_eq!(
            merged.iter().map(Copyright::statement).collect::<Vec<_>>(),
            [
                "Copyright, 2018-2021, by Alice.",
                "Copyright, 2024, by Bob."
            ]
        );
        assert!(merge(&[]).is_empty());
    }
}
