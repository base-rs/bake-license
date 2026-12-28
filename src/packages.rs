// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! The repository's Cargo packages: where each one's files are, and the license its manifest declares.

use std::collections::BTreeMap;
use toml_edit::{DocumentMut, Item};

/// A package: a tracked `Cargo.toml` with a `[package]` table.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Package {
    /// The directory holding the manifest, relative to the repository root, as `git ls-files` writes it: empty for the root.
    pub(crate) directory: String,
    /// The manifest's path, relative to the repository root.
    pub(crate) manifest: String,
    /// The SPDX expression of the manifest's `license` field, or of its workspace's when it inherits it with `license.workspace = true`; `None` when it gives no license, or uses only `license-file`.
    pub(crate) license: Option<String>,
    /// The workspace manifest whose `[workspace.package]` license the package inherits, if it inherits one.
    pub(crate) inherited_from: Option<String>,
}

/// The packages among the tracked files, given each tracked manifest's contents, in the order of their directories.
///
/// Manifests that are not valid TOML are not packages Cargo can build, such as test fixtures, so they are left out rather than failing the update.
pub(crate) fn packages(manifests: &BTreeMap<String, String>) -> Vec<Package> {
    let documents: BTreeMap<&str, DocumentMut> = manifests
        .iter()
        .filter_map(|(path, contents)| Some((path.as_str(), contents.parse().ok()?)))
        .collect();
    let mut packages: Vec<Package> = documents
        .iter()
        .filter_map(|(manifest, document)| {
            let package = document.get("package")?.as_table_like()?;
            let directory = directory(manifest).to_owned();
            let (license, inherited_from) = match package.get("license") {
                Some(item) if is_inherited(item) => {
                    match workspace_license(&documents, &directory) {
                        Some((workspace, license)) => (Some(license), Some(workspace)),
                        None => (None, None),
                    }
                }
                Some(item) => (item.as_str().map(str::to_owned), None),
                None => (None, None),
            };
            Some(Package {
                directory,
                manifest: (*manifest).to_owned(),
                license,
                inherited_from,
            })
        })
        .collect();
    packages.sort_by(|left, right| left.directory.cmp(&right.directory));
    packages
}

/// The package a tracked file belongs to: the one whose directory is nearest above it.
pub(crate) fn owner<'a>(packages: &'a [Package], path: &str) -> Option<&'a Package> {
    packages
        .iter()
        .filter(|package| within(path, &package.directory))
        .max_by_key(|package| package.directory.len())
}

/// Whether `path` is inside `directory`, both relative to the repository root, the root being empty.
pub(crate) fn within(path: &str, directory: &str) -> bool {
    directory.is_empty()
        || path
            .strip_prefix(directory)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `path` relative to `directory`, which holds it.
pub(crate) fn relative<'a>(path: &'a str, directory: &str) -> &'a str {
    if directory.is_empty() {
        path
    } else {
        &path[directory.len() + 1..]
    }
}

/// The directory of a path relative to the repository root, empty for a file at the root.
pub(crate) fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

fn is_inherited(item: &Item) -> bool {
    item.as_table_like()
        .and_then(|table| table.get("workspace"))
        .and_then(Item::as_bool)
        == Some(true)
}

/// The nearest manifest at or above `directory` with a `[workspace]` table, as Cargo finds a package's workspace without an explicit `package.workspace`, and its `[workspace.package]` license, if it has one.
fn workspace_license(
    documents: &BTreeMap<&str, DocumentMut>,
    directory: &str,
) -> Option<(String, String)> {
    let mut directory = directory;
    loop {
        let manifest = if directory.is_empty() {
            "Cargo.toml".to_owned()
        } else {
            format!("{directory}/Cargo.toml")
        };
        if let Some(workspace) = documents
            .get(manifest.as_str())
            .and_then(|document| document.get("workspace"))
        {
            return workspace
                .get("package")
                .and_then(|package| package.get("license"))
                .and_then(Item::as_str)
                .map(|license| (manifest, license.to_owned()));
        }
        if directory.is_empty() {
            return None;
        }
        directory = self::directory(directory);
    }
}

