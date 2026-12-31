// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Contributions recorded outside the repository's Git history, from `.contributors.toml`.

use crate::licenses::{self, License};
use bake::{Error, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path};
use std::process::{Command, Output, Stdio};
use toml_edit::{DocumentMut, Item, Table, Value};

const FILE_NAME: &str = ".contributors.toml";

/// One contribution: an author's work in a year, on the files it names or, naming none, on the repository as a whole.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Contribution {
    paths: Vec<String>,
    author: String,
    year: u16,
    origin: Option<Origin>,
}

/// Where the files a contribution names come from, and the license they are released under there and here, instead of the MIT License.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Origin {
    pub(crate) name: String,
    pub(crate) license: &'static License,
}

impl Contribution {
    pub(crate) fn author(&self) -> &str {
        &self.author
    }

    pub(crate) fn year(&self) -> u16 {
        self.year
    }

    /// The files the contribution names, relative to the repository root, as `git ls-files` writes them; empty for a contribution to the repository as a whole.
    pub(crate) fn paths(&self) -> impl Iterator<Item = String> + '_ {
        self.paths.iter().map(|path| clean(path))
    }

    pub(crate) fn origin(&self) -> Option<&Origin> {
        self.origin.as_ref()
    }

    fn applies_to(&self, path: &Path) -> bool {
        let path = normalized(path);
        self.paths
            .iter()
            .any(|own| normalized(Path::new(own)) == path)
    }
}

/// The contributions a repository records outside its Git history, and the commit that ends the Git history it imported from an origin, if one does. Empty when it has no `.contributors.toml`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Contributors {
    contributions: Vec<Contribution>,
    history_end: Option<String>,
}

impl Contributors {
    /// Load `.contributors.toml` from the repository root, mapping authors through the repository's `.mailmap` and skipping bots and AI coding agents, as for Git authors.
    pub(crate) fn load(root: &Path) -> Result<Self> {
        Self::load_with_git(root, "git")
    }

    fn load_with_git(root: &Path, executable: &str) -> Result<Self> {
        let path = root.join(FILE_NAME);
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(Error::new(format!("{FILE_NAME}: {error}"))),
        };
        let entries =
            parse(&contents).map_err(|error| Error::new(format!("{FILE_NAME}: {error}")))?;
        check_paths(root, executable, &entries)?;
        // The imported history is the repository's, whoever the contribution that gives it is by, so a bot's contribution, skipped below, keeps it.
        let history_end = entries
            .iter()
            .enumerate()
            .find_map(|(index, entry)| Some((index, entry.history.as_deref()?)));
        if let Some((index, commit)) = history_end {
            check_history_end(root, executable, index, commit)?;
        }
        let history_end = history_end.map(|(_, commit)| commit.to_owned());
        let names = mailmap_names(root, executable, &entries)?;
        Ok(Self {
            contributions: entries
                .into_iter()
                .zip(names)
                .filter(|(_, (author, email))| {
                    crate::identity::is_credited(author, email.as_deref())
                })
                .map(|(entry, (author, _))| Contribution {
                    paths: entry.paths,
                    author,
                    year: entry.year,
                    origin: entry.origin,
                })
                .collect(),
            history_end,
        })
    }

    /// Every contribution.
    pub(crate) fn repository(&self) -> impl Iterator<Item = &Contribution> {
        self.contributions.iter()
    }

    /// The commit, by its full object name, that ends the Git history the repository imported from an origin, which `history` gives: it and its ancestors are the origin's work.
    pub(crate) fn history_end(&self) -> Option<&str> {
        self.history_end.as_deref()
    }

    /// The contributions that name `path`, relative to the repository root.
    pub(crate) fn file<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = &'a Contribution> {
        self.contributions
            .iter()
            .filter(move |contribution| contribution.applies_to(path))
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Entry {
    paths: Vec<String>,
    name: String,
    email: Option<String>,
    year: u16,
    origin: Option<Origin>,
    history: Option<String>,
}

