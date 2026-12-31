// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! License and copyright maintenance tasks for Bake.
//!
//! Copyright lines are derived from the repository's Git history, honouring `.mailmap` and `.git-blame-ignore-revs`, together with contributions recorded outside it in `.contributors.toml`.
//!
//! Every file is released under the MIT License, except those `.contributors.toml` attributes to an origin under another license, which `license-<origin>.md` lists with that license's text.
mod authorship;
mod contributors;
mod identity;
mod licenses;
mod licensing;
mod packages;
mod source;
mod update;
mod update_summary;

use std::path::Path;

#[cfg(test)]
mod test_support;

pub use update::{check, check_squashed, update, update_squashed};
pub use update_summary::UpdateSummary;
/// Compatibility name for [`UpdateSummary`].
pub use update_summary::UpdateSummary as Update;

/// Refresh `license.md`, each origin's `license-<origin>.md`, the README License section, and Rust source headers, from Git history and `.contributors.toml`.
///
/// With `--squash-onto`, they are refreshed for the history the current branch will have once it is squash-merged onto that branch, as `license:check` checks a pull request in GitHub Actions.
#[bake::task(name = "license:update")]
pub fn refresh(
    context: &mut bake::Context,
    #[bake(
        help = "Update for a squash merge onto this branch, such as `origin/main`: the commits since the merge base with it count as one commit, now, by all their authors and co-authors, changing the files that differ from the merge base."
    )]
    squash_onto: Option<String>,
) -> bake::Result<String> {
    let summary = match squash_onto {
        Some(onto) => update_squashed(context.root(), &onto)?,
        None => update(context.root())?,
    };
    Ok(format!(
        "Changed {} file(s); refreshed {} tracked Rust source file(s)",
        summary.files_changed, summary.source_files,
    ))
}

/// Fail, naming each file, when `license:update` would change `license.md`, an origin's license file, the README License section, or a Rust source header, and when a package's `license` does not match its files' licenses.
///
/// The release hook runs `license:update`, so this check finds a missing or stale header in the pull request that introduces it rather than in the release, where a new header line would move the line numbers in compile-fail snapshots such as trybuild `.stderr` files.
///
/// In a GitHub Actions run for a pull request, it checks the run's checkout, in its workspace, as the squash merge onto its base branch, `origin/$GITHUB_BASE_REF`, that merging it makes, as `--squash-onto` does, unless `--keep-commits` is given.
#[bake::task(name = "license:check")]
pub fn verify(
    context: &mut bake::Context,
    #[bake(
        help = "Check for a squash merge onto this branch, such as `origin/main`: the commits since the merge base with it count as one commit, now, by all their authors and co-authors, changing the files that differ from the merge base."
    )]
    squash_onto: Option<String>,
    #[bake(
        default = false,
        help = "Check the commits as they are, as a merge commit or a rebase keeps them, even in a GitHub Actions pull request, for a repository that merges pull requests without squashing them."
    )]
    keep_commits: bool,
) -> bake::Result<String> {
    let merge = Merge::select(squash_onto, keep_commits, context.root(), |name| {
        std::env::var(name).ok()
    })?;
    let files = match &merge {
        Merge::Commits => check(context.root())?,
        Merge::Squash { onto, .. } => check_squashed(context.root(), onto)?,
    };
    merge.report(&files)
}

/// How the pull request that `license:check` checks will be merged.
#[derive(Debug, Eq, PartialEq)]
enum Merge {
    /// With its commits as they are, by a merge commit or a rebase, or already merged.
    Commits,
    /// As one commit onto the branch `onto`; `detected` when that is the base branch of the GitHub Actions pull request it runs for.
    Squash { onto: String, detected: bool },
}

impl Merge {
    /// The check's result: success when no file needs updating, and otherwise an error naming them and the command that updates them.
    fn report(&self, files: &[std::path::PathBuf]) -> bake::Result<String> {
        let (squash, command, detected) = match self {
            Self::Commits => (String::new(), String::new(), ""),
            Self::Squash { onto, detected } => (
                format!(" for a squash merge onto `{onto}`"),
                format!(" --squash-onto {onto}"),
                if *detected {
                    ". This GitHub Actions pull request is checked as the squash merge onto its base branch that merging it makes; pass `--keep-commits` to check its commits as they are, if it will be merged without squashing them"
                } else {
                    ""
                },
            ),
        };
        if files.is_empty() {
            return Ok(format!(
                "License file and Rust source headers are up to date{squash}"
            ));
        }
        let files: Vec<_> = files
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        Err(bake::Error::new(format!(
            "{} file(s) need license updates{squash}: {}; run `cargo bake license:update{command}`, commit the result, and update any compile-fail snapshots, such as trybuild `.stderr` files, whose line numbers moved{detected}",
            files.len(),
            files.join(", "),
        )))
    }

