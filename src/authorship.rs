// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use crate::contributors::{Contribution, Contributors};
use bake::{Error, Result};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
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

/// The Git history that copyright lines come from: the commits of HEAD, or, for a pull request that will be squash-merged, the history that its branch will have once it is.
#[derive(Clone, Debug, Default)]
pub(crate) struct History {
    squash: Option<Squash>,
}

/// A pull request's commits as the one commit a squash merge makes of them, after the merge base of HEAD with the branch it merges onto: by every author and co-author of the commits since that base, in the year it is made, changing what HEAD changes from the base.
#[derive(Clone, Debug)]
struct Squash {
    base: String,
    authors: BTreeSet<String>,
    year: u16,
    changes: Vec<Change>,
}

impl History {
    /// The history of HEAD's own commits, as a merge commit or a rebase keeps them.
    pub(crate) fn commits() -> Self {
        Self::default()
    }

    /// The history HEAD's branch will have once it is squash-merged onto `onto`, now: the merge base's commits, then one commit by every author and co-author of HEAD's commits since then, changing the files that differ between it and HEAD.
    ///
    /// The commits since the merge base are those of `git log HEAD ^onto`, which leaves out `onto`'s commits even when HEAD has merged them in, and the files are those of `git diff BASE HEAD`, which leaves out the files that only `onto`'s commits changed.
    pub(crate) fn squash(root: &Path, onto: &str) -> Result<Self> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        Self::squash_with_git(root, onto, now.try_into().unwrap_or(i64::MAX), "git")
    }

    fn squash_with_git(root: &Path, onto: &str, now: i64, executable: &str) -> Result<Self> {
        let onto_commit = git_output(
            root,
            executable,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{onto}^{{commit}}"),
            ],
        )
        .map_err(|_| {
            Error::new(format!(
                "the license check of a squash merge onto `{onto}` needs that branch, but it names no commit here; fetch it, or check out with `fetch-depth: 0` in GitHub Actions, which fetches every branch"
            ))
        })?;
        let onto_commit = String::from_utf8_lossy(&onto_commit);
        let base = git_output(
            root,
            executable,
            &["merge-base", "HEAD", onto_commit.trim()],
        )?;
        let base = String::from_utf8_lossy(&base).trim().to_owned();

        let log = git_output(
            root,
            executable,
            &[
                "log",
                LOG_FORMAT,
                "HEAD",
                &format!("^{}", onto_commit.trim()),
                "--",
            ],
        )?;
        let authors = credited(root, &commits(&String::from_utf8_lossy(&log)), executable)?
            .into_iter()
            .map(|(author, _)| author)
            .collect();

        // Renames as `git log --follow` finds them, and so as it will find them in the squash commit; listed as `git log` lists a commit's changes, after its hash.
        let mut listed = b"\x01\0".to_vec();
        listed.extend(git_output(
            root,
            executable,
            &[
                "diff",
                "--find-renames",
                "--name-status",
                "-z",
                &base,
                "HEAD",
                "--",
            ],
        )?);
        let changes = commits_with_changes(&listed)
            .into_iter()
            .flat_map(|(_, changes)| changes)
            .collect();

        Ok(Self {
            squash: Some(Squash {
                base,
                authors,
                year: utc_year(now).unwrap_or(u16::MAX),
                changes,
            }),
        })
    }

    /// Count `paths` as changed by the squash commit too, as the update that writes them makes them part of it. A history of HEAD's own commits is left as it is.
    pub(crate) fn touch<'a>(&mut self, paths: impl IntoIterator<Item = &'a str>) -> bool {
        let Some(squash) = &mut self.squash else {
            return false;
        };
        let mut touched = false;
        for path in paths {
            if squash.change(path).is_none() {
                squash.changes.push(Change {
                    status: b'M',
                    path: path.as_bytes().to_vec(),
                    from: None,
                });
                touched = true;
            }
        }
        touched
    }

    /// Fail when the squash commit would take the place of the Git history imported from an origin, which ends at `history_end`, as `.contributors.toml` gives it: HEAD has it, but the merge base does not, and a squash merge would leave it out of the branch's history.
    pub(crate) fn check_history_end(&self, root: &Path, history_end: Option<&str>) -> Result<()> {
        self.check_history_end_with_git(root, history_end, "git")
    }

    fn check_history_end_with_git(
        &self,
        root: &Path,
        history_end: Option<&str>,
        executable: &str,
    ) -> Result<()> {
        let (Some(squash), Some(history_end)) = (&self.squash, history_end) else {
            return Ok(());
        };
        let output = git_command(root, executable)
            .args(["merge-base", "--is-ancestor", history_end, &squash.base])
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        Err(Error::new(format!(
            "this branch brings in the Git history that `.contributors.toml` gives as an origin's `history`, {history_end}, which a squash merge would leave out of the branch it merges onto; merge it with a merge commit, and check it with `license:check --keep-commits`"
        )))
    }

    pub(crate) fn is_squash(&self) -> bool {
        self.squash.is_some()
    }

    /// The revision whose history precedes the squash commit, or `None` for HEAD's.
    fn start(&self) -> Option<&str> {
        self.squash.as_ref().map(|squash| squash.base.as_str())
    }
}

