// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Which license each file is released under, and the license files that say so: `license-<origin>.md`, for the files that come from each origin `.contributors.toml` records, at the repository root and in each package that holds some of them.

use crate::authorship::Copyright;
use crate::contributors::Contributors;
use crate::licenses::{self, Layout, License};
use crate::packages::{self, Package};
use base_markdown::normalize_markdown;
use std::collections::{BTreeMap, BTreeSet};

/// The comment that ends what `license:update` writes in an origin's license file. It keeps everything after it as it is, so notices written by hand, such as those of the changes Apache-2.0 §4(b) requires, can follow the generated list of files.
pub(crate) const MARKER: &str = "<!-- `cargo bake license:update` writes the license above this comment, and keeps what follows it. -->";

/// Each file's license: MIT, unless `.contributors.toml` attributes it to an origin.
#[derive(Debug, Default)]
pub(crate) struct Licensing {
    origins: BTreeMap<String, OriginFiles>,
}

#[derive(Debug)]
struct OriginFiles {
    license: &'static License,
    files: BTreeSet<String>,
}

impl Licensing {
    /// Read the origins from the contributions, which `.contributors.toml` checks give each origin one license and each file one origin.
    pub(crate) fn new(contributors: &Contributors) -> Self {
        let mut origins: BTreeMap<String, OriginFiles> = BTreeMap::new();
        for contribution in contributors.repository() {
            let Some(origin) = contribution.origin() else {
                continue;
            };
            origins
                .entry(origin.name.clone())
                .or_insert_with(|| OriginFiles {
                    license: origin.license,
                    files: BTreeSet::new(),
                })
                .files
                .extend(contribution.paths());
        }
        Self { origins }
    }

    /// The license of a tracked file, by its path relative to the repository root.
    pub(crate) fn license(&self, path: &str) -> &'static License {
        self.origins
            .values()
            .find(|origin| origin.files.contains(path))
            .map_or(&licenses::MIT, |origin| origin.license)
    }

    /// Every file that comes from an origin, whose authors do not hold the MIT License's copyright for it.
    pub(crate) fn origin_files(&self) -> BTreeSet<String> {
        self.origins
            .values()
            .flat_map(|origin| origin.files.iter().cloned())
            .collect()
    }

    /// The license files to write: one for each origin at the repository root, listing all its files, and one in each other package directory that holds some of them, listing those.
    pub(crate) fn documents(&self, packages: &[Package]) -> Vec<Document> {
        let mut documents = Vec::new();
        for (name, origin) in &self.origins {
            documents.push(Document::new(name, origin, "", origin.files.iter()));
            let mut by_package: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
            for file in &origin.files {
                if let Some(package) = packages::owner(packages, file)
                    && !package.directory.is_empty()
                {
                    by_package.entry(&package.directory).or_default().push(file);
                }
            }
            for (directory, files) in by_package {
                documents.push(Document::new(name, origin, directory, files.into_iter()));
            }
        }
        documents
    }

    /// Check that the license each package's manifest declares names exactly the licenses bake-license knows among those its files are released under.
    ///
    /// Identifiers bake-license does not know are left alone: they cover files it does not track, such as fonts or sounds under a Creative Commons or font license.
    pub(crate) fn check_packages(
        &self,
        packages: &[Package],
        tracked: &[String],
    ) -> Result<(), String> {
        let mut found: BTreeMap<&str, BTreeSet<&'static str>> = BTreeMap::new();
        for path in tracked {
            if let Some(package) = packages::owner(packages, path) {
                found
                    .entry(&package.directory)
                    .or_default()
                    .insert(self.license(path).identifier);
            }
        }
        for package in packages {
            let Some(expression) = &package.license else {
                continue;
            };
            let identifiers = packages::identifiers(expression)
                .map_err(|error| format!("{}: {error}", package.manifest))?;
            // SPDX matches identifiers in any case, but bake-license compares them exactly, so a known one in another case would be ignored as another license.
            if let Some((identifier, known)) = identifiers.iter().find_map(|identifier| {
                let known = licenses::LICENSES.iter().find(|license| {
                    license.identifier != *identifier
                        && license.identifier.eq_ignore_ascii_case(identifier)
                })?;
                Some((identifier, known.identifier))
            }) {
                return Err(format!(
                    "{}: `license` names {identifier:?}; write it as `{known}`, its canonical form, which bake-license compares exactly",
                    package.manifest
                ));
            }
            let declared: BTreeSet<&str> = identifiers
                .iter()
                .copied()
                .filter(|identifier| licenses::find(identifier).is_some())
                .collect();
            let actual = found.remove(package.directory.as_str()).unwrap_or_default();
            if declared == actual {
                continue;
            }
            let mut actual: Vec<&str> = actual.into_iter().collect();
            actual.sort_by_key(|identifier| (*identifier != licenses::MIT.identifier, *identifier));
            let suggested: Vec<&str> = actual
                .iter()
                .copied()
                .chain(
                    identifiers
                        .iter()
                        .copied()
                        .filter(|identifier| licenses::find(identifier).is_none()),
                )
                .collect();
            let (declaration, place) = match &package.inherited_from {
                Some(workspace) => (
                    format!("the `license` it inherits from {workspace}'s `[workspace.package]`"),
                    format!(" in {workspace}, or give the package its own"),
                ),
                None => ("its `license`".to_owned(), String::new()),
            };
            return Err(format!(
                "{}: the package's files are released under {}, but {declaration} is {expression:?}; set `license = {:?}`{place}",
                package.manifest,
                list(
                    &actual
                        .iter()
                        .map(|identifier| format!("`{identifier}`"))
                        .collect::<Vec<_>>()
                ),
                suggested.join(" AND "),
            ));
        }
        Ok(())
    }
}