/// The license identifiers of an SPDX expression that joins them with `AND`, in order, or why it can't be read so.
///
/// bake-license gives each file one license, so it checks a package that releases every one of them: an expression with `OR`, `WITH` or parentheses, Cargo's older `/` for `OR`, or `+`, "or any later version", offers a choice it cannot check. SPDX operators are case-sensitive, but crates.io reads them in any case, and so does this.
pub(crate) fn identifiers(expression: &str) -> Result<Vec<&str>, String> {
    let tokens: Vec<&str> = expression.split_whitespace().collect();
    if tokens.iter().any(|token| {
        token.eq_ignore_ascii_case("OR")
            || token.eq_ignore_ascii_case("WITH")
            || token.contains(['(', ')', '/', '+'])
    }) {
        return Err(format!(
            "bake-license gives each file one license, so it checks only licenses joined by `AND`, but `license` is {expression:?}"
        ));
    }
    let mut identifiers = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let operator = token.eq_ignore_ascii_case("AND");
        if operator != (index % 2 == 1) {
            return Err(format!(
                "`license` {expression:?} is not license identifiers joined by `AND`"
            ));
        }
        if !operator {
            identifiers.push(*token);
        }
    }
    if tokens.len().is_multiple_of(2) {
        return Err(format!(
            "`license` {expression:?} is not license identifiers joined by `AND`"
        ));
    }
    Ok(identifiers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifests(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(path, contents)| ((*path).to_owned(), (*contents).to_owned()))
            .collect()
    }

    fn package(directory: &str, manifest: &str, license: Option<&str>) -> Package {
        Package {
            directory: directory.to_owned(),
            manifest: manifest.to_owned(),
            license: license.map(str::to_owned),
            inherited_from: None,
        }
    }

    fn inheriting(directory: &str, workspace: &str, license: &str) -> Package {
        Package {
            inherited_from: Some(workspace.to_owned()),
            ..package(directory, &format!("{directory}/Cargo.toml"), Some(license))
        }
    }

    #[test]
    fn finds_packages_and_their_licenses_inherited_or_their_own() {
        let found = packages(&manifests(&[
            (
                "Cargo.toml",
                "[package]\nname = \"root\"\nlicense = \"MIT\"\n\n[workspace]\n[workspace.package]\nlicense = \"MIT AND Apache-2.0\"\n",
            ),
            (
                "crates/a/Cargo.toml",
                "[package]\nname = \"a\"\nlicense.workspace = true\n",
            ),
            (
                "crates/b/Cargo.toml",
                "[package]\nname = \"b\"\nlicense = { workspace = true }\n",
            ),
            (
                "crates/c/Cargo.toml",
                "[package]\nname = \"c\"\nlicense-file = \"LICENSE\"\n",
            ),
            (
                "crates/d/Cargo.toml",
                "[package]\nname = \"d\"\nlicense = 1\n",
            ),
            (
                "crates/e/Cargo.toml",
                "[package]\nname = \"e\"\nlicense = { workspace = false }\n",
            ),
            ("virtual/Cargo.toml", "[workspace]\nmembers = [\"inner\"]\n"),
            (
                "virtual/inner/Cargo.toml",
                "[package]\nname = \"inner\"\nlicense.workspace = true\n",
            ),
            ("tests/fixtures/broken/Cargo.toml", "[package\n"),
            ("tests/fixtures/package-value/Cargo.toml", "package = 1\n"),
        ]));
        assert_eq!(
            found,
            [
                package("", "Cargo.toml", Some("MIT")),
                inheriting("crates/a", "Cargo.toml", "MIT AND Apache-2.0"),
                inheriting("crates/b", "Cargo.toml", "MIT AND Apache-2.0"),
                package("crates/c", "crates/c/Cargo.toml", None),
                package("crates/d", "crates/d/Cargo.toml", None),
                package("crates/e", "crates/e/Cargo.toml", None),
                // A virtual workspace without `[workspace.package]` gives no license to inherit.
                package("virtual/inner", "virtual/inner/Cargo.toml", None),
            ]
        );
    }

    #[test]
    fn inherits_from_the_nearest_workspace_or_none() {
        let found = packages(&manifests(&[
            (
                "a/Cargo.toml",
                "[package]\nname = \"a\"\nlicense.workspace = true\n",
            ),
            (
                "b/Cargo.toml",
                "[workspace]\n[workspace.package]\nlicense = \"Apache-2.0\"\n",
            ),
            (
                "b/c/d/Cargo.toml",
                "[package]\nname = \"d\"\nlicense.workspace = true\n",
            ),
        ]));
        assert_eq!(
            found,
            [
                package("a", "a/Cargo.toml", None),
                inheriting("b/c/d", "b/Cargo.toml", "Apache-2.0"),
            ]
        );
    }

    #[test]
    fn assigns_each_file_to_the_nearest_package_above_it() {
        let found = [
            package("", "Cargo.toml", None),
            package("crates/a", "crates/a/Cargo.toml", None),
            package("crates/a/nested", "crates/a/nested/Cargo.toml", None),
        ];
        let owner = |path| owner(&found, path).map(|package| package.directory.as_str());
        assert_eq!(owner("src/lib.rs"), Some(""));
        assert_eq!(owner("crates/a/src/lib.rs"), Some("crates/a"));
        assert_eq!(owner("crates/a/nested/src/lib.rs"), Some("crates/a/nested"));
        assert_eq!(owner("crates/ab/src/lib.rs"), Some(""));
        assert_eq!(owner("crates/a"), Some(""));
        assert_eq!(super::owner(&found[1..], "src/lib.rs"), None);
    }

    #[test]
    fn finds_relative_paths_and_directories() {
        assert_eq!(relative("crates/a/src/lib.rs", "crates/a"), "src/lib.rs");
        assert_eq!(relative("src/lib.rs", ""), "src/lib.rs");
        assert_eq!(directory("crates/a/Cargo.toml"), "crates/a");
        assert_eq!(directory("Cargo.toml"), "");
        assert!(within("a/b", "a"));
        assert!(!within("ab/c", "a"));
        assert!(within("anything", ""));
    }

    #[test]
    fn reads_identifiers_joined_by_and_only() {
        assert_eq!(identifiers("MIT").unwrap(), ["MIT"]);
        assert_eq!(
            identifiers("MIT AND Apache-2.0 and CC-BY-4.0").unwrap(),
            ["MIT", "Apache-2.0", "CC-BY-4.0"]
        );
        for expression in [
            "MIT OR Apache-2.0",
            "MIT or Apache-2.0",
            "MIT/Apache-2.0",
            "(MIT AND Apache-2.0)",
            "Apache-2.0 WITH LLVM-exception",
            "MIT AND Apache-2.0+",
        ] {
            let error = identifiers(expression).unwrap_err();
            assert!(
                error.contains("only licenses joined by `AND`"),
                "{expression}: {error}"
            );
        }
        for expression in ["", "MIT AND", "AND MIT", "MIT Apache-2.0", "MIT AND AND"] {
            let error = identifiers(expression).unwrap_err();
            assert!(
                error.contains("is not license identifiers joined by `AND`"),
                "{expression:?}: {error}"
            );
        }
    }
}