    /// The merge that `--squash-onto` or `--keep-commits` gives, or, in a GitHub Actions run for a pull request, which sets `GITHUB_BASE_REF`, a squash merge onto its base branch, as `actions/checkout` fetches it with `fetch-depth: 0`, when `root` is in the run's workspace, as its checkout is, and not elsewhere, such as a test's temporary repository. A run for a merge group or a push checks the commits as they are, which already include the squash commit.
    fn select(
        squash_onto: Option<String>,
        keep_commits: bool,
        root: &Path,
        variable: impl Fn(&str) -> Option<String>,
    ) -> bake::Result<Self> {
        let base = variable("GITHUB_BASE_REF").filter(|base| !base.is_empty());
        let checkout = variable("GITHUB_ACTIONS").is_some_and(|actions| actions == "true")
            && variable("GITHUB_WORKSPACE").is_some_and(|workspace| {
                match (root.canonicalize(), Path::new(&workspace).canonicalize()) {
                    (Ok(root), Ok(workspace)) => root.starts_with(workspace),
                    _ => false,
                }
            });
        match (squash_onto, keep_commits) {
            (Some(_), true) => Err(bake::Error::new(
                "`--squash-onto` and `--keep-commits` ask for different merges; pass one",
            )),
            (Some(onto), false) => Ok(Self::Squash {
                onto,
                detected: false,
            }),
            (None, true) => Ok(Self::Commits),
            (None, false) => Ok(match base.filter(|_| checkout) {
                Some(base) => Self::Squash {
                    onto: format!("refs/remotes/origin/{base}"),
                    detected: true,
                },
                None => Self::Commits,
            }),
        }
    }
}

#[cfg(test)]
mod task_tests {
    use super::Merge;
    use crate::test_support::{GitRepository, assert_success};
    use bake::Registry;
    use tempfile::tempdir;