/// An origin's license file, `license-<origin>.md` in a directory, and the files it lists.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Document {
    /// The file's path, relative to the repository root.
    pub(crate) path: String,
    /// The origin whose files it lists.
    pub(crate) origin: String,
    license: &'static License,
    directory: String,
    /// The files it covers, relative to the repository root.
    pub(crate) files: Vec<String>,
}

impl Document {
    fn new<'a>(
        origin: &str,
        files: &OriginFiles,
        directory: &str,
        covered: impl Iterator<Item = &'a String>,
    ) -> Self {
        let name = file_name(origin);
        Self {
            path: if directory.is_empty() {
                name
            } else {
                format!("{directory}/{name}")
            },
            origin: origin.to_owned(),
            license: files.license,
            directory: directory.to_owned(),
            files: covered.cloned().collect(),
        }
    }

    /// The file's contents: the license's heading, the copyright lines of the Git authors of the files it covers and of its origin's contributions that name them, its full text, and the list of the files, relative to its directory, then whatever follows the marker in the `existing` file.
    ///
    /// The heading is the license's title, as GitHub's license detection, licensee, needs it to be. The generated part is written as `base_markdown::normalize_markdown` writes it.
    pub(crate) fn render(
        &self,
        copyrights: &[Copyright],
        existing: Option<&str>,
    ) -> Result<String, String> {
        let kept = match existing {
            None => "",
            Some(existing) => match existing.split_once(MARKER) {
                Some((_, kept)) => kept,
                None => {
                    return Err(format!(
                        "{} was not written by `cargo bake license:update`, which would replace it; move what it says that the license file should keep into a document of its own, or below the comment `license:update` ends it with, then remove it and update again",
                        self.path
                    ));
                }
            },
        };
        let mut output = license_text(self.license, copyrights);
        output.push_str(&format!(
            "\n## Files\n\nThe license above applies to these files, which come from `{}`:\n\n",
            self.origin
        ));
        for file in &self.files {
            output.push_str("- ");
            output.push_str(&code(packages::relative(file, &self.directory)));
            output.push('\n');
        }
        output.push('\n');
        output.push_str(MARKER);
        output.push('\n');
        let mut output =
            normalize_markdown(&output).expect("the license document is valid Markdown");
        // The marker ends the normalized part, so the kept part follows it directly, with its own blank lines.
        let end = output.trim_end_matches('\n').len();
        output.truncate(end);
        output.push_str(if kept.is_empty() { "\n" } else { kept });
        Ok(output)
    }
}