fn parse(contents: &str) -> std::result::Result<Vec<Entry>, String> {
    let document = contents
        .parse::<DocumentMut>()
        .map_err(|error| error.to_string())?;
    let table = document.as_table();
    if let Some(key) = table
        .iter()
        .map(|(key, _)| key)
        .find(|key| *key != "contribution")
    {
        return Err(format!(
            "unknown key `{key}`; expected `[[contribution]]` entries"
        ));
    }
    let Some(item) = table.get("contribution") else {
        return Ok(Vec::new());
    };
    // `[[contribution]]` tables, or the equivalent inline array of inline tables.
    let contributions: Vec<Table> = match item {
        Item::ArrayOfTables(tables) => tables.iter().cloned().collect(),
        Item::Value(Value::Array(array)) => array
            .iter()
            .map(|value| match value {
                Value::InlineTable(table) => Ok(table.clone().into_table()),
                _ => Err("`contribution` entries must be tables".to_owned()),
            })
            .collect::<std::result::Result<_, _>>()?,
        _ => {
            return Err(
                "`contribution` must be an array of tables, written `[[contribution]]`".to_owned(),
            );
        }
    };
    let entries = contributions
        .iter()
        .enumerate()
        .map(|(index, table)| {
            entry(table).map_err(|error| format!("contribution {}: {error}", index + 1))
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    check_origins(&entries)?;
    check_histories(&entries)?;
    Ok(entries)
}

/// The repository has one Git history, so one contribution at most can say where the part it imported from an origin ends.
fn check_histories(entries: &[Entry]) -> std::result::Result<(), String> {
    let mut histories = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.history.is_some())
        .map(|(index, _)| index + 1);
    if let (Some(first), Some(second)) = (histories.next(), histories.next()) {
        return Err(format!(
            "contribution {second}: `history` is given by contribution {first} already; it applies to the whole repository, so give it once, as the newest commit taken from the origin"
        ));
    }
    Ok(())
}

/// Every contribution from one origin must give it the same license, and a file can come from one origin only, so that each file has exactly one license.
fn check_origins(entries: &[Entry]) -> std::result::Result<(), String> {
    let mut licenses: HashMap<&str, (usize, &License)> = HashMap::new();
    let mut files: HashMap<String, (usize, &str)> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(origin) = &entry.origin else {
            continue;
        };
        let (first, license) = *licenses
            .entry(&origin.name)
            .or_insert((index, origin.license));
        if license != origin.license {
            return Err(format!(
                "contribution {}: origin `{}` has license `{}`, but contribution {} gives it `{}`",
                index + 1,
                origin.name,
                origin.license.identifier,
                first + 1,
                license.identifier,
            ));
        }
        for path in &entry.paths {
            let (first, name) = *files.entry(clean(path)).or_insert((index, &origin.name));
            if name != origin.name {
                return Err(format!(
                    "contribution {}: {path:?} comes from origin `{}`, but contribution {} says it comes from `{name}`; a file has one license, so it can come from only one origin",
                    index + 1,
                    origin.name,
                    first + 1,
                ));
            }
        }
    }
    Ok(())
}

fn entry(table: &Table) -> std::result::Result<Entry, String> {
    if let Some(key) = table.iter().map(|(key, _)| key).find(|key| {
        !matches!(
            *key,
            "path" | "paths" | "time" | "author" | "origin" | "license" | "history"
        )
    }) {
        return Err(format!("unknown key `{key}`"));
    }
    let paths = paths(table)?;
    let origin = origin(table, &paths)?;
    let history = optional_string(table.get("history"), "history")?;
    if let Some(history) = &history {
        if origin.is_none() {
            return Err("`history` needs the `origin` the history came from".to_owned());
        }
        if !is_object_name(history) {
            return Err(format!(
                "`history` {history:?} must be the full name of a commit, 40 lowercase hexadecimal digits, or 64 in a SHA-256 repository, as `git rev-parse` writes it"
            ));
        }
    }
    let year = match table.get("time").and_then(Item::as_value) {
        Some(Value::Datetime(time)) => {
            utc_year(time.value()).ok_or_else(|| "`time` must include a date".to_owned())?
        }
        Some(_) => return Err("`time` must be a TOML date or date-time".to_owned()),
        None => return Err("missing `time`".to_owned()),
    };
    let author = match table.get("author") {
        Some(Item::Table(author)) => author
            .iter()
            .map(|(key, item)| (key, item.as_value()))
            .collect::<Vec<_>>(),
        Some(Item::Value(Value::InlineTable(author))) => author
            .iter()
            .map(|(key, value)| (key, Some(value)))
            .collect(),
        Some(_) => return Err("`author` must be a table".to_owned()),
        None => return Err("missing `author`".to_owned()),
    };
    if let Some((key, _)) = author
        .iter()
        .find(|(key, _)| !matches!(*key, "name" | "email"))
    {
        return Err(format!("unknown author key `{key}`"));
    }
    let field = |name: &str| {
        author
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
    };
    let name = match field("name") {
        Some(Some(Value::String(name))) if !name.value().trim().is_empty() => {
            text(name.value(), "author.name")?
        }
        Some(_) => return Err("`author.name` must be a nonempty string".to_owned()),
        None => return Err("missing `author.name`".to_owned()),
    };
    let email = match field("email") {
        Some(Some(Value::String(email))) => Some(text(email.value(), "author.email")?),
        Some(_) => return Err("`author.email` must be a string".to_owned()),
        None => None,
    };
    Ok(Entry {
        paths,
        name,
        email,
        year,
        origin,
        history,
    })
}

/// The files a contribution names: one `path`, or a nonempty `paths` array with no path twice.
fn paths(table: &Table) -> std::result::Result<Vec<String>, String> {
    let path = optional_string(table.get("path"), "path")?;
    let Some(item) = table.get("paths") else {
        return Ok(path.into_iter().collect());
    };
    if path.is_some() {
        return Err("give one file as `path` or several as `paths`, not both".to_owned());
    }
    let Some(Value::Array(array)) = item.as_value() else {
        return Err("`paths` must be an array of strings".to_owned());
    };
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for value in array {
        let Value::String(path) = value else {
            return Err("`paths` must be an array of strings".to_owned());
        };
        let path = path.value().clone();
        if !seen.insert(clean(&path)) {
            return Err(format!("`paths` names {path:?} twice"));
        }
        paths.push(path);
    }
    if paths.is_empty() {
        return Err("`paths` must name at least one file".to_owned());
    }
    Ok(paths)
}