    #[test]
    fn reports_updated_license_and_source_file_counts() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn example() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add source",
        );

        let mut context = Registry::new().context(repository.root());
        let result = crate::refresh(&mut context, None).unwrap();

        assert_eq!(
            result,
            "Changed 2 file(s); refreshed 1 tracked Rust source file(s)"
        );
    }

    #[test]
    fn check_task_names_each_file_and_the_fix_until_updated() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn example() {}\n");
        repository.write("tests/ui/fails.rs", "fn main() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add sources",
        );

        let mut context = Registry::new().context(repository.root());
        let error = crate::verify(&mut context, None, false)
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            "3 file(s) need license updates: license.md, src/lib.rs, tests/ui/fails.rs; run `cargo bake license:update`, commit the result, and update any compile-fail snapshots, such as trybuild `.stderr` files, whose line numbers moved"
        );
        assert!(!repository.root().join("license.md").exists());
        assert_eq!(
            std::fs::read_to_string(repository.root().join("src/lib.rs")).unwrap(),
            "pub fn example() {}\n"
        );

        crate::refresh(&mut context, None).unwrap();
        assert_eq!(
            crate::verify(&mut context, None, false).unwrap(),
            "License file and Rust source headers are up to date"
        );
    }

    #[test]
    fn check_task_checks_a_squash_merge_onto_a_branch() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn example() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add source",
        );
        let mut context = Registry::new().context(repository.root());
        crate::refresh(&mut context, None).unwrap();
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add headers",
        );
        assert_success(&repository.git(&["branch", "target"]));
        repository.write("src/lib.rs", "// Released under the MIT License.\n// Copyright, 2024, by Alice.\n\npub fn changed() {}\n");
        repository.commit(
            "Bob",
            "bob@example.com",
            "2025-01-02T03:04:05+00:00",
            "Change source",
        );

        let error = crate::verify(&mut context, Some("target".to_owned()), false)
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            "2 file(s) need license updates for a squash merge onto `target`: license.md, src/lib.rs; run `cargo bake license:update --squash-onto target`, commit the result, and update any compile-fail snapshots, such as trybuild `.stderr` files, whose line numbers moved"
        );
        crate::refresh(&mut context, Some("target".to_owned())).unwrap();
        assert_eq!(
            crate::verify(&mut context, Some("target".to_owned()), false).unwrap(),
            "License file and Rust source headers are up to date for a squash merge onto `target`"
        );
        // HEAD's own commits give Bob his commit's year, 2025, and the squash merge the current year.
        assert!(crate::verify(&mut context, None, false).is_err());
        assert!(
            crate::verify(&mut context, Some("target".to_owned()), true)
                .unwrap_err()
                .to_string()
                .contains("`--squash-onto` and `--keep-commits`")
        );
    }

    #[test]
    fn selects_a_squash_merge_for_a_github_actions_pull_request_in_its_workspace() {
        let workspace = tempdir().unwrap();
        let checkout = workspace.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let elsewhere = tempdir().unwrap();
        let path = workspace.path().to_str().unwrap().to_owned();
        let environment = |variables: Vec<(&'static str, String)>| {
            move |name: &str| {
                variables
                    .iter()
                    .find(|(variable, _)| *variable == name)
                    .map(|(_, value)| value.clone())
            }
        };
        let pull_request = || {
            environment(vec![
                ("GITHUB_ACTIONS", "true".to_owned()),
                ("GITHUB_BASE_REF", "main".to_owned()),
                ("GITHUB_WORKSPACE", path.clone()),
            ])
        };
        let detected = Merge::Squash {
            onto: "refs/remotes/origin/main".to_owned(),
            detected: true,
        };
        for root in [workspace.path(), &checkout] {
            assert_eq!(
                Merge::select(None, false, root, pull_request()).unwrap(),
                detected
            );
        }
        // Another repository, such as a test's, is checked as it is.
        assert_eq!(
            Merge::select(None, false, elsewhere.path(), pull_request()).unwrap(),
            Merge::Commits
        );
        assert_eq!(
            Merge::select(None, true, &checkout, pull_request()).unwrap(),
            Merge::Commits
        );
        assert_eq!(
            Merge::select(
                Some("origin/next".to_owned()),
                false,
                elsewhere.path(),
                pull_request()
            )
            .unwrap(),
            Merge::Squash {
                onto: "origin/next".to_owned(),
                detected: false
            }
        );
        assert!(
            Merge::select(
                Some("origin/next".to_owned()),
                true,
                &checkout,
                pull_request()
            )
            .is_err()
        );
        // A merge group, a push, or a run outside GitHub Actions, has no base branch to squash onto, and a workspace that does not exist holds nothing.
        let missing = workspace
            .path()
            .join("missing")
            .to_str()
            .unwrap()
            .to_owned();
        for variables in [
            vec![
                ("GITHUB_ACTIONS", "true".to_owned()),
                ("GITHUB_BASE_REF", String::new()),
                ("GITHUB_WORKSPACE", path.clone()),
            ],
            vec![
                ("GITHUB_ACTIONS", "true".to_owned()),
                ("GITHUB_WORKSPACE", path.clone()),
            ],
            vec![
                ("GITHUB_ACTIONS", "false".to_owned()),
                ("GITHUB_BASE_REF", "main".to_owned()),
                ("GITHUB_WORKSPACE", path.clone()),
            ],
            vec![
                ("GITHUB_ACTIONS", "true".to_owned()),
                ("GITHUB_BASE_REF", "main".to_owned()),
            ],
            vec![
                ("GITHUB_ACTIONS", "true".to_owned()),
                ("GITHUB_BASE_REF", "main".to_owned()),
                ("GITHUB_WORKSPACE", missing.clone()),
            ],
            Vec::new(),
        ] {
            let description = format!("{variables:?}");
            assert_eq!(
                Merge::select(None, false, &checkout, environment(variables)).unwrap(),
                Merge::Commits,
                "{description}"
            );
        }
        assert_eq!(
            Merge::select(
                None,
                false,
                &workspace.path().join("missing"),
                pull_request()
            )
            .unwrap(),
            Merge::Commits
        );

        assert_eq!(
            detected.report(&[]).unwrap(),
            "License file and Rust source headers are up to date for a squash merge onto `refs/remotes/origin/main`"
        );
        assert_eq!(
            detected
                .report(&["src/lib.rs".into()])
                .unwrap_err()
                .to_string(),
            "1 file(s) need license updates for a squash merge onto `refs/remotes/origin/main`: src/lib.rs; run `cargo bake license:update --squash-onto refs/remotes/origin/main`, commit the result, and update any compile-fail snapshots, such as trybuild `.stderr` files, whose line numbers moved. This GitHub Actions pull request is checked as the squash merge onto its base branch that merging it makes; pass `--keep-commits` to check its commits as they are, if it will be merged without squashing them"
        );
    }

    #[test]
    fn propagates_errors_from_the_check_task() {
        let directory = tempdir().unwrap();
        let mut context = Registry::new().context(directory.path());
        assert!(crate::verify(&mut context, Some("origin/main".to_owned()), false).is_err());
        assert!(crate::refresh(&mut context, Some("origin/main".to_owned())).is_err());

        assert!(crate::verify(&mut context, None, false).is_err());
    }

    #[test]
    fn propagates_update_errors_from_the_license_task() {
        let directory = tempdir().unwrap();
        let mut context = Registry::new().context(directory.path());

        assert!(crate::refresh(&mut context, None).is_err());
    }
}