/// The start of a license file, before `base_markdown::normalize_markdown` writes it: the license's title, the copyright lines, one per line, its text, as its layout says, and the line ending its terms, if it has one.
pub(crate) fn license_text(license: &License, copyrights: &[Copyright]) -> String {
    let mut output = format!("{}\n\n", license.title);
    for copyright in copyrights {
        output.push_str(&copyright.statement());
        output.push_str("  \n");
    }
    if !copyrights.is_empty() {
        output.push('\n');
    }
    match license.layout {
        Layout::CodeBlock(info) => {
            output.push_str(&format!("```{info}\n"));
            output.push_str(license.text);
            output.push_str("```\n");
        }
        Layout::Paragraphs => output.push_str(license.text),
    }
    if let Some(end) = license.end {
        output.push_str(&format!("\n{end}\n"));
    }
    output
}

/// The license file of an origin's files: `license-<origin>.md`, which licensee reads as a license file.
fn file_name(origin: &str) -> String {
    format!("license-{origin}.md")
}

/// The origin whose license file this would be, named `license-<origin>.md`.
pub(crate) fn document_origin(path: &str) -> Option<&str> {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    name.strip_prefix("license-")
        .and_then(|name| name.strip_suffix(".md"))
        .filter(|name| crate::contributors::is_origin_name(name))
}

/// The comment that ends `license.md` when other license files exist, telling its readers where the other licenses are. licensee strips HTML comments, so `license.md` is still detected as the MIT License.
pub(crate) fn pointer(documents: &[Document]) -> Option<String> {
    let names: Vec<String> = documents
        .iter()
        .filter(|document| document.directory.is_empty())
        .map(|document| document.path.clone())
        .collect();
    let verb = if names.len() == 1 { "lists" } else { "list" };
    (!names.is_empty()).then(|| {
        format!(
            "<!-- Some files are released under other licenses, which {} {verb}. -->",
            list(&names)
        )
    })
}