/// The contribution's `origin` and `license`, which come together and only on a contribution that names its files.
fn origin(table: &Table, paths: &[String]) -> std::result::Result<Option<Origin>, String> {
    let name = optional_string(table.get("origin"), "origin")?;
    let license = optional_string(table.get("license"), "license")?;
    let (name, license) = match (name, license) {
        (None, None) => return Ok(None),
        (Some(name), Some(license)) => (name, license),
        (Some(_), None) => {
            return Err("`origin` needs the `license` its files are released under".to_owned());
        }
        (None, Some(_)) => {
            return Err(
                "`license` needs the `origin` its files come from, which names their license file"
                    .to_owned(),
            );
        }
    };
    if !is_origin_name(&name) {
        return Err(format!(
            "`origin` {name:?} must be lowercase ASCII letters and digits, in words joined by single hyphens, such as \"autobahn\" or \"protocol-hpack\", as it names the file `license-<origin>.md`"
        ));
    }
    let license = match licenses::find(&license) {
        Some(license) if *license == licenses::MIT => {
            return Err(
                "`license = \"MIT\"` is the default; omit `license` and `origin` for MIT files"
                    .to_owned(),
            );
        }
        Some(license) => license,
        None => {
            return Err(format!(
                "unknown `license` {license:?}; expected the SPDX identifier {}",
                licenses::known()
            ));
        }
    };
    if paths.is_empty() {
        return Err(
            "a contribution with an `origin` must name its files with `path` or `paths`".to_owned(),
        );
    }
    Ok(Some(Origin { name, license }))
}

/// Whether `name` can name an origin: lowercase ASCII letters and digits, in words joined by single hyphens, so that `license-<name>.md` is a portable file name.
pub(crate) fn is_origin_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

// Names and emails end up in single-line comments and in `git check-mailmap`'s line-based output, so they may not contain control characters such as newlines. Surrounding whitespace is trimmed, as the mailmap does.
fn text(value: &str, key: &str) -> std::result::Result<String, String> {
    if value.chars().any(char::is_control) {
        return Err(format!("`{key}` must not contain control characters"));
    }
    Ok(value.trim().to_owned())
}