impl Squash {
    fn change(&self, path: &str) -> Option<&Change> {
        self.changes
            .iter()
            .find(|change| change.path == path.as_bytes())
    }

    /// The name `path` had at the merge base, as the squash commit's rename shows it, or `None` when the squash commit adds it, so its history, as the origin's files are followed, starts there.
    fn base_name(&self, path: &str) -> Option<String> {
        match self.change(path) {
            Some(Change {
                status: b'R',
                from: Some(from),
                ..
            }) => Some(String::from_utf8_lossy(from).into_owned()),
            Some(Change { status: b'A', .. }) => None,
            _ => Some(path.to_owned()),
        }
    }
}

/// The copyright of the repository's MIT work: its Git history, apart from commits that only change the `excluded` files, and every recorded contribution without an origin.
///
/// `excluded` are the files that come from another origin, by their current names. A commit is left out when it changed only such files, by the names they had then, which `git log --follow` finds through their renames, back to the commit that added each, or copied it from another file: a commit that changed one before it was renamed, or renamed it, does not count, while one that changed the file it was copied from, or an earlier file of the same name, still does. They are under another license, whose authors are not holders of the MIT License's copyright for them; the origin's contributions are listed in its own license file. A contribution without an origin is MIT work, even in such a file, such as MIT code ported into it from a third project, so it is listed here, with the MIT License's permission notice, which its license requires copies to keep.
pub(crate) fn repository(
    root: &Path,
    history: &History,
    contributors: &Contributors,
    excluded: &BTreeSet<String>,
) -> Result<Vec<Copyright>> {
    let skipped = origin_only_revisions(root, history, excluded, "git")?;
    let mut years = collect_with_git(
        root,
        None,
        history.start(),
        contributors.history_end(),
        &skipped,
        "git",
    )?;
    if let Some(squash) = &history.squash {
        // As `git log -- .` lists only commits that change something, and the origin-only ones are left out.
        let origin_only = squash
            .changes
            .iter()
            .all(|change| excluded.iter().any(|path| change.path == path.as_bytes()));
        if !origin_only {
            for author in &squash.authors {
                years.add(author, squash.year);
            }
        }
    }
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
///
/// For a squash merge, the squash commit counts when it changes the file, and the history before it is that of the name the file had at the merge base, which a rename in it gives.
pub(crate) fn history(root: &Path, history: &History, path: &Path) -> Result<Vec<Copyright>> {
    history_with_git(root, history, path, "git")
}

fn history_with_git(
    root: &Path,
    history: &History,
    path: &Path,
    executable: &str,
) -> Result<Vec<Copyright>> {
    let Some(squash) = &history.squash else {
        return Ok(
            collect_with_git(root, Some(path), None, None, &HashSet::new(), executable)?
                .into_copyrights(),
        );
    };
    let name = path.to_string_lossy();
    // The name it had at the merge base, from which `git log --follow` will go on past the squash commit's rename; a file it adds may still have an earlier file of the same name.
    let earlier = match squash.change(&name) {
        Some(Change {
            from: Some(from), ..
        }) => PathBuf::from(String::from_utf8_lossy(from).into_owned()),
        _ => path.to_owned(),
    };
    let mut years = collect_with_git(
        root,
        Some(&earlier),
        Some(&squash.base),
        None,
        &HashSet::new(),
        executable,
    )?;
    if squash.change(&name).is_some() {
        for author in &squash.authors {
            years.add(author, squash.year);
        }
    }
    Ok(years.into_copyrights())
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

/// Each commit's hash, its author's name and email as the mailmap gives them, its author date as seconds since the Unix epoch, whose year is taken in UTC, so that it does not depend on the author's time zone, and the values of its `Co-authored-by` trailers, each unfolded onto one line, separated by `\x01`.
const LOG_FORMAT: &str = "--format=%H%x00%aN%x00%aE%x00%at%x00%(trailers:key=Co-authored-by,valueonly,unfold,separator=%x01)";

/// The years of the authors and co-authors of the commits on `path`, or on the whole repository, from `start`, or HEAD, apart from `history_end` and its ancestors, the Git history imported from an origin, which `Contributors` has checked HEAD has.
fn collect_with_git(
    root: &Path,
    path: Option<&Path>,
    start: Option<&str>,
    history_end: Option<&str>,
    skipped: &HashSet<String>,
    executable: &str,
) -> Result<Years> {
    let ignored = ignored_revisions(root)?;
    let mut command = git_command(root, executable);
    command.args(["log", LOG_FORMAT]);
    if path.is_some() {
        command.arg("--follow");
    }
    if start.is_some() || history_end.is_some() {
        command.arg(start.unwrap_or("HEAD"));
    }
    if let Some(history_end) = history_end {
        command.arg(format!("^{history_end}"));
    }
    command
        .arg("--")
        .arg(path.unwrap_or_else(|| Path::new(".")));

    let output = command.output()?;
    ensure_success(&output.status, &output.stderr, "git log")?;

    let output = String::from_utf8_lossy(&output.stdout);
    let commits: Vec<Commit<'_>> = commits(&output)
        .into_iter()
        .filter(|commit| {
            !skipped.contains(commit.revision)
                && !ignored
                    .iter()
                    .any(|ignored_revision| commit.revision.starts_with(ignored_revision))
        })
        .collect();
    let mut years = Years::default();
    for (author, year) in credited(root, &commits, executable)? {
        years.add(&author, year);
    }
    Ok(years)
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

/// A commit that `LOG_FORMAT` lists: its hash, its author's name and email, the year of its author date in UTC, and the values of its `Co-authored-by` trailers.
#[derive(Debug, Eq, PartialEq)]
struct Commit<'a> {
    revision: &'a str,
    author: &'a str,
    email: &'a str,
    year: u16,
    co_authors: Vec<&'a str>,
}

/// The commits of `git log` output in `LOG_FORMAT`, leaving out records without an author or a valid date.
fn commits(output: &str) -> Vec<Commit<'_>> {
    output
        .lines()
        .filter_map(|record| {
            let mut fields = record.split('\0');
            let revision = fields.next().unwrap_or_default();
            let author = fields.next()?;
            let email = fields.next()?;
            let year = utc_year(fields.next()?.parse().ok()?)?;
            let co_authors = fields
                .next()
                .unwrap_or_default()
                .split('\x01')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .collect();
            Some(Commit {
                revision,
                author,
                email,
                year,
                co_authors,
            })
        })
        .collect()
}

/// Each author and co-author of the `commits`, with the commit's year, apart from those `identity::is_credited` leaves out: empty names, bots, and AI coding agents, by their emails. Co-authors are mapped through the mailmap, as `%aN` and `%aE` map authors: a `Co-authored-by` trailer gives a contact, `Name <email>`, as GitHub writes it; one without an email gives a name, kept as it is.
fn credited(root: &Path, commits: &[Commit<'_>], executable: &str) -> Result<Vec<(String, u16)>> {
    let contacts: BTreeSet<String> = commits
        .iter()
        .flat_map(|commit| commit.co_authors.iter())
        .filter(|value| co_author_name(value).1)
        .map(|value| (*value).to_owned())
        .collect();
    let mapped = crate::contributors::mailmap(root, executable, &contacts)?;
    let mut credited = Vec::new();
    for commit in commits {
        credited.push((commit.author, Some(commit.email), commit.year));
        for value in &commit.co_authors {
            credited.push(match co_author_name(value) {
                (_, true) => {
                    let (name, email) = &mapped[*value];
                    (name.as_str(), Some(email.as_str()), commit.year)
                }
                (name, false) => (name, None, commit.year),
            });
        }
    }
    Ok(credited
        .into_iter()
        .filter(|(name, email, _)| crate::identity::is_credited(name, *email))
        .map(|(name, _, year)| (name.to_owned(), year))
        .collect())
}

/// The name a `Co-authored-by` value gives, before any `<`, and whether it is a contact, `Name <email>`, that the mailmap can map.
fn co_author_name(value: &str) -> (&str, bool) {
    let name = value.split('<').next().unwrap_or_default().trim();
    (
        name,
        !name.is_empty() && value.contains('<') && value.ends_with('>'),
    )
}

/// The year in UTC, in the proleptic Gregorian calendar, of a time in seconds since the Unix epoch, or `None` outside the years a `u16` holds.
fn utc_year(seconds: i64) -> Option<u16> {
    // Howard Hinnant's `civil_from_days`, counting from 0000-03-01, so that a leap day ends its year.
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // Months from March, so that January and February, from 10, belong to the next year.
    let month = (5 * day_of_year + 2) / 153;
    let year = era * 400 + year_of_era + i64::from(month >= 10);
    u16::try_from(year).ok()
}

/// A change that `--name-status -z` lists: its status letter, its path, and, for a rename or copy, the path it came from.
#[derive(Clone, Debug, Eq, PartialEq)]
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
    history: &History,
    excluded: &BTreeSet<String>,
    executable: &str,
) -> Result<HashSet<String>> {
    let lineage = origin_lineage(root, history, excluded, executable)?;
    lineage_only_revisions(root, &lineage, executable)
}

/// Each commit in the history of some origin files, with the paths it could change that are theirs: the name each had then, and whether only its deletion is theirs, as for the old name of a rename.
type Lineage = BTreeMap<String, Vec<(Vec<u8>, bool)>>;

/// The paths each commit changed in the history of the `excluded` files, by the names they had in it, as `git log --follow` follows them: for a rename, the new name, and the old one as a deletion.
///
/// A file's history ends at the commit that added it, or copied it from another file, whose earlier history is that file's, as is that of an earlier file of the same name, which `--follow` would go on to.
///
/// For a squash merge, the history before the squash commit is that of the name each file had at the merge base, and ends at the squash commit for one it adds.
fn origin_lineage(
    root: &Path,
    history: &History,
    excluded: &BTreeSet<String>,
    executable: &str,
) -> Result<Lineage> {
    let mut lineage = Lineage::new();
    for path in excluded {
        let path = match &history.squash {
            Some(squash) => match squash.base_name(path) {
                Some(path) => path,
                None => continue,
            },
            None => path.clone(),
        };
        let output = git_command(root, executable)
            .args(["log", "--follow", "--name-status", "-z", "--format=%x01%H"])
            .args(history.start())
            .arg("--")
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

/// The output of a Git command in `root`, failing, with its error, when it does.
fn git_output(root: &Path, executable: &str, arguments: &[&str]) -> Result<Vec<u8>> {
    let output = git_command(root, executable).args(arguments).output()?;
    ensure_success(
        &output.status,
        &output.stderr,
        &format!("git {}", arguments[0]),
    )?;
    Ok(output.stdout)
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
            &History::commits(),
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

        let copyrights = history(
            repository.root(),
            &History::commits(),
            Path::new("src/new.rs"),
        )
        .unwrap();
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
        assert!(
            repository(
                directory.path(),
                &History::commits(),
                &Contributors::default(),
                &BTreeSet::new()
            )
            .is_err()
        );
        assert!(rust_files(directory.path()).is_err());
        assert!(rust_files_with_git(directory.path(), "missing-git-for-test").is_err());
        assert!(tracked_files(directory.path()).is_err());
        assert!(
            history(
                directory.path(),
                &History::commits(),
                Path::new("src/lib.rs")
            )
            .is_err()
        );
        assert!(tracked_files_with_git(directory.path(), "missing-git-for-test").is_err());
        // Outside a repository, `git log` fails, and so does following an excluded file's history.
        let excluded = BTreeSet::from(["src/lib.rs".to_owned()]);
        assert!(origin_lineage(directory.path(), &History::commits(), &excluded, "git").is_err());
        assert!(
            origin_lineage(
                directory.path(),
                &History::commits(),
                &excluded,
                "missing-git-for-test"
            )
            .is_err()
        );
        let lineage = Lineage::from([("0".repeat(40), Vec::new())]);
        assert!(lineage_only_revisions(directory.path(), &lineage, "git").is_err());
        assert!(
            lineage_only_revisions(directory.path(), &lineage, "missing-git-for-test").is_err()
        );
        assert!(
            repository(
                directory.path(),
                &History::commits(),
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
                &History::commits(),
                &Contributors::default(),
                &BTreeSet::new()
            )
            .is_err()
        );
    }

    #[test]
    fn reads_commits_with_their_utc_years_and_co_authors_and_credits_people_only() {
        let output = concat!(
            "short record\n",
            "missing-email\0Alice\n",
            "missing-date\0Alice\0alice@example.com\n",
            "bad-date\0Bob\0bob@example.com\0soon\n",
            "out-of-range\0Bob\0bob@example.com\0-99999999999\n",
            "empty-author\0\0\01577836800\n",
            "bot-revision\0builder[bot]\0builder@example.com\01609459200\0Carol <carol@example.com>\n",
            "agent-revision\0Claude\0noreply@anthropic.com\01609459200\0Frank <frank@example.com>\x01Claude <noreply@anthropic.com>\n",
            "accepted-revision\0Dana\0dana@example.com\01640995200\0Erin\x01 \x01helper[bot] <bot@example.com>\x01<only@example.com>\x01Erin \n",
        );
        let commits = commits(output);
        assert_eq!(
            commits,
            [
                Commit {
                    revision: "empty-author",
                    author: "",
                    email: "",
                    year: 2020,
                    co_authors: Vec::new(),
                },
                Commit {
                    revision: "bot-revision",
                    author: "builder[bot]",
                    email: "builder@example.com",
                    year: 2021,
                    co_authors: vec!["Carol <carol@example.com>"],
                },
                Commit {
                    revision: "agent-revision",
                    author: "Claude",
                    email: "noreply@anthropic.com",
                    year: 2021,
                    co_authors: vec![
                        "Frank <frank@example.com>",
                        "Claude <noreply@anthropic.com>"
                    ],
                },
                Commit {
                    revision: "accepted-revision",
                    author: "Dana",
                    email: "dana@example.com",
                    year: 2022,
                    co_authors: vec![
                        "Erin",
                        "helper[bot] <bot@example.com>",
                        "<only@example.com>",
                        "Erin"
                    ],
                },
            ]
        );

        // A bot's or an agent's co-author is a person, and a name without an email is kept as it is; bots, agents, by their emails, empty names, and an email alone are not.
        let repository = GitRepository::new();
        assert_eq!(
            credited(repository.root(), &commits, "git").unwrap(),
            [
                ("Carol".to_owned(), 2021),
                ("Frank".to_owned(), 2021),
                ("Dana".to_owned(), 2022),
                ("Erin".to_owned(), 2022),
                ("Erin".to_owned(), 2022),
            ]
        );
        // The mailmap is only consulted for contacts.
        assert!(credited(repository.root(), &commits, "missing-git-for-test").is_err());
        assert!(credited(repository.root(), &commits[..1], "missing-git-for-test").is_ok());
    }

    #[test]
    fn takes_years_in_utc() {
        for (seconds, year) in [
            (0, Some(1970)),
            (-1, Some(1969)),
            // 2024-02-29T12:00:00Z, a leap day, which ends a year counted from March.
            (1_709_208_000, Some(2024)),
            // 2025-12-31T23:59:59Z and the next second.
            (1_767_225_599, Some(2025)),
            (1_767_225_600, Some(2026)),
            (-62_167_219_200, Some(0)),
            (-62_167_219_201, None),
            (i64::MAX / 2, None),
        ] {
            assert_eq!(utc_year(seconds), year, "{seconds}");
        }

        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn first() {}\n");
        // 2027-01-01 in New Zealand, and 2026-12-31 in UTC.
        commit(
            &repository,
            "Samuel",
            "samuel@example.com",
            "2027-01-01T10:00:00+13:00",
        );
        repository.write("src/lib.rs", "pub fn second() {}\n");
        // 2026-12-31 in Arizona, and 2027-01-01 in UTC.
        commit(
            &repository,
            "Elijah",
            "elijah@example.com",
            "2026-12-31T20:00:00-07:00",
        );
        assert_eq!(
            statements_of(
                history(
                    repository.root(),
                    &History::commits(),
                    Path::new("src/lib.rs")
                )
                .unwrap()
            ),
            ["Copyright, 2026, by Samuel.", "Copyright, 2027, by Elijah."]
        );
    }

    #[test]
    fn credits_co_authors_through_the_mailmap_for_the_files_their_commits_change() {
        let repository = GitRepository::new();
        repository.write(
            ".mailmap",
            "Bob <bob@example.com> <bob-old@example.com>\nAgent[bot] <agent@example.com>\n",
        );
        repository.write("src/a.rs", "pub fn a() {}\n");
        repository.write("src/b.rs", "pub fn b() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        repository.write("src/a.rs", "pub fn changed() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2021-01-02T03:04:05+00:00",
            "Change a.\n\nCo-authored-by: Bob Old <bob-old@example.com>\nco-authored-by: Carol\n  Smith <carol@example.com>\nCo-authored-by: Agent Model 1 <agent@example.com>\nCo-authored-by: dependabot[bot] <bot@example.com>\nSigned-off-by: Dana <dana@example.com>",
        );
        repository.write("src/b.rs", "pub fn ignored() {}\n");
        let ignored = repository.commit(
            "Alice",
            "alice@example.com",
            "2022-01-02T03:04:05+00:00",
            "Reformat.\n\nCo-authored-by: Erin <erin@example.com>",
        );
        repository.write(".git-blame-ignore-revs", format!("{ignored}\n"));
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2022-01-02T03:04:05+00:00",
        );

        let file = |path: &str| {
            statements_of(history(repository.root(), &History::commits(), Path::new(path)).unwrap())
        };
        assert_eq!(
            file("src/a.rs"),
            [
                "Copyright, 2020-2021, by Alice.",
                "Copyright, 2021, by Bob.",
                "Copyright, 2021, by Carol Smith."
            ]
        );
        assert_eq!(file("src/b.rs"), ["Copyright, 2020, by Alice."]);
        assert_eq!(
            statements_of(
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &Contributors::default(),
                    &BTreeSet::new()
                )
                .unwrap()
            ),
            [
                "Copyright, 2020-2022, by Alice.",
                "Copyright, 2021, by Bob.",
                "Copyright, 2021, by Carol Smith."
            ]
        );
    }

    #[test]
    fn skips_ai_agents_by_their_emails_after_the_mailmap() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn first() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        // An agent as a co-author, beside a person whose GitHub address is a `users.noreply.github.com` one.
        repository.write("src/lib.rs", "pub fn second() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2021-01-02T03:04:05+00:00",
            "Change.\n\nCo-authored-by: Claude Opus 5.5 <noreply@anthropic.com>\nCo-authored-by: Aider <aider@aider.chat >\nCo-authored-by: Bob <12345+bob@users.noreply.github.com>\nCo-authored-by: Devin AI <158243242+devin-ai-integration[bot]@users.noreply.github.com>",
        );
        // An agent as the author, whose co-author is a person.
        repository.write("src/lib.rs", "pub fn third() {}\n");
        repository.commit(
            "Cursor Agent",
            "cursoragent@cursor.com",
            "2022-01-02T03:04:05+00:00",
            "Change.\n\nCo-authored-by: Carol <carol@example.com>",
        );
        // A person named as an agent is, with their own email, a person.
        repository.write("src/lib.rs", "pub fn fourth() {}\n");
        repository.commit(
            "Claude",
            "claude@example.com",
            "2023-01-02T03:04:05+00:00",
            "Change.\n\nCo-authored-by: Codex <codex@example.com>",
        );
        let file = || {
            statements_of(
                history(
                    repository.root(),
                    &History::commits(),
                    Path::new("src/lib.rs"),
                )
                .unwrap(),
            )
        };
        assert_eq!(
            file(),
            [
                "Copyright, 2020-2021, by Alice.",
                "Copyright, 2021, by Bob.",
                "Copyright, 2022, by Carol.",
                "Copyright, 2023, by Claude.",
                "Copyright, 2023, by Codex."
            ]
        );

        // The emails are matched after the mailmap: a repository that maps an agent's to another address credits it, and one that maps a person's to an agent's does not.
        repository.write(
            ".mailmap",
            "Claude Agent <claude-agent@example.com> <noreply@anthropic.com>\nCodex <noreply@openai.com> <codex@example.com>\n",
        );
        assert_eq!(
            file(),
            [
                "Copyright, 2020-2021, by Alice.",
                "Copyright, 2021, by Bob.",
                "Copyright, 2021, by Claude Agent.",
                "Copyright, 2022, by Carol.",
                "Copyright, 2023, by Claude."
            ]
        );
    }

    #[test]
    fn merges_recorded_contributions_with_a_files_history() {
        let file = |root: &Path, path: &Path, contributors: &Contributors| {
            let mut copyrights = history(root, &History::commits(), path).unwrap();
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
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &contributors,
                    &BTreeSet::new()
                )
                .unwrap()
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
            statements_of(
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &contributors,
                    &excluded
                )
                .unwrap()
            ),
            ["Copyright, 2021, by Carol."]
        );
        // The origin's files keep the authors of their history.
        assert_eq!(
            statements_of(
                super::history(
                    repository.root(),
                    &History::commits(),
                    Path::new("src/ported.rs")
                )
                .unwrap()
            ),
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
            statements_of(
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &contributors,
                    &excluded
                )
                .unwrap()
            ),
            [
                "Copyright, 2021, by Carol.",
                "Copyright, 2022, by Dave.",
                "Copyright, 2023, by Erin."
            ]
        );

        // A history that another repository does not have fails there.
        let other = GitRepository::new();
        assert!(
            super::repository(
                other.root(),
                &History::commits(),
                &contributors,
                &BTreeSet::new()
            )
            .is_err()
        );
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
            statements(
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &contributors,
                    &excluded
                )
                .unwrap()
            ),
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
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &contributors,
                    &BTreeSet::new()
                )
                .unwrap()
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
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &Contributors::default(),
                    &excluded
                )
                .unwrap()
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
        let lineage =
            origin_lineage(repository.root(), &History::commits(), &excluded, "git").unwrap();
        assert_eq!(lineage.len(), 2, "{lineage:?}");
        assert_eq!(
            statements_of(
                super::repository(
                    repository.root(),
                    &History::commits(),
                    &Contributors::default(),
                    &excluded
                )
                .unwrap()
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

    /// Merge `branch` into the current branch with a merge commit by `author` at `date`.
    fn merge_branch(repository: &GitRepository, branch: &str, author: &str, date: &str) {
        let name = format!("user.name={author}");
        let email = format!("user.email={}@example.com", author.to_lowercase());
        assert_success(
            &std::process::Command::new("git")
                .current_dir(repository.root())
                .args(["-c", &name, "-c", &email, "-c", "commit.gpgsign=false"])
                .args(["merge", "--quiet", "--no-ff", "--no-edit", branch])
                .env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_DATE", date)
                .output()
                .unwrap(),
        );
    }

    /// 2030-01-01T00:00:00Z.
    const NOW: i64 = 1_893_456_000;

    /// A text long enough for Git to find it renamed after a small change.
    fn text(name: &str) -> String {
        (1..=40).map(|line| format!("// {name} {line}\n")).collect()
    }

    #[test]
    fn a_squash_history_is_the_one_a_squash_merge_gives() {
        let repository = GitRepository::new();
        repository.write("src/a.rs", text("a"));
        repository.write("src/b.rs", text("b"));
        repository.write("src/c.rs", text("c"));
        repository.write("src/e.rs", text("e"));
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["branch", "target"]));
        assert_success(&repository.git(&["checkout", "--quiet", "-b", "feature"]));
        repository.write("src/a.rs", format!("{}// changed\n", text("a")));
        repository.commit(
            "Bob",
            "bob@example.com",
            "2021-01-02T03:04:05+00:00",
            "Change a.\n\nCo-authored-by: Dana <dana@example.com>",
        );
        assert_success(&repository.git(&["mv", "src/c.rs", "src/d.rs"]));
        // A change that a later commit undoes is not part of the squash commit.
        repository.write("src/e.rs", "pub fn changed() {}\n");
        commit(
            &repository,
            "Carol",
            "carol@example.com",
            "2022-01-02T03:04:05+00:00",
        );
        repository.write("src/e.rs", text("e"));
        commit(
            &repository,
            "Carol",
            "carol@example.com",
            "2022-02-02T03:04:05+00:00",
        );
        // The target branch moves on, and the pull request merges it in: the merge base is then its tip, and its change to `b.rs` is not the pull request's.
        assert_success(&repository.git(&["checkout", "--quiet", "target"]));
        repository.write("src/b.rs", format!("{}// changed\n", text("b")));
        commit(
            &repository,
            "Erin",
            "erin@example.com",
            "2023-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["checkout", "--quiet", "feature"]));
        merge_branch(&repository, "target", "Bob", "2024-01-02T03:04:05+00:00");

        let squash = History::squash_with_git(repository.root(), "target", NOW, "git").unwrap();
        let state = |history: &History| {
            let mut files: Vec<_> = ["src/a.rs", "src/b.rs", "src/d.rs", "src/e.rs"]
                .into_iter()
                .map(|path| {
                    statements_of(
                        super::history(repository.root(), history, Path::new(path)).unwrap(),
                    )
                })
                .collect();
            files.push(statements_of(
                super::repository(
                    repository.root(),
                    history,
                    &Contributors::default(),
                    &BTreeSet::new(),
                )
                .unwrap(),
            ));
            files
        };
        let squashed = state(&squash);
        let everyone = [
            "Copyright, 2020, by Alice.",
            "Copyright, 2030, by Bob.",
            "Copyright, 2030, by Carol.",
            "Copyright, 2030, by Dana.",
        ];
        assert_eq!(
            squashed,
            [
                everyone.to_vec(),
                vec!["Copyright, 2020, by Alice.", "Copyright, 2023, by Erin."],
                everyone.to_vec(),
                vec!["Copyright, 2020, by Alice."],
                vec![
                    "Copyright, 2020, by Alice.",
                    "Copyright, 2023, by Erin.",
                    "Copyright, 2030, by Bob.",
                    "Copyright, 2030, by Carol.",
                    "Copyright, 2030, by Dana.",
                ],
            ]
        );

        // Squash-merge it, as GitHub does: by one of its authors, crediting the others as co-authors.
        assert_success(&repository.git(&["checkout", "--quiet", "target"]));
        assert_success(&repository.git(&["merge", "--quiet", "--squash", "feature"]));
        repository.commit(
            "Carol",
            "carol@example.com",
            "2030-01-01T00:00:00+00:00",
            "Squash.\n\nCo-authored-by: Bob <bob@example.com>\nCo-authored-by: Dana <dana@example.com>",
        );
        assert_eq!(state(&History::commits()), squashed);
    }

    #[test]
    fn a_squash_history_follows_origin_files_by_their_names_at_the_merge_base() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        repository.write("src/ported.rs", text("ported"));
        repository.write("src/old.rs", text("old"));
        commit(
            &repository,
            "Porter",
            "porter@example.com",
            "2021-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["branch", "target"]));
        assert_success(&repository.git(&["checkout", "--quiet", "-b", "feature"]));
        assert_success(&repository.git(&["mv", "src/old.rs", "src/new.rs"]));
        repository.write("src/added.rs", text("added"));
        commit(
            &repository,
            "Bob",
            "bob@example.com",
            "2022-01-02T03:04:05+00:00",
        );

        let excluded =
            BTreeSet::from(["src/ported.rs", "src/new.rs", "src/added.rs"].map(str::to_owned));
        let mut squash = History::squash_with_git(repository.root(), "target", NOW, "git").unwrap();
        let license = |history: &History| {
            statements_of(
                super::repository(
                    repository.root(),
                    history,
                    &Contributors::default(),
                    &excluded,
                )
                .unwrap(),
            )
        };
        // Porter's commit changed only origin files, by their names at the merge base, and the squash commit changes only origin files.
        assert_eq!(license(&squash), ["Copyright, 2020, by Alice."]);
        assert_eq!(
            statements_of(history(repository.root(), &squash, Path::new("src/new.rs")).unwrap()),
            ["Copyright, 2021, by Porter.", "Copyright, 2030, by Bob."]
        );
        assert_eq!(
            statements_of(history(repository.root(), &squash, Path::new("src/ported.rs")).unwrap()),
            ["Copyright, 2021, by Porter."]
        );
        // The squash commit changes a file that is not an origin's, such as one the update writes, so it counts.
        assert!(!squash.touch(["src/new.rs"]));
        assert!(squash.touch(["src/new.rs", "license.md"]));
        assert_eq!(
            license(&squash),
            ["Copyright, 2020, by Alice.", "Copyright, 2030, by Bob."]
        );

        let mut commits = History::commits();
        assert!(!commits.touch(["license.md"]));
        assert!(!commits.is_squash());
        assert!(squash.is_squash());
        // HEAD's own history counts Bob's commit, which changed only origin files, by their names then, when it was made.
        assert_eq!(license(&commits), ["Copyright, 2020, by Alice."]);
    }

    #[test]
    fn a_squash_history_needs_the_branch_and_a_merge_base() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        let error = History::squash_with_git(repository.root(), "origin/main", NOW, "git")
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            "the license check of a squash merge onto `origin/main` needs that branch, but it names no commit here; fetch it, or check out with `fetch-depth: 0` in GitHub Actions, which fetches every branch"
        );
        assert!(
            History::squash_with_git(repository.root(), "--all", NOW, "git")
                .unwrap_err()
                .to_string()
                .contains("names no commit")
        );

        // An unrelated history has no merge base.
        assert_success(&repository.git(&["branch", "--move", "trunk"]));
        assert_success(&repository.git(&["checkout", "--quiet", "--orphan", "other"]));
        commit(
            &repository,
            "Bob",
            "bob@example.com",
            "2021-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["checkout", "--quiet", "trunk"]));
        assert!(
            History::squash_with_git(repository.root(), "other", NOW, "git")
                .unwrap_err()
                .to_string()
                .starts_with("git merge-base failed")
        );

        // The squash of nothing changes nothing, and counts no one.
        let squash = History::squash_with_git(repository.root(), "HEAD", NOW, "git").unwrap();
        assert_eq!(
            statements_of(
                super::repository(
                    repository.root(),
                    &squash,
                    &Contributors::default(),
                    &BTreeSet::new()
                )
                .unwrap()
            ),
            ["Copyright, 2020, by Alice."]
        );
        assert!(
            history_with_git(
                repository.root(),
                &squash,
                Path::new("src/lib.rs"),
                "missing-git-for-test"
            )
            .is_err()
        );
    }

    #[test]
    fn a_squash_history_refuses_to_replace_imported_history() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        let base = commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["branch", "target"]));
        repository.write("src/ported.rs", "pub fn ported() {}\n");
        let imported = commit(
            &repository,
            "Upstream",
            "upstream@example.com",
            "2021-01-02T03:04:05+00:00",
        );
        let squash = History::squash_with_git(repository.root(), "target", NOW, "git").unwrap();
        let error = squash
            .check_history_end(repository.root(), Some(&imported))
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            format!(
                "this branch brings in the Git history that `.contributors.toml` gives as an origin's `history`, {imported}, which a squash merge would leave out of the branch it merges onto; merge it with a merge commit, and check it with `license:check --keep-commits`"
            )
        );
        // History that the merge base has already, or none, is the branch's, whatever the squash commit does.
        assert!(
            squash
                .check_history_end(repository.root(), Some(&base))
                .is_ok()
        );
        assert!(squash.check_history_end(repository.root(), None).is_ok());
        assert!(
            History::commits()
                .check_history_end(repository.root(), Some(&imported))
                .is_ok()
        );
        assert!(
            squash
                .check_history_end_with_git(repository.root(), Some(&base), "missing-git-for-test")
                .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_squash_history_reports_failing_git_commands() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        commit(
            &repository,
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
        );
        assert_success(&repository.git(&["branch", "target"]));
        repository.write("src/lib.rs", "pub fn changed() {}\n");
        repository.commit(
            "Bob",
            "bob@example.com",
            "2021-01-02T03:04:05+00:00",
            "Change.\n\nCo-authored-by: Carol <carol@example.com>",
        );
        let directory = tempfile::tempdir().unwrap();
        assert!(git_output(repository.root(), "missing-git-for-test", &["status"]).is_err());
        for command in ["merge-base", "log", "check-mailmap", "diff"] {
            let git = directory.path().join(format!("git-failing-{command}"));
            crate::test_support::write_script(
                &git,
                &format!(
                    "#!/bin/sh\nif [ \"$1\" = {command} ]; then echo injected >&2; exit 1; fi\nexec git \"$@\"\n"
                ),
            );
            let error =
                History::squash_with_git(repository.root(), "target", NOW, git.to_str().unwrap())
                    .unwrap_err()
                    .to_string();
            assert!(error.contains(&format!("git {command} failed")), "{error}");
        }
        // Co-authors are mapped for a file's history too.
        let git = directory.path().join("git-failing-check-mailmap");
        let error = collect_with_git(
            repository.root(),
            Some(Path::new("src/lib.rs")),
            None,
            None,
            &HashSet::new(),
            git.to_str().unwrap(),
        )
        .err()
        .unwrap()
        .to_string();
        assert!(error.contains("git check-mailmap failed"), "{error}");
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