/// "a", "a and b", or "a, b and c".
fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A code span holding `text`, fenced with more backticks than any run it holds.
fn code(text: &str) -> String {
    let longest = text
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let padding = if longest > 0 { " " } else { "" };
    format!("{fence}{padding}{text}{padding}{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::GitRepository;

    fn licensing(contents: &str, files: &[&str]) -> Licensing {
        let repository = GitRepository::new();
        for file in files {
            repository.write(file, "\n");
        }
        repository.commit(
            "Alice",
            "alice@example.com",
            "2026-01-02T03:04:05+00:00",
            "Add files",
        );
        repository.write(".contributors.toml", contents);
        Licensing::new(&Contributors::load(repository.root()).unwrap())
    }

    fn package(directory: &str, license: Option<&str>) -> Package {
        Package {
            directory: directory.to_owned(),
            manifest: if directory.is_empty() {
                "Cargo.toml".to_owned()
            } else {
                format!("{directory}/Cargo.toml")
            },
            license: license.map(str::to_owned),
            inherited_from: None,
        }
    }

    const AUTOBAHN: &str = "[[contribution]]\npaths = [\"crates/suite/src/a.rs\", \"crates/suite/data/a.json\", \"tools/port.py\"]\norigin = \"autobahn\"\nlicense = \"Apache-2.0\"\ntime = 2011-01-01\nauthor = { name = \"typedef int GmbH\" }\n";
    const FILES: [&str; 5] = [
        "crates/suite/src/a.rs",
        "crates/suite/data/a.json",
        "crates/suite/src/b.rs",
        "tools/port.py",
        "src/lib.rs",
    ];

    #[test]
    fn gives_origin_files_their_license_and_every_other_file_mit() {
        let licensing = licensing(AUTOBAHN, &FILES);
        assert_eq!(
            licensing.license("crates/suite/src/a.rs"),
            &licenses::APACHE_2_0
        );
        assert_eq!(licensing.license("tools/port.py"), &licenses::APACHE_2_0);
        assert_eq!(licensing.license("crates/suite/src/b.rs"), &licenses::MIT);
        assert_eq!(
            licensing.origin_files().into_iter().collect::<Vec<_>>(),
            [
                "crates/suite/data/a.json",
                "crates/suite/src/a.rs",
                "tools/port.py"
            ]
        );
        assert!(Licensing::default().origin_files().is_empty());
    }

    #[test]
    fn writes_a_license_file_at_the_root_and_in_each_package_with_origin_files() {
        let licensing = licensing(AUTOBAHN, &FILES);
        let packages = [package("", None), package("crates/suite", None)];
        let documents = licensing.documents(&packages);
        assert_eq!(
            documents
                .iter()
                .map(|document| (document.path.as_str(), document.files.clone()))
                .collect::<Vec<_>>(),
            [
                (
                    "license-autobahn.md",
                    vec![
                        "crates/suite/data/a.json".to_owned(),
                        "crates/suite/src/a.rs".to_owned(),
                        "tools/port.py".to_owned()
                    ]
                ),
                (
                    "crates/suite/license-autobahn.md",
                    vec![
                        "crates/suite/data/a.json".to_owned(),
                        "crates/suite/src/a.rs".to_owned()
                    ]
                ),
            ]
        );
        // Without packages, only the root file is written.
        assert_eq!(licensing.documents(&[]).len(), 1);
    }

    #[test]
    fn renders_the_heading_copyrights_text_and_files_and_keeps_what_follows_the_marker() {
        let licensing = licensing(AUTOBAHN, &FILES);
        let documents = licensing.documents(&[package("crates/suite", None)]);
        let copyrights = [
            Copyright::new(2011, 2024, "typedef int GmbH"),
            Copyright::new(2026, 2026, "Samuel Williams"),
        ];
        let rendered = documents[1].render(&copyrights, None).unwrap();
        let expected_start = "# Apache License\n\nVersion 2.0, January 2004\n\nCopyright, 2011-2024, by typedef int GmbH.\\\nCopyright, 2026, by Samuel Williams.\n\n```text\n   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION\n";
        assert!(rendered.starts_with(expected_start), "{rendered}");
        let expected_end = format!(
            "   END OF TERMS AND CONDITIONS\n```\n\n## Files\n\nThe license above applies to these files, which come from `autobahn`:\n\n- `data/a.json`\n- `src/a.rs`\n\n{MARKER}\n"
        );
        assert!(rendered.ends_with(&expected_end), "{rendered}");
        assert_eq!(normalize_markdown(&rendered).unwrap(), rendered);

        // What follows the marker is kept, however it is written, and the generated part above it is replaced.
        let edited = rendered.replace("Copyright, 2026", "Copyright, 1999")
            + "\n## The changes\n\nSamuel Williams changed them.  \nKept *as is*.\n";
        let updated = documents[1].render(&copyrights, Some(&edited)).unwrap();
        assert_eq!(
            updated,
            format!(
                "{rendered}\n## The changes\n\nSamuel Williams changed them.  \nKept *as is*.\n"
            )
        );
        assert_eq!(
            documents[1].render(&copyrights, Some(&updated)).unwrap(),
            updated
        );
        // The first marker ends the generated part, so a second one, quoted below it, is kept with the rest, and a marker without a line ending after it is kept too.
        let quoted = format!("{rendered}\nThe comment above reads:\n\n{MARKER}\n");
        assert_eq!(
            documents[1].render(&copyrights, Some(&quoted)).unwrap(),
            quoted
        );
        let unterminated = rendered.trim_end_matches('\n');
        assert_eq!(
            documents[1]
                .render(&copyrights, Some(unterminated))
                .unwrap(),
            rendered
        );

        // A file without copyright lines goes straight to the text, and the root file lists paths from the root.
        let root = documents[0].render(&[], None).unwrap();
        assert!(
            root.starts_with("# Apache License\n\nVersion 2.0, January 2004\n\n```text\n"),
            "{root}"
        );
        assert!(
            root.contains("- `crates/suite/src/a.rs`\n- `tools/port.py`\n"),
            "{root}"
        );
    }

    #[test]
    fn renders_the_zlib_license_as_licensee_detects_it() {
        let document = Document {
            path: "license-zlib-rs.md".to_owned(),
            origin: "zlib-rs".to_owned(),
            license: &licenses::ZLIB,
            directory: String::new(),
            files: vec!["src/a.rs".to_owned(), "src/b.rs".to_owned()],
        };
        let rendered = document
            .render(&[Copyright::new(2024, 2025, "Folkert de Vries")], None)
            .unwrap();
        // licensee keeps a code block's info string as a word of the text, and counts the list of files against the license unless a line ending the terms comes before it.
        assert_eq!(
            rendered,
            format!(
                "# zlib License\n\nCopyright, 2024-2025, by Folkert de Vries.\n\n```\n{}```\n\n*End of terms and conditions*\n\n## Files\n\nThe license above applies to these files, which come from `zlib-rs`:\n\n- `src/a.rs`\n- `src/b.rs`\n\n{MARKER}\n",
                licenses::ZLIB.text
            )
        );
        assert_eq!(normalize_markdown(&rendered).unwrap(), rendered);
    }

    #[test]
    fn refuses_to_replace_a_license_file_it_did_not_write() {
        let licensing = licensing(AUTOBAHN, &FILES);
        let documents = licensing.documents(&[]);
        let error = documents[0]
            .render(&[], Some("# Apache License 2.0\n\nWritten by hand.\n"))
            .unwrap_err();
        assert!(
            error.starts_with("license-autobahn.md was not written by `cargo bake license:update`"),
            "{error}"
        );
    }

    #[test]
    fn renders_unformatted_texts_as_paragraphs() {
        let document = Document {
            path: "license-x.md".to_owned(),
            origin: "x".to_owned(),
            license: &licenses::MIT,
            directory: String::new(),
            files: vec!["a.rs".to_owned()],
        };
        let rendered = document.render(&[], None).unwrap();
        assert!(
            rendered.starts_with("# MIT License\n\nPermission is hereby granted, free of charge, to any person obtaining a copy of this software"),
            "{rendered}"
        );
        assert!(rendered.contains("SOFTWARE.\n\n## Files\n"), "{rendered}");
    }

    #[test]
    fn writes_file_names_in_code_spans_that_hold_them() {
        assert_eq!(code("src/a.rs"), "`src/a.rs`");
        assert_eq!(code("src/a`b.rs"), "`` src/a`b.rs ``");
        assert_eq!(code("``a"), "``` ``a ```");
        let document = Document {
            path: "license-x.md".to_owned(),
            origin: "x".to_owned(),
            license: &licenses::APACHE_2_0,
            directory: String::new(),
            files: vec![
                "`a.rs".to_owned(),
                "b*_[c].rs".to_owned(),
                "d<e>&f.rs".to_owned(),
            ],
        };
        let rendered = document.render(&[], None).unwrap();
        assert!(
            rendered.contains("- `` `a.rs ``\n- `b*_[c].rs`\n- `d<e>&f.rs`\n"),
            "{rendered}"
        );
        assert_eq!(normalize_markdown(&rendered).unwrap(), rendered);
    }

    #[test]
    fn points_license_md_to_the_root_license_files() {
        let licensing = licensing(AUTOBAHN, &FILES);
        let documents = licensing.documents(&[package("crates/suite", None)]);
        assert_eq!(
            pointer(&documents).unwrap(),
            "<!-- Some files are released under other licenses, which license-autobahn.md lists. -->"
        );
        assert_eq!(pointer(&[]), None);
        let two = licensing_with_two_origins();
        assert_eq!(two.license("crates/suite/src/a.rs"), &licenses::APACHE_2_0);
        assert_eq!(two.license("crates/suite/src/b.rs"), &licenses::MIT);
        let several = two.documents(&[]);
        assert_eq!(
            pointer(&several).unwrap(),
            "<!-- Some files are released under other licenses, which license-autobahn.md and license-hpack.md list. -->"
        );
        assert_eq!(
            list(&["a".to_owned(), "b".to_owned(), "c".to_owned()]),
            "a, b and c"
        );
        assert_eq!(list(&[]), "");
    }

    fn licensing_with_two_origins() -> Licensing {
        // A contribution without an origin, here to an origin's file, gives no file a license.
        licensing(
            &format!(
                "{AUTOBAHN}\n[[contribution]]\npath = \"src/lib.rs\"\norigin = \"hpack\"\nlicense = \"Apache-2.0\"\ntime = 2013-01-01\nauthor = {{ name = \"Ilya\" }}\n\n[[contribution]]\npath = \"crates/suite/src/a.rs\"\ntime = 2014-01-01\nauthor = {{ name = \"Later\" }}\n"
            ),
            &FILES,
        )
    }

    #[test]
    fn names_origin_license_files() {
        assert_eq!(document_origin("license-autobahn.md"), Some("autobahn"));
        assert_eq!(
            document_origin("crates/a/license-protocol-hpack.md"),
            Some("protocol-hpack")
        );
        for path in [
            "license.md",
            "license-.md",
            "license-Apache.md",
            "license-a.txt",
            "crates/license-a/readme.md",
            "LICENSE-a.md",
        ] {
            assert_eq!(document_origin(path), None, "{path}");
        }
    }

    #[test]
    fn checks_that_each_package_declares_its_files_licenses() {
        let licensing = licensing(AUTOBAHN, &FILES);
        let tracked: Vec<String> = FILES.iter().map(|file| (*file).to_owned()).collect();
        let check = |packages: &[Package]| licensing.check_packages(packages, &tracked);

        // `tools/port.py` comes from the origin too, and belongs to the root package.
        assert!(
            check(&[
                package("", Some("MIT AND Apache-2.0")),
                package("crates/suite", Some("MIT AND Apache-2.0"))
            ])
            .is_ok()
        );
        assert_eq!(
            check(&[
                package("", Some("MIT")),
                package("crates/suite", Some("MIT AND Apache-2.0"))
            ])
            .unwrap_err(),
            "Cargo.toml: the package's files are released under `MIT` and `Apache-2.0`, but its `license` is \"MIT\"; set `license = \"MIT AND Apache-2.0\"`"
        );
        // Identifiers bake-license does not know are left alone, and packages without a license are not checked.
        assert!(
            check(&[
                package("", None),
                package("crates/suite", Some("Apache-2.0 AND CC-BY-4.0 AND MIT"))
            ])
            .is_ok()
        );

        assert_eq!(
            check(&[package("crates/suite", Some("MIT AND CC-BY-4.0"))]).unwrap_err(),
            "crates/suite/Cargo.toml: the package's files are released under `MIT` and `Apache-2.0`, but its `license` is \"MIT AND CC-BY-4.0\"; set `license = \"MIT AND Apache-2.0 AND CC-BY-4.0\"`"
        );
        assert_eq!(
            check(&[package("tools", Some("MIT"))]).unwrap_err(),
            "tools/Cargo.toml: the package's files are released under `Apache-2.0`, but its `license` is \"MIT\"; set `license = \"Apache-2.0\"`"
        );
        assert_eq!(
            check(&[package("", Some("MIT OR Apache-2.0"))]).unwrap_err(),
            "Cargo.toml: bake-license gives each file one license, so it checks only licenses joined by `AND`, but `license` is \"MIT OR Apache-2.0\""
        );
        // A known license in another case is refused, not ignored as another license.
        for (identifier, known) in [("mit", "MIT"), ("APACHE-2.0", "Apache-2.0")] {
            assert_eq!(
                check(&[package(
                    "",
                    Some(&format!("MIT AND Apache-2.0 AND {identifier}"))
                )])
                .unwrap_err(),
                format!(
                    "Cargo.toml: `license` names {identifier:?}; write it as `{known}`, its canonical form, which bake-license compares exactly"
                )
            );
        }
        // An inherited license is fixed in its workspace.
        assert_eq!(
            check(&[
                package("", Some("MIT AND Apache-2.0")),
                Package {
                    inherited_from: Some("Cargo.toml".to_owned()),
                    ..package("crates/suite", Some("MIT"))
                }
            ])
            .unwrap_err(),
            "crates/suite/Cargo.toml: the package's files are released under `MIT` and `Apache-2.0`, but the `license` it inherits from Cargo.toml's `[workspace.package]` is \"MIT\"; set `license = \"MIT AND Apache-2.0\"` in Cargo.toml, or give the package its own"
        );
    }
}