fn optional_string(item: Option<&Item>, key: &str) -> std::result::Result<Option<String>, String> {
    match item.map(Item::as_value) {
        None => Ok(None),
        Some(Some(Value::String(value))) => Ok(Some(value.value().clone())),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

/// The year of a TOML date or date-time in UTC, as commits are dated: one with an offset is moved to UTC, which can change its year on the first or last day of one, and a local date or date-time is taken as written. `None` for a time without a date.
fn utc_year(time: &toml_edit::Datetime) -> Option<u16> {
    let date = time.date?;
    let (Some(clock), Some(toml_edit::Offset::Custom { minutes: offset })) =
        (time.time, time.offset)
    else {
        return Some(date.year);
    };
    let minute = i32::from(clock.hour) * 60 + i32::from(clock.minute) - i32::from(offset);
    Some(match (date.month, date.day) {
        (1, 1) if minute < 0 => date.year.saturating_sub(1),
        (12, 31) if minute >= 24 * 60 => date.year.saturating_add(1),
        _ => date.year,
    })
}

/// The name and email the repository's mailmap gives each of the `contacts`, written `Name <email>`, from `git check-mailmap`, which applies Git's own rules, as `%aN` and `%aE` do for commit authors.
pub(crate) fn mailmap(
    root: &Path,
    executable: &str,
    contacts: &BTreeSet<String>,
) -> Result<BTreeMap<String, (String, String)>> {
    let mut mapped = BTreeMap::new();
    if contacts.is_empty() {
        return Ok(mapped);
    }
    let input: String = contacts
        .iter()
        .map(|contact| format!("{contact}\n"))
        .collect();
    let output = run_git(root, executable, &["check-mailmap", "--stdin"], &input)?;
    let lines: Vec<&str> = output.lines().collect();
    if lines.len() != contacts.len() {
        return Err(Error::new(format!(
            "git check-mailmap returned {} line(s) for {} contact(s)",
            lines.len(),
            contacts.len()
        )));
    }
    for (contact, line) in contacts.iter().zip(lines) {
        let (name, email) = line.rsplit_once(" <").map_or((line, ""), |(name, email)| {
            (name, email.strip_suffix('>').unwrap_or(email).trim())
        });
        mapped.insert(contact.clone(), (name.to_owned(), email.to_owned()));
    }
    Ok(mapped)
}

// Map each entry's author, by name and email, through the repository's mailmap. Entries without an email keep their name.
fn mailmap_names(
    root: &Path,
    executable: &str,
    entries: &[Entry],
) -> Result<Vec<(String, Option<String>)>> {
    let contacts: BTreeSet<String> = entries
        .iter()
        .filter_map(|entry| {
            entry
                .email
                .as_ref()
                .map(|email| contact(&entry.name, email))
        })
        .collect();
    let mapped = mailmap(root, executable, &contacts)?;
    Ok(entries
        .iter()
        .map(|entry| {
            entry
                .email
                .as_ref()
                .and_then(|email| mapped.get(&contact(&entry.name, email)))
                .map_or_else(
                    || (entry.name.clone(), None),
                    |(name, email)| (name.clone(), Some(email.clone())),
                )
        })
        .collect())
}

/// A path must name a tracked file, so that a mistyped path, or one left behind by a rename, fails instead of silently attributing nothing.
fn check_paths(root: &Path, executable: &str, entries: &[Entry]) -> Result<()> {
    if entries.iter().all(|entry| entry.paths.is_empty()) {
        return Ok(());
    }
    let output = run_git(root, executable, &["ls-files", "--cached", "-z"], "")?;
    let tracked: HashSet<Vec<Component<'_>>> = output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(|path| normalized(Path::new(path)))
        .collect();
    for (index, entry) in entries.iter().enumerate() {
        if let Some(path) = entry
            .paths
            .iter()
            .find(|path| !tracked.contains(&normalized(Path::new(path))))
        {
            return Err(Error::new(format!(
                "{FILE_NAME}: contribution {}: {path:?} is not a tracked file; paths are relative to the repository root and must follow renames",
                index + 1
            )));
        }
    }
    Ok(())
}

/// Whether `name` is a full object name as Git writes it: 40 lowercase hexadecimal digits, or 64 for SHA-256, so that a branch, tag or other revision, which can move, cannot be given.
fn is_object_name(name: &str) -> bool {
    matches!(name.len(), 40 | 64)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `history` must name a commit that the current branch has, so that a mistyped one fails instead of silently counting the origin's commits towards `license.md`.
fn check_history_end(root: &Path, executable: &str, index: usize, commit: &str) -> Result<()> {
    let fail = |reason: &str| {
        Error::new(format!(
            "{FILE_NAME}: contribution {}: `history` {commit:?} {reason}",
            index + 1
        ))
    };
    let object = git_output(root, executable, &["cat-file", "-t", commit])?;
    if !object.status.success() {
        return Err(fail(
            "is not an object of the repository; give the newest commit taken from the origin, which a shallow clone may not have: fetch the full history with `git fetch --unshallow`",
        ));
    }
    let kind = String::from_utf8_lossy(&object.stdout);
    if kind.trim() != "commit" {
        return Err(fail(&format!(
            "names a {}, not a commit; give the newest commit taken from the origin",
            kind.trim()
        )));
    }
    let ancestry = git_output(
        root,
        executable,
        &["merge-base", "--is-ancestor", commit, "HEAD"],
    )?;
    match ancestry.status.code() {
        Some(0) => Ok(()),
        Some(1) => Err(fail(
            "is not an ancestor of HEAD, so the current branch did not take it from the origin, and leaving out its ancestors could leave out commits that are not the origin's; give the newest commit taken from the origin that the current branch has merged",
        )),
        _ => Err(fail(&format!(
            "could not be compared with HEAD: {}",
            String::from_utf8_lossy(&ancestry.stderr).trim()
        ))),
    }
}

/// The output of a Git command, which fails only when Git cannot be run.
fn git_output(root: &Path, executable: &str, arguments: &[&str]) -> Result<Output> {
    Command::new(executable)
        .current_dir(root)
        .args(arguments)
        .output()
        .map_err(|error| Error::new(format!("git {}: {error}", arguments[0])))
}

fn run_git(root: &Path, executable: &str, arguments: &[&str], input: &str) -> Result<String> {
    let mut child = Command::new(executable)
        .current_dir(root)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Error::new(format!("git {}: {error}", arguments[0])))?;
    // Write input from another thread while collecting output: `check-mailmap --stdin` answers each line as it reads it, so writing everything first could fill both pipes and deadlock. A child that exits without reading its input reports the failure through its status and stderr below, which say more than the broken pipe would.
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let input = input.to_owned();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let output = child
        .wait_with_output()
        .expect("waiting for a spawned git process");
    let _ = writer.join();
    if !output.status.success() {
        return Err(Error::new(format!(
            "git {} failed: {}",
            arguments[0],
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn contact(name: &str, email: &str) -> String {
    format!("{name} <{email}>")
}

fn normalized(path: &Path) -> Vec<Component<'_>> {
    path.components()
        .filter(|component| !matches!(component, Component::CurDir))
        .collect()
}

/// The path as `git ls-files` writes a tracked file: its components, without `.`, joined by `/`.
fn clean(path: &str) -> String {
    normalized(Path::new(path))
        .iter()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::test_support::write_script;
    use crate::test_support::{GitRepository, assert_success};

    #[test]
    fn a_repository_without_a_contributors_file_has_no_contributions() {
        let repository = GitRepository::new();
        assert_eq!(
            Contributors::load(repository.root()).unwrap(),
            Contributors::default()
        );
    }

    #[test]
    fn takes_a_contributions_year_in_utc() {
        for (time, year) in [
            // The first hours of a year east of UTC are the last of the year before.
            ("2027-01-01T10:00:00+13:00", 2026),
            ("2027-01-01T13:00:00+13:00", 2027),
            // The last hours of a year west of UTC are the first of the next.
            ("2026-12-31T20:00:00-07:00", 2027),
            ("2026-12-31T16:59:00-07:00", 2026),
            ("2026-06-30T23:00:00-07:00", 2026),
            ("2027-01-01T00:30:00Z", 2027),
            ("2027-01-01T00:30:00", 2027),
            ("2027-01-01", 2027),
            ("0000-01-01T00:00:00+01:00", 0),
            ("9999-12-31T23:00:00-01:00", 10000),
        ] {
            let entries = parse(&format!(
                "[[contribution]]\ntime = {time}\nauthor = {{ name = \"A\" }}\n"
            ))
            .unwrap();
            assert_eq!(entries[0].year, year, "{time}");
        }
    }

    #[test]
    fn loads_contributions_with_paths_dates_and_mailmapped_authors_and_skips_bots_and_agents() {
        let repository = GitRepository::new();
        repository.write("src/heap.rs", "pub fn heap() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2026-01-02T03:04:05+00:00",
            "Add heap",
        );
        repository.write(
            ".mailmap",
            "Alice <alice@example.com> <alice-old@example.com>\n",
        );
        repository.write(
            FILE_NAME,
            r#"
[[contribution]]
path = "src/heap.rs"
time = 2021-02-12T12:19:44+01:00
author = { name = "Alice Old", email = "alice-old@example.com" }

[[contribution]]
time = 2019-06-01
[contribution.author]
name = "Bob"

[[contribution]]
path = "./src/heap.rs"
time = 2020-01-01T00:00:00
author = { name = "builder[bot]", email = "bot@example.com" }

[[contribution]]
time = 2020-01-01
author = { name = "Claude", email = "noreply@anthropic.com" }
"#,
        );

        let contributors = Contributors::load(repository.root()).unwrap();
        let all: Vec<_> = contributors
            .repository()
            .map(|c| (c.author(), c.year()))
            .collect();
        assert_eq!(all, [("Alice", 2021), ("Bob", 2019)]);
        let heap: Vec<_> = contributors
            .file(Path::new("src/heap.rs"))
            .map(|c| (c.author(), c.year()))
            .collect();
        assert_eq!(heap, [("Alice", 2021)]);
        assert_eq!(contributors.file(Path::new("src/other.rs")).count(), 0);
    }

    #[test]
    fn checks_that_an_origins_history_is_a_commit_the_current_branch_has() {
        let repository = GitRepository::new();
        repository.write("src/a.rs", "pub fn a() {}\n");
        let revision = repository.commit(
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
            "Add a",
        );
        let contribution = |history: &str, author: &str| {
            format!(
                "[[contribution]]\npath = \"src/a.rs\"\norigin = \"upstream\"\nlicense = \"Apache-2.0\"\nhistory = {history:?}\ntime = 2019-01-01\nauthor = {{ name = {author:?} }}\n"
            )
        };
        let error = |history: &str| {
            repository.write(FILE_NAME, contribution(history, "Upstream"));
            Contributors::load(repository.root())
                .unwrap_err()
                .to_string()
        };
        repository.write(FILE_NAME, contribution(&revision, "Upstream"));
        let contributors = Contributors::load(repository.root()).unwrap();
        assert_eq!(contributors.history_end(), Some(revision.as_str()));
        // The history is the repository's, so a bot's contribution, which is skipped, still gives it.
        repository.write(FILE_NAME, contribution(&revision, "builder[bot]"));
        let contributors = Contributors::load(repository.root()).unwrap();
        assert_eq!(contributors.repository().count(), 0);
        assert_eq!(contributors.history_end(), Some(revision.as_str()));

        // Only a full object name, which cannot move, is accepted.
        for history in [
            "HEAD",
            "main",
            &revision[..12],
            &revision.to_uppercase(),
            &format!("{revision}0"),
        ] {
            assert_eq!(
                error(history),
                format!(
                    ".contributors.toml: contribution 1: `history` {history:?} must be the full name of a commit, 40 lowercase hexadecimal digits, or 64 in a SHA-256 repository, as `git rev-parse` writes it"
                )
            );
        }
        for missing in ["0".repeat(40), "a".repeat(64)] {
            assert_eq!(
                error(&missing),
                format!(
                    ".contributors.toml: contribution 1: `history` {missing:?} is not an object of the repository; give the newest commit taken from the origin, which a shallow clone may not have: fetch the full history with `git fetch --unshallow`"
                )
            );
        }
        let tree = repository.git(&["rev-parse", "HEAD^{tree}"]);
        let tree = String::from_utf8(tree.stdout).unwrap();
        let tree = tree.trim();
        assert_eq!(
            error(tree),
            format!(
                ".contributors.toml: contribution 1: `history` {tree:?} names a tree, not a commit; give the newest commit taken from the origin"
            )
        );

        // The current branch did not take a commit it has not merged from the origin, and that commit's ancestors, which it would leave out, may include commits that are not the origin's.
        assert_success(&repository.git(&["checkout", "--quiet", "-b", "side"]));
        repository.write("src/b.rs", "pub fn b() {}\n");
        let side = repository.commit(
            "Bob",
            "bob@example.com",
            "2021-01-02T03:04:05+00:00",
            "Add b",
        );
        assert_success(&repository.git(&["checkout", "--quiet", "-"]));
        assert_eq!(
            error(&side),
            format!(
                ".contributors.toml: contribution 1: `history` {side:?} is not an ancestor of HEAD, so the current branch did not take it from the origin, and leaving out its ancestors could leave out commits that are not the origin's; give the newest commit taken from the origin that the current branch has merged"
            )
        );
        // Without a HEAD to compare with, Git's own error is reported.
        assert_success(&repository.git(&["checkout", "--quiet", "--orphan", "empty"]));
        let prefix = format!(
            ".contributors.toml: contribution 1: `history` {revision:?} could not be compared with HEAD: fatal: "
        );
        assert!(
            error(&revision).starts_with(&prefix),
            "{}",
            error(&revision)
        );
        // Failing to run Git is reported as such.
        let error = check_history_end(repository.root(), "missing-git-for-test", 0, &revision)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("git cat-file: "), "{error}");

        // One history at most, since it applies to the whole repository.
        repository.write(
            FILE_NAME,
            format!(
                "{}\n[[contribution]]\npath = \"src/a.rs\"\ntime = 2020-01-01\nauthor = {{ name = \"Alice\" }}\n\n{}",
                contribution(&revision, "Upstream"),
                contribution(&revision, "Upstream")
            ),
        );
        assert_eq!(
            Contributors::load(repository.root())
                .unwrap_err()
                .to_string(),
            ".contributors.toml: contribution 3: `history` is given by contribution 1 already; it applies to the whole repository, so give it once, as the newest commit taken from the origin"
        );

        repository.write(
            FILE_NAME,
            format!(
                "[[contribution]]\npath = \"src/a.rs\"\nhistory = {revision:?}\ntime = 2019-01-01\nauthor = {{ name = \"Upstream\" }}\n"
            ),
        );
        assert_eq!(
            Contributors::load(repository.root())
                .unwrap_err()
                .to_string(),
            ".contributors.toml: contribution 1: `history` needs the `origin` the history came from"
        );
        repository.write(
            FILE_NAME,
            "[[contribution]]\npath = \"src/a.rs\"\norigin = \"upstream\"\nlicense = \"Apache-2.0\"\nhistory = 1\ntime = 2019-01-01\nauthor = { name = \"Upstream\" }\n",
        );
        assert_eq!(
            Contributors::load(repository.root())
                .unwrap_err()
                .to_string(),
            ".contributors.toml: contribution 1: `history` must be a string"
        );
    }

    #[test]
    fn contributions_without_emails_keep_their_names_without_consulting_the_mailmap() {
        let repository = GitRepository::new();
        repository.write(
            FILE_NAME,
            "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \"Erin\" }\n",
        );
        // No contact needs mapping, so Git is not run; a missing executable proves it.
        let contributors =
            Contributors::load_with_git(repository.root(), "missing-git-for-test").unwrap();
        let all: Vec<_> = contributors
            .repository()
            .map(|c| (c.author(), c.year()))
            .collect();
        assert_eq!(all, [("Erin", 2020)]);
    }

    #[test]
    fn matches_paths_regardless_of_a_leading_current_directory() {
        let contribution = Contribution {
            paths: vec!["./src/lib.rs".to_owned(), "src/./other.rs".to_owned()],
            author: "Alice".to_owned(),
            year: 2020,
            origin: None,
        };
        assert!(contribution.applies_to(Path::new("src/lib.rs")));
        assert!(contribution.applies_to(Path::new("./src/other.rs")));
        assert!(!contribution.applies_to(Path::new("src")));
        assert_eq!(
            contribution.paths().collect::<Vec<_>>(),
            ["src/lib.rs", "src/other.rs"]
        );
        let repository_wide = Contribution {
            paths: Vec::new(),
            ..contribution
        };
        assert!(!repository_wide.applies_to(Path::new("src/lib.rs")));
    }

    #[test]
    fn rejects_malformed_contributions_with_their_position() {
        let cases = [
            ("not toml = [", "expected"),
            ("other = 1\n", "unknown key `other`"),
            ("contribution = 1\n", "array of tables"),
            (
                "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \"A\" }\nextra = 1\n",
                "contribution 1: unknown key `extra`",
            ),
            (
                "[[contribution]]\nauthor = { name = \"A\" }\n",
                "missing `time`",
            ),
            (
                "[[contribution]]\ntime = \"2020\"\nauthor = { name = \"A\" }\n",
                "TOML date or date-time",
            ),
            (
                "[[contribution]]\ntime = 12:00:00\nauthor = { name = \"A\" }\n",
                "must include a date",
            ),
            ("[[contribution]]\ntime = 2020-01-01\n", "missing `author`"),
            (
                "[[contribution]]\ntime = 2020-01-01\nauthor = \"A\"\n",
                "`author` must be a table",
            ),
            (
                "[[contribution]]\ntime = 2020-01-01\nauthor = { email = \"a@example.com\" }\n",
                "missing `author.name`",
            ),
            (
                "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \" \" }\n",
                "nonempty string",
            ),
            (
                "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \"A\", email = 1 }\n",
                "`author.email` must be a string",
            ),
            (
                "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \"A\", login = \"a\" }\n",
                "unknown author key `login`",
            ),
            (
                "[[contribution]]\npath = 1\ntime = 2020-01-01\nauthor = { name = \"A\" }\n",
                "`path` must be a string",
            ),
            (
                "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \"A\" }\n[[contribution]]\nauthor = { name = \"B\" }\n",
                "contribution 2: missing `time`",
            ),
        ];
        for (contents, expected) in cases {
            let error = parse(contents).unwrap_err();
            assert!(error.contains(expected), "{contents:?}: {error}");
        }
        assert_eq!(parse("").unwrap(), Vec::new());
    }

    #[test]
    fn reports_unreadable_files_and_mailmap_failures() {
        let repository = GitRepository::new();
        std::fs::create_dir(repository.root().join(FILE_NAME)).unwrap();
        assert!(
            Contributors::load(repository.root())
                .unwrap_err()
                .to_string()
                .contains(FILE_NAME)
        );

        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join(FILE_NAME),
            "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \"A\", email = \"a@example.com\" }\n",
        )
        .unwrap();
        assert!(Contributors::load_with_git(directory.path(), "missing-git-for-test").is_err());
        assert!(
            Contributors::load(directory.path())
                .unwrap_err()
                .to_string()
                .contains("git check-mailmap failed")
        );
        let invalid = GitRepository::new();
        invalid.write(FILE_NAME, "not toml = [");
        assert!(
            Contributors::load(invalid.root())
                .unwrap_err()
                .to_string()
                .starts_with(FILE_NAME)
        );
    }

    #[test]
    fn rejects_paths_that_are_not_tracked_files() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2026-01-02T03:04:05+00:00",
            "Add source",
        );
        for path in ["src/old.rs", "SRC/lib.rs", "src", "/src/lib.rs"] {
            repository.write(
                FILE_NAME,
                format!(
                    "[[contribution]]\npath = {path:?}\ntime = 2020-01-01\nauthor = {{ name = \"A\" }}\n"
                ),
            );
            let error = Contributors::load(repository.root())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains(&format!("contribution 1: {path:?} is not a tracked file")),
                "{path}: {error}"
            );
        }
        // Outside a repository the tracked files cannot be listed.
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join(FILE_NAME),
            "[[contribution]]\npath = \"src/lib.rs\"\ntime = 2020-01-01\nauthor = { name = \"A\" }\n",
        )
        .unwrap();
        assert!(
            Contributors::load(directory.path())
                .unwrap_err()
                .to_string()
                .contains("git ls-files failed")
        );
    }

    #[test]
    fn accepts_an_inline_array_of_contributions_and_trims_authors() {
        let entries = parse(
            "contribution = [{ time = 2020-01-01, author = { name = \" Sam \", email = \" sam@example.com \" } }]\n",
        )
        .unwrap();
        assert_eq!(
            entries,
            [Entry {
                paths: Vec::new(),
                name: "Sam".to_owned(),
                email: Some("sam@example.com".to_owned()),
                year: 2020,
                origin: None,
                history: None,
            }]
        );
        assert!(
            parse("contribution = [1]\n")
                .unwrap_err()
                .contains("entries must be tables")
        );
    }

    #[test]
    fn rejects_control_characters_in_authors() {
        for author in [
            "{ name = \"A\\nfn injected() {}\" }",
            "{ name = \"A\", email = \"a@example.com\\nB <b@example.com>\" }",
        ] {
            let error = parse(&format!(
                "[[contribution]]\ntime = 2020-01-01\nauthor = {author}\n"
            ))
            .unwrap_err();
            assert!(
                error.contains("must not contain control characters"),
                "{author}: {error}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_mailmap_output_that_does_not_match_its_contacts() {
        let repository = GitRepository::new();
        repository.write(
            FILE_NAME,
            "[[contribution]]\ntime = 2020-01-01\nauthor = { name = \"A\", email = \"a@example.com\" }\n",
        );
        // A stand-in for Git that answers check-mailmap with no lines.
        let directory = tempfile::tempdir().unwrap();
        let fake = directory.path().join("fake-git");
        write_script(&fake, "#!/bin/sh\ncat > /dev/null\n");
        let error = Contributors::load_with_git(repository.root(), fake.to_str().unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("returned 0 line(s) for 1 contact(s)"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn reports_failing_to_run_git_after_finding_the_history_end() {
        let repository = GitRepository::new();
        let directory = tempfile::tempdir().unwrap();
        // A stand-in for Git that says the object is a commit and then removes itself, so that Git cannot be run to compare it with HEAD.
        let fake = directory.path().join("fake-git");
        write_script(&fake, "#!/bin/sh\necho commit\nrm \"$0\"\n");
        let error = check_history_end(
            repository.root(),
            fake.to_str().unwrap(),
            0,
            &"0".repeat(40),
        )
        .unwrap_err()
        .to_string();
        assert!(error.starts_with("git merge-base: "), "{error}");
        assert!(!fake.exists());
    }

    #[test]
    fn maps_thousands_of_contacts_without_deadlocking_on_the_pipes() {
        let repository = GitRepository::new();
        let contents: String = (0..5000)
            .map(|index| {
                format!(
                    "[[contribution]]\ntime = 2020-01-01\nauthor = {{ name = \"Author {index}\", email = \"author{index}@example.com\" }}\n"
                )
            })
            .collect();
        repository.write(FILE_NAME, contents);
        let contributors = Contributors::load(repository.root()).unwrap();
        assert_eq!(contributors.repository().count(), 5000);
        assert_eq!(
            contributors.repository().last().unwrap().author(),
            "Author 4999"
        );
    }

    fn contribution(fields: &str) -> String {
        format!("[[contribution]]\n{fields}\ntime = 2020-01-01\nauthor = {{ name = \"A\" }}\n")
    }

    #[test]
    fn parses_origins_licenses_and_several_paths() {
        let entries = parse(&format!(
            "{}{}",
            contribution(
                "paths = [\"src/a.rs\", \"./data/a.json\"]\norigin = \"autobahn\"\nlicense = \"Apache-2.0\""
            ),
            contribution("path = \"src/a.rs\"")
        ))
        .unwrap();
        assert_eq!(entries[0].paths, ["src/a.rs", "./data/a.json"]);
        assert_eq!(
            entries[0].origin,
            Some(Origin {
                name: "autobahn".to_owned(),
                license: &licenses::APACHE_2_0,
            })
        );
        assert_eq!(entries[1].paths, ["src/a.rs"]);
        assert_eq!(entries[1].origin, None);
    }

    #[test]
    fn rejects_malformed_origins_licenses_and_paths() {
        let cases = [
            (
                "path = \"a.rs\"\npaths = [\"b.rs\"]",
                "`path` or several as `paths`, not both",
            ),
            ("paths = \"a.rs\"", "`paths` must be an array of strings"),
            ("paths = [1]", "`paths` must be an array of strings"),
            ("paths = []", "at least one file"),
            ("paths = [\"a.rs\", \"./a.rs\"]", "names \"./a.rs\" twice"),
            (
                "path = \"a.rs\"\norigin = \"x\"",
                "`origin` needs the `license`",
            ),
            (
                "path = \"a.rs\"\nlicense = \"Apache-2.0\"",
                "`license` needs the `origin`",
            ),
            (
                "path = \"a.rs\"\norigin = 1\nlicense = \"Apache-2.0\"",
                "`origin` must be a string",
            ),
            (
                "path = \"a.rs\"\norigin = \"x\"\nlicense = 2",
                "`license` must be a string",
            ),
            (
                "path = \"a.rs\"\norigin = \"x\"\nlicense = \"MIT\"",
                "`license = \"MIT\"` is the default",
            ),
            (
                "path = \"a.rs\"\norigin = \"x\"\nlicense = \"apache-2.0\"",
                "unknown `license` \"apache-2.0\"; expected the SPDX identifier `Apache-2.0`, `MIT` or `Zlib`",
            ),
            (
                "origin = \"x\"\nlicense = \"Apache-2.0\"",
                "must name its files with `path` or `paths`",
            ),
        ];
        for (fields, expected) in cases {
            let error = parse(&contribution(fields)).unwrap_err();
            assert!(error.starts_with("contribution 1: "), "{fields}: {error}");
            assert!(error.contains(expected), "{fields}: {error}");
        }
        for name in [
            "",
            "Autobahn",
            "auto_bahn",
            "auto--bahn",
            "-auto",
            "auto-",
            "../x",
            "auto bahn",
            "é",
        ] {
            let error = parse(&contribution(&format!(
                "path = \"a.rs\"\norigin = {name:?}\nlicense = \"Apache-2.0\""
            )))
            .unwrap_err();
            assert!(
                error.contains("must be lowercase ASCII letters and digits"),
                "{name}: {error}"
            );
        }
    }

    #[test]
    fn accepts_hyphenated_origin_names_of_letters_and_digits() {
        for name in ["autobahn", "protocol-hpack", "h2", "rfc-6455-tests"] {
            assert!(is_origin_name(name), "{name}");
        }
        for name in ["", "A", "a_b", "a--b", "a-", "-a", "a.b", "a/b"] {
            assert!(!is_origin_name(name), "{name}");
        }
    }

    #[test]
    fn rejects_an_origin_with_two_licenses_and_a_file_from_two_origins() {
        // Contributions built directly, so that the check is tested apart from parsing.
        let entry = |paths: &[&str], name: &str, license: &'static License| Entry {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            name: "A".to_owned(),
            email: None,
            year: 2020,
            origin: Some(Origin {
                name: name.to_owned(),
                license,
            }),
            history: None,
        };
        let plain = Entry {
            origin: None,
            ..entry(&["a.rs"], "x", &licenses::APACHE_2_0)
        };
        let error = check_origins(&[
            entry(&["a.rs"], "x", &licenses::APACHE_2_0),
            plain,
            entry(&["b.rs"], "x", &licenses::MIT),
        ])
        .unwrap_err();
        assert_eq!(
            error,
            "contribution 3: origin `x` has license `MIT`, but contribution 1 gives it `Apache-2.0`"
        );

        let error = check_origins(&[
            entry(&["a.rs"], "x", &licenses::APACHE_2_0),
            entry(&["b.rs", "./a.rs"], "y", &licenses::APACHE_2_0),
        ])
        .unwrap_err();
        assert!(
            error.starts_with("contribution 2: \"./a.rs\" comes from origin `y`, but contribution 1 says it comes from `x`"),
            "{error}"
        );
        assert!(
            check_origins(&[
                entry(&["a.rs"], "x", &licenses::APACHE_2_0),
                entry(&["a.rs", "b.rs"], "x", &licenses::APACHE_2_0),
            ])
            .is_ok()
        );

        // Parsing checks them.
        let error = parse(&format!(
            "{}{}",
            contribution("path = \"a.rs\"\norigin = \"x\"\nlicense = \"Apache-2.0\""),
            contribution("path = \"a.rs\"\norigin = \"y\"\nlicense = \"Apache-2.0\"")
        ))
        .unwrap_err();
        assert!(
            error.starts_with("contribution 2: \"a.rs\" comes from origin `y`"),
            "{error}"
        );
    }

    #[test]
    fn loads_origins_and_checks_every_path_is_tracked() {
        let repository = GitRepository::new();
        repository.write("src/a.rs", "pub fn a() {}\n");
        repository.write("data/a.json", "{}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2026-01-02T03:04:05+00:00",
            "Add files",
        );
        repository.write(
            FILE_NAME,
            contribution(
                "paths = [\"src/a.rs\", \"./data/a.json\"]\norigin = \"autobahn\"\nlicense = \"Apache-2.0\"",
            ),
        );
        let contributors = Contributors::load(repository.root()).unwrap();
        let loaded = contributors.repository().next().unwrap();
        assert_eq!(loaded.origin().unwrap().name, "autobahn");
        assert_eq!(
            loaded.paths().collect::<Vec<_>>(),
            ["src/a.rs", "data/a.json"]
        );
        assert_eq!(contributors.file(Path::new("data/a.json")).count(), 1);

        repository.write(
            FILE_NAME,
            contribution("paths = [\"src/a.rs\", \"src/b.rs\"]"),
        );
        let error = Contributors::load(repository.root())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("contribution 1: \"src/b.rs\" is not a tracked file"),
            "{error}"
        );
    }
}
