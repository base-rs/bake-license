// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use crate::authorship::{self, Copyright, History};
use crate::contributors::Contributors;
use crate::licenses;
use crate::licensing::{self, Licensing};
use crate::packages;
use crate::source;
use bake::{Error, Result};
use base_markdown::{
    Document, ParseOptions, normalize_markdown,
    stream::{EventKind, Tag},
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

use crate::UpdateSummary;

/// Refresh `license.md` and each origin's `license-<origin>.md`, remove the README's License section, and rewrite tracked Rust source headers from the authorship of `root`: its Git history and the contributions recorded in `.contributors.toml`.
///
/// Nothing is written when a package's `license` does not match its files' licenses, or an origin's license file was not written by `license:update`, or is left where its origin has no files.
pub fn update(root: &Path) -> Result<UpdateSummary> {
    update_in(root, History::commits(), &mut FileOperations)
}

/// Update as [`update`] does, for the history that HEAD's branch will have once it is squash-merged onto `onto`, such as `origin/main`, now, so that [`check_squashed`] passes.
///
/// The squash commit is by every author and co-author of the commits since the merge base of HEAD and `onto`, in the current year in UTC, and changes the files that differ between that base and HEAD, and those that this update changes, which become part of it.
pub fn update_squashed(root: &Path, onto: &str) -> Result<UpdateSummary> {
    update_in(root, History::squash(root, onto)?, &mut FileOperations)
}

/// List the files, relative to `root`, that [`update`] would change, without writing any.
///
/// Authorship comes from the Git history, so a shallow clone is refused rather than checked against partial history.
pub fn check(root: &Path) -> Result<Vec<PathBuf>> {
    refuse_shallow(root)?;
    changes(root, &mut History::commits())
}

/// List the files, relative to `root`, that [`update_squashed`] would change, without writing any: those whose headers the history that HEAD's branch will have once it is squash-merged onto `onto` does not give, as the check of a pull request that will be squash-merged needs.
///
/// A shallow clone is refused, as by [`check`], and so is a checkout without `onto`.
pub fn check_squashed(root: &Path, onto: &str) -> Result<Vec<PathBuf>> {
    refuse_shallow(root)?;
    changes(root, &mut History::squash(root, onto)?)
}

fn refuse_shallow(root: &Path) -> Result<()> {
    if authorship::is_shallow(root)? {
        return Err(Error::new(
            "the license check needs the full Git history, but this is a shallow clone; fetch it with `git fetch --unshallow`, or check out with `fetch-depth: 0` in GitHub Actions",
        ));
    }
    Ok(())
}

fn update_in(
    root: &Path,
    mut history: History,
    operations: &mut impl UpdateOperations,
) -> Result<UpdateSummary> {
    if history.is_squash() {
        changes(root, &mut history)?;
    }
    update_with(root, &history, operations)
}

/// The files, relative to `root`, that an update from `history` would change.
///
/// For a squash merge, the files it changes are part of the squash commit too, so it counts them as changed by it and looks again, until it changes no other file.
fn changes(root: &Path, history: &mut History) -> Result<Vec<PathBuf>> {
    loop {
        let mut operations = CheckOperations::default();
        update_with(root, history, &mut operations)?;
        let changed: Vec<PathBuf> = operations
            .changed
            .into_iter()
            .map(|path| path.strip_prefix(root).map(Path::to_owned).unwrap_or(path))
            .collect();
        let paths: Vec<String> = changed
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if !history.touch(paths.iter().map(String::as_str)) {
            return Ok(changed);
        }
    }
}

trait UpdateOperations {
    fn contributors(&mut self, root: &Path) -> Result<Contributors> {
        Contributors::load(root)
    }

    fn repository(
        &mut self,
        root: &Path,
        history: &History,
        contributors: &Contributors,
        excluded: &BTreeSet<String>,
    ) -> Result<Vec<Copyright>> {
        authorship::repository(root, history, contributors, excluded)
    }

    fn rust_files(&mut self, root: &Path) -> Result<Vec<String>> {
        authorship::rust_files(root)
    }

    fn tracked_files(&mut self, root: &Path) -> Result<Vec<String>> {
        authorship::tracked_files(root)
    }

    fn history(&mut self, root: &Path, history: &History, path: &Path) -> Result<Vec<Copyright>> {
        authorship::history(root, history, path)
    }

    fn read_file(&mut self, path: &Path) -> Result<String> {
        Ok(fs::read_to_string(path)?)
    }

    fn replace_if_changed(&mut self, path: &Path, contents: &str) -> Result<bool> {
        replace_if_changed(path, contents)
    }
}

struct FileOperations;

impl UpdateOperations for FileOperations {}

/// Records the files an update would change instead of writing them.
#[derive(Default)]
struct CheckOperations {
    changed: Vec<PathBuf>,
}

impl UpdateOperations for CheckOperations {
    fn replace_if_changed(&mut self, path: &Path, contents: &str) -> Result<bool> {
        let changed = match fs::read_to_string(path) {
            Ok(existing) => existing != contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
        };
        if changed {
            self.changed.push(path.to_owned());
        }
        Ok(changed)
    }
}

fn update_with(
    root: &Path,
    history: &History,
    operations: &mut impl UpdateOperations,
) -> Result<UpdateSummary> {
    // Load recorded contributions once; every file's lookup filters them.
    let contributors = operations.contributors(root)?;
    history.check_history_end(root, contributors.history_end())?;
    let licensing = Licensing::new(&contributors);
    let tracked = operations.tracked_files(root)?;
    // bake-license leaves out the files under `vendor`, `target` and `.git`, so it could neither write their headers nor check their packages.
    let project_files: HashSet<&str> = tracked.iter().map(String::as_str).collect();
    if let Some(path) = licensing
        .origin_files()
        .into_iter()
        .find(|path| !project_files.contains(path.as_str()))
    {
        return Err(Error::new(format!(
            ".contributors.toml: {path:?} comes from an origin, but bake-license leaves out files under `vendor`, `target` and `.git`; record only the project's own files"
        )));
    }

    // A manifest that is not UTF-8, like one that is not TOML, is no package Cargo can build, such as a test fixture, so it is left out rather than failing the update.
    let mut manifests = BTreeMap::new();
    for path in tracked
        .iter()
        .filter(|path| path.rsplit('/').next() == Some("Cargo.toml"))
    {
        match fs::read(root.join(path)) {
            Ok(contents) => {
                if let Ok(contents) = String::from_utf8(contents) {
                    manifests.insert(path.clone(), contents);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::new(format!("{path}: {error}"))),
        }
    }
    let packages = packages::packages(&manifests);
    licensing
        .check_packages(&packages, &tracked)
        .map_err(Error::new)?;

    let documents = licensing.documents(&packages);
    check_stale_documents(root, &tracked, &documents)?;

    // Each file's Git history, found once, for its own header and for the license files that cover it.
    let mut copyrights = FileCopyrights {
        root,
        history,
        found: HashMap::new(),
    };

    // Render every license file before writing any, so that one that `license:update` did not write leaves the repository as it was.
    let mut rendered = Vec::new();
    for document in &documents {
        let existing = read_existing(root, &document.path)?;
        // The Git history of the files it covers, and the contributions of its origin that name them; contributions without an origin are MIT work, which `license.md` lists.
        let mut covered = Vec::new();
        for file in &document.files {
            covered.extend(copyrights.history(operations, file)?);
            covered.extend(
                contributors
                    .file(Path::new(file))
                    .filter(|contribution| {
                        contribution
                            .origin()
                            .is_some_and(|origin| origin.name == document.origin)
                    })
                    .map(Copyright::of),
            );
        }
        let contents = document
            .render(&authorship::merge(&covered), existing.as_deref())
            .map_err(Error::new)?;
        rendered.push((root.join(&document.path), contents));
    }

    let repository_copyrights =
        operations.repository(root, history, &contributors, &licensing.origin_files())?;
    let mut summary = UpdateSummary::default();

    let license_path = root.join("license.md");
    let license = license_document(
        &repository_copyrights,
        licensing::pointer(&documents).as_deref(),
    );
    if operations.replace_if_changed(&license_path, &license)? {
        summary.files_changed += 1;
    }

    let readme_path = root.join("readme.md");
    if readme_path.is_file() {
        let readme = operations.read_file(&readme_path)?;
        let updated = remove_license_section(&readme);
        if operations.replace_if_changed(&readme_path, &updated)? {
            summary.files_changed += 1;
        }
    }

    for (path, contents) in rendered {
        if operations.replace_if_changed(&path, &contents)? {
            summary.files_changed += 1;
        }
    }

    for relative_path in operations.rust_files(root)? {
        let path = root.join(&relative_path);
        if !path.is_file() {
            continue;
        }

        let mut file_copyrights = copyrights.history(operations, &relative_path)?;
        file_copyrights.extend(
            contributors
                .file(Path::new(&relative_path))
                .map(Copyright::of),
        );
        let file_copyrights = authorship::merge(&file_copyrights);
        if file_copyrights.is_empty() {
            continue;
        }

        let contents = operations
            .read_file(&path)
            .map_err(|error| Error::new(format!("{}: {error}", path.display())))?;
        if source::is_generated(&contents) {
            continue;
        }
        let updated = source::update_source(
            &contents,
            licensing.license(&relative_path),
            &file_copyrights,
        );
        if operations.replace_if_changed(&path, &updated)? {
            summary.files_changed += 1;
        }
        summary.source_files += 1;
    }

    Ok(summary)
}

/// Each file's Git history, found once, since a file an origin's license files cover is listed at the root and in its package, and its Rust header needs it too.
struct FileCopyrights<'a> {
    root: &'a Path,
    history: &'a History,
    found: HashMap<String, Vec<Copyright>>,
}

impl FileCopyrights<'_> {
    fn history(
        &mut self,
        operations: &mut impl UpdateOperations,
        path: &str,
    ) -> Result<Vec<Copyright>> {
        if let Some(copyrights) = self.found.get(path) {
            return Ok(copyrights.clone());
        }
        let copyrights = operations.history(self.root, self.history, Path::new(path))?;
        self.found.insert(path.to_owned(), copyrights.clone());
        Ok(copyrights)
    }
}

/// Fail on a license file that `license:update` wrote for an origin that no longer has files where it is, so that it is removed rather than left describing files it no longer covers, such as one left in a directory that is no longer a package.
///
/// Only tracked `license-<origin>.md` files that hold the marker that ends what `license:update` writes are its own; others, such as a hand-written license for a package's fonts, are left alone. One that is not UTF-8 is not its own either, since it writes UTF-8.
fn check_stale_documents(
    root: &Path,
    tracked: &[String],
    documents: &[licensing::Document],
) -> Result<()> {
    let expected: BTreeSet<&str> = documents
        .iter()
        .map(|document| document.path.as_str())
        .collect();
    for path in tracked {
        let Some(origin) = licensing::document_origin(path) else {
            continue;
        };
        if expected.contains(path.as_str()) {
            continue;
        }
        let contents = match fs::read(root.join(path)) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::new(format!("{path}: {error}"))),
        };
        if String::from_utf8(contents).is_ok_and(|contents| contents.contains(licensing::MARKER)) {
            return Err(Error::new(format!(
                "{path} is the license file of origin `{origin}`, but `.contributors.toml` attributes no file there to it; remove it, or record the files there that come from `{origin}`"
            )));
        }
    }
    Ok(())
}

/// Render `license.md` as `base_markdown::normalize_markdown` writes it, the normalization the Base project release hook applies afterwards, so normalizing leaves the file unchanged and [`check`] agrees with the released file.
///
/// The `pointer`, when other license files exist, ends it, as an HTML comment, which GitHub's license detection ignores.
fn license_document(copyrights: &[Copyright], pointer: Option<&str>) -> String {
    let mut output = licensing::license_text(&licenses::MIT, copyrights);
    if let Some(pointer) = pointer {
        output.push('\n');
        output.push_str(pointer);
        output.push('\n');
    }
    normalize_markdown(&output).expect("the license document is valid Markdown")
}

/// Read a file by its path relative to `root`, or `None` when it does not exist.
fn read_existing(root: &Path, path: &str) -> Result<Option<String>> {
    match fs::read_to_string(root.join(path)) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::new(format!("{path}: {error}"))),
    }
}

fn remove_license_section(source: &str) -> String {
    let document = Document::parse(source, &ParseOptions::default())
        .expect("the built-in Markdown parser produces a valid document");
    let mut children = document.children(document.root());
    let mut output = String::with_capacity(source.len());
    let mut copied_until = 0;
    while let Some(id) = children.next() {
        let node = document.node(id).unwrap();
        let EventKind::Start(Tag::Heading(level)) = node.kind else {
            continue;
        };
        let text = document.text_content(id);
        let title = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix(['\r', '\n']))
            .unwrap_or(&text);
        if !title.eq_ignore_ascii_case("license") || node.span.start < copied_until {
            continue;
        }
        let end = children
            .clone()
            .find_map(|next| {
                let node = document.node(next).unwrap();
                match node.kind {
                    EventKind::Start(Tag::Heading(next_level)) if next_level <= level => {
                        Some(node.span.start)
                    }
                    _ => None,
                }
            })
            .unwrap_or(source.len());
        output.push_str(&source[copied_until..node.span.start]);
        copied_until = end;
    }
    output.push_str(&source[copied_until..]);
    output
}

fn replace_if_changed(path: &Path, contents: &str) -> Result<bool> {
    replace_if_changed_using(path, contents, write_temporary_file)
}

fn replace_if_changed_using(
    path: &Path,
    contents: &str,
    replace: impl FnOnce(NamedTempFile, &Path, &str) -> Result<()>,
) -> Result<bool> {
    let target_path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    match fs::read_to_string(&target_path) {
        Ok(existing) if existing == contents => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::from(error)),
    }

    let parent = target_path
        .parent()
        .ok_or_else(|| Error::new("updated file has no parent directory"))?;
    let temporary = NamedTempFile::new_in(parent)?;
    replace(temporary, &target_path, contents)?;
    Ok(true)
}

trait TemporaryReplacementFile: Write + Sized {
    fn set_permissions(&self, permissions: fs::Permissions) -> std::io::Result<()>;
    fn sync_all(&self) -> std::io::Result<()>;
    fn persist(self, path: &Path) -> std::io::Result<()>;
}

impl TemporaryReplacementFile for NamedTempFile {
    fn set_permissions(&self, permissions: fs::Permissions) -> std::io::Result<()> {
        self.as_file().set_permissions(permissions)
    }

    fn sync_all(&self) -> std::io::Result<()> {
        self.as_file().sync_all()
    }

    fn persist(self, path: &Path) -> std::io::Result<()> {
        NamedTempFile::persist(self, path)
            .map(|_| ())
            .map_err(|error| error.error)
    }
}

fn write_temporary_file<T: TemporaryReplacementFile>(
    mut temporary: T,
    path: &Path,
    contents: &str,
) -> Result<()> {
    temporary.write_all(contents.as_bytes())?;
    if let Ok(metadata) = fs::metadata(path) {
        temporary.set_permissions(metadata.permissions())?;
    }
    temporary.sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorship::Copyright;
    use crate::test_support::{GitRepository, assert_success};
    use std::fs;
    use tempfile::tempdir;

    struct FailingOperations {
        failure: &'static str,
    }

    impl FailingOperations {
        fn error(&self, operation: &str) -> Result<()> {
            if self.failure == operation {
                Err(Error::new(format!("injected {operation} failure")))
            } else {
                Ok(())
            }
        }
    }

    impl UpdateOperations for FailingOperations {
        fn contributors(&mut self, _root: &Path) -> Result<Contributors> {
            self.error("contributors")?;
            Ok(Contributors::default())
        }

        fn repository(
            &mut self,
            _root: &Path,
            _history: &History,
            _contributors: &Contributors,
            _excluded: &BTreeSet<String>,
        ) -> Result<Vec<Copyright>> {
            self.error("repository")?;
            Ok(Vec::new())
        }

        fn tracked_files(&mut self, _root: &Path) -> Result<Vec<String>> {
            self.error("tracked-files")?;
            Ok(Vec::new())
        }

        fn rust_files(&mut self, _root: &Path) -> Result<Vec<String>> {
            self.error("rust-files")?;
            if matches!(self.failure, "file" | "replace-source") {
                Ok(vec!["src/lib.rs".to_owned()])
            } else {
                Ok(Vec::new())
            }
        }

        fn history(
            &mut self,
            _root: &Path,
            _history: &History,
            _path: &Path,
        ) -> Result<Vec<Copyright>> {
            self.error("file")?;
            Ok(vec![Copyright::new(2024, 2024, "Alice")])
        }

        fn replace_if_changed(&mut self, path: &Path, _contents: &str) -> Result<bool> {
            let filename = path.file_name().and_then(|filename| filename.to_str());
            let failure = match filename {
                Some("license.md") => "replace-license",
                Some("readme.md") => "replace-readme",
                Some("lib.rs") => "replace-source",
                _ => "",
            };
            self.error(failure)?;
            Ok(false)
        }
    }

    #[test]
    fn removes_the_license_section_until_the_next_equal_or_higher_heading() {
        let document = "# Project\n\n## License\n\nMIT terms.\n\n### Details\n\nMore terms.\n\n## Usage\n\nUse the project.\n";
        assert_eq!(
            remove_license_section(document),
            "# Project\n\n## Usage\n\nUse the project.\n"
        );
    }

    #[test]
    fn leaves_license_text_inside_html_blocks_untouched() {
        let document = "# Project\n\n<div>\n## License\n</div>\n\n## Usage\n\nUse the project.\n";
        assert_eq!(remove_license_section(document), document);
    }

    #[test]
    fn leaves_documents_without_a_license_heading_untouched() {
        let document = "# Project\n\n## Usage\n\nUse the project.\n";
        assert_eq!(remove_license_section(document), document);
    }

    #[test]
    fn removes_case_insensitive_license_sections_through_the_end_of_a_document() {
        let document = "# Project\n\n## LICENSE\n\nMIT terms.\n";
        assert_eq!(remove_license_section(document), "# Project\n\n");
    }

    #[test]
    fn ignores_license_headings_nested_inside_a_removed_section() {
        let document =
            "# Project\n\n## License\n\n### License\n\nNested terms.\n\n## Usage\n\nUse it.\n";
        assert_eq!(
            remove_license_section(document),
            "# Project\n\n## Usage\n\nUse it.\n"
        );
    }

    #[test]
    fn removes_formatted_license_headings_and_preserves_nested_headings() {
        for ending in ["\n", "\r", "\r\n"] {
            let source = "# Project\n\n> ## License\n> Quoted terms.\n\n## **Lic&#101;nse**\n\nTerms.\n\n## Usage\n".replace('\n', ending);
            let expected =
                "# Project\n\n> ## License\n> Quoted terms.\n\n## Usage\n".replace('\n', ending);
            assert_eq!(remove_license_section(&source), expected);
        }
    }

    #[test]
    fn renders_license_copyrights_with_an_optional_author_section() {
        let empty = license_document(&[], None);
        assert!(empty.starts_with("# MIT License\n\nPermission is hereby granted"));

        let with_authors = license_document(
            &[
                Copyright::new(2020, 2020, "Alice"),
                Copyright::new(2021, 2024, "Bob."),
            ],
            None,
        );
        assert!(with_authors.starts_with(
            "# MIT License\n\nCopyright, 2020, by Alice.\\\nCopyright, 2021-2024, by Bob.\n\nPermission is hereby granted, free of charge, to any person obtaining a copy of this software"
        ));
        assert!(
            with_authors
                .contains("subject to the following conditions:\n\nThe above copyright notice")
        );
        assert!(with_authors.ends_with("DEALINGS IN THE SOFTWARE.\n"));
        assert_eq!(with_authors.lines().count(), 10);

        let single = license_document(&[Copyright::new(2026, 2026, "Alice")], None);
        assert!(single.starts_with("# MIT License\n\nCopyright, 2026, by Alice.\n\nPermission"));
    }

    #[test]
    fn normalization_keeps_the_pointer_to_other_license_files_unchanged() {
        for pointer in [
            "<!-- Some files are released under other licenses, which license-autobahn.md lists. -->",
            "<!-- Some files are released under other licenses, which license-a-b.md, license-c.md and license-d2.md list. -->",
        ] {
            for copyrights in [Vec::new(), vec![Copyright::new(2026, 2026, "Alice")]] {
                let document = license_document(&copyrights, Some(pointer));
                assert!(
                    document.ends_with(&format!("SOFTWARE.\n\n{pointer}\n")),
                    "{document}"
                );
                assert_eq!(normalize_markdown(&document).unwrap(), document);
            }
        }
    }

    #[test]
    fn renders_license_documents_that_normalization_leaves_unchanged() {
        for copyrights in [
            Vec::new(),
            vec![Copyright::new(2026, 2026, "Alice")],
            vec![
                Copyright::new(2021, 2021, "jane_doe"),
                Copyright::new(2022, 2026, "*Star* & <Co>"),
                Copyright::new(2026, 2026, "[Bracket](Name)"),
            ],
        ] {
            let document = license_document(&copyrights, None);
            assert_eq!(normalize_markdown(&document).unwrap(), document);
        }
    }

    #[test]
    fn updates_license_readme_and_tracked_sources_idempotently() {
        let repository = GitRepository::new();
        repository.write(
            "readme.md",
            "# Project\n\n## License\n\nMIT terms.\n\n## Usage\n\nUse the project.\n",
        );
        repository.write(
            "src/lib.rs",
            "//! Module documentation.\npub fn example() {}\n",
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add project files",
        );

        let first = update(repository.root()).unwrap();
        assert_eq!(
            first,
            UpdateSummary {
                source_files: 1,
                files_changed: 3,
            }
        );
        assert!(
            fs::read_to_string(repository.root().join("license.md"))
                .unwrap()
                .starts_with("# MIT License\n\nCopyright, 2024, by Alice.")
        );
        assert_eq!(
            fs::read_to_string(repository.root().join("readme.md")).unwrap(),
            "# Project\n\n## Usage\n\nUse the project.\n"
        );
        assert!(
            fs::read_to_string(repository.root().join("src/lib.rs"))
                .unwrap()
                .contains("// Copyright, 2024, by Alice.\n")
        );

        assert_eq!(
            update(repository.root()).unwrap(),
            UpdateSummary {
                source_files: 1,
                files_changed: 0,
            }
        );
    }

    #[test]
    fn check_lists_what_update_would_change_without_writing() {
        let fixture = "fn main() {\n    compile_error!(\"line 2\");\n}\n";
        let readme = "# Project\n\n## License\n\nMIT terms.\n";
        let repository = GitRepository::new();
        repository.write("readme.md", readme);
        repository.write("src/lib.rs", "pub fn example() {}\n");
        repository.write("tests/ui/fails.rs", fixture);
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add project files",
        );

        assert_eq!(
            check(repository.root()).unwrap(),
            [
                PathBuf::from("license.md"),
                PathBuf::from("readme.md"),
                PathBuf::from("src/lib.rs"),
                PathBuf::from("tests/ui/fails.rs"),
            ]
        );
        assert!(!repository.root().join("license.md").exists());
        assert_eq!(
            fs::read_to_string(repository.root().join("readme.md")).unwrap(),
            readme
        );
        assert_eq!(
            fs::read_to_string(repository.root().join("tests/ui/fails.rs")).unwrap(),
            fixture
        );

        update(repository.root()).unwrap();
        assert!(check(repository.root()).unwrap().is_empty());
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-03T03:04:05+00:00",
            "Update license headers",
        );
        assert!(check(repository.root()).unwrap().is_empty());

        // A new author's commit makes the file's header stale until the next update.
        repository.write("tests/ui/fails.rs", "// Changed.\nfn main() {}\n");
        repository.commit(
            "Bob",
            "bob@example.com",
            "2025-01-02T03:04:05+00:00",
            "Change the fixture",
        );
        assert_eq!(
            check(repository.root()).unwrap(),
            [
                PathBuf::from("license.md"),
                PathBuf::from("tests/ui/fails.rs")
            ]
        );
    }

    #[test]
    fn check_agrees_with_update_for_headers_after_inner_attributes() {
        // As in base-markdown's `src/contract.rs`, whose release added a blank line that `cargo fmt --check` rejected.
        let attribute_first = "#![doc = include_str!(\"../readme.md\")]\n\n// Released under the MIT License.\n// Copyright, 2024, by Alice.\n";
        let header_first = "// Released under the MIT License.\n// Copyright, 2024, by Alice.\n\n#![doc = include_str!(\"../readme.md\")]\n";
        let repository = GitRepository::new();
        repository.write("src/contract.rs", attribute_first);
        repository.write("src/lib.rs", header_first);
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add sources",
        );
        update(repository.root()).unwrap();
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-03T03:04:05+00:00",
            "Write the license",
        );
        repository.write("src/contract.rs", attribute_first);
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-04T03:04:05+00:00",
            "Restore the attribute first",
        );

        assert_eq!(
            check(repository.root()).unwrap(),
            [PathBuf::from("src/contract.rs")]
        );
        assert_eq!(
            update(repository.root()).unwrap(),
            UpdateSummary {
                source_files: 2,
                files_changed: 1,
            }
        );
        for path in ["src/contract.rs", "src/lib.rs"] {
            assert_eq!(
                fs::read_to_string(repository.root().join(path)).unwrap(),
                header_first,
                "{path}"
            );
        }
        assert!(check(repository.root()).unwrap().is_empty());
    }

    /// A Git date for the current time, in UTC.
    fn now() -> String {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        format!("{seconds} +0000")
    }

    #[test]
    fn updates_and_checks_a_pull_request_as_the_squash_merge_onto_its_branch() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        repository.write("src/stale.rs", "pub fn stale() {}\n");
        repository.write("src/other.rs", "pub fn other() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
            "Add sources",
        );
        update(repository.root()).unwrap();
        // A header that is out of date on the branch, which the pull request did not change.
        repository.write("src/stale.rs", "pub fn stale() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2020-01-03T03:04:05+00:00",
            "Add headers",
        );
        assert_success(&repository.git(&["branch", "target"]));
        assert_success(&repository.git(&["checkout", "--quiet", "-b", "feature"]));
        repository.write("src/lib.rs", "// Released under the MIT License.\n// Copyright, 2020, by Alice.\n\npub fn changed() {}\n");
        repository.commit(
            "Bob",
            "bob@example.com",
            "2021-01-02T03:04:05+00:00",
            "Change the library.\n\nCo-authored-by: Dana <dana@example.com>",
        );

        // HEAD's own commits give Bob and Dana their commit's year, and leave the stale header to the branch.
        assert_eq!(
            check(repository.root()).unwrap(),
            [
                PathBuf::from("license.md"),
                PathBuf::from("src/lib.rs"),
                PathBuf::from("src/stale.rs")
            ]
        );
        // The squash commit changes the files the update changes, so the stale header has its authors too.
        assert_eq!(
            check_squashed(repository.root(), "target").unwrap(),
            [
                PathBuf::from("license.md"),
                PathBuf::from("src/lib.rs"),
                PathBuf::from("src/stale.rs")
            ]
        );
        update_squashed(repository.root(), "target").unwrap();
        assert!(
            check_squashed(repository.root(), "target")
                .unwrap()
                .is_empty()
        );
        let stale = fs::read_to_string(repository.root().join("src/stale.rs")).unwrap();
        assert!(stale.contains("by Bob.\n"), "{stale}");
        assert!(stale.contains("by Dana.\n"), "{stale}");
        assert!(!stale.contains("2021"), "{stale}");
        let other = fs::read_to_string(repository.root().join("src/other.rs")).unwrap();
        assert!(!other.contains("Bob"), "{other}");

        // Committed, as the pull request's last commit, and then squash-merged, the headers are those of the branch's history.
        repository.commit("Bob", "bob@example.com", &now(), "Update license headers");
        assert!(
            check_squashed(repository.root(), "target")
                .unwrap()
                .is_empty()
        );
        assert_success(&repository.git(&["checkout", "--quiet", "target"]));
        assert_success(&repository.git(&["merge", "--quiet", "--squash", "feature"]));
        repository.commit(
            "Bob",
            "bob@example.com",
            &now(),
            "Change the library.\n\nCo-authored-by: Dana <dana@example.com>",
        );
        assert!(check(repository.root()).unwrap().is_empty());
    }

    #[test]
    fn a_squash_update_or_check_reports_a_missing_branch_shallow_clones_and_failures() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn lib() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2020-01-02T03:04:05+00:00",
            "Add source",
        );
        for error in [
            check_squashed(repository.root(), "origin/main").unwrap_err(),
            update_squashed(repository.root(), "origin/main").unwrap_err(),
        ] {
            assert!(error.to_string().contains("names no commit"), "{error}");
        }

        let directory = tempdir().unwrap();
        assert!(check_squashed(directory.path(), "HEAD").is_err());
        let clone = directory.path().join("clone");
        let source = format!("file://{}", repository.root().display());
        assert_success(
            &std::process::Command::new("git")
                .args(["clone", "--quiet", "--depth", "1", &source])
                .arg(&clone)
                .output()
                .unwrap(),
        );
        let error = check_squashed(&clone, "HEAD").unwrap_err().to_string();
        assert!(error.contains("shallow clone"), "{error}");

        // A pull request that imports an origin's history cannot be squash-merged.
        assert_success(&repository.git(&["branch", "target"]));
        repository.write("src/ported.rs", "pub fn ported() {}\n");
        let imported = repository.commit(
            "Upstream",
            "upstream@example.com",
            "2021-01-02T03:04:05+00:00",
            "Import upstream",
        );
        repository.write(
            ".contributors.toml",
            format!(
                "[[contribution]]\npath = \"src/ported.rs\"\ntime = 2018-01-01\norigin = \"upstream\"\nlicense = \"Apache-2.0\"\nhistory = \"{imported}\"\nauthor = {{ name = \"Upstream\" }}\n"
            ),
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2021-01-03T03:04:05+00:00",
            "Record the origin",
        );
        let error = check_squashed(repository.root(), "target")
            .unwrap_err()
            .to_string();
        assert!(error.contains("a squash merge would leave out"), "{error}");

        repository.write(".contributors.toml", "not toml");
        for error in [
            check_squashed(repository.root(), "HEAD").unwrap_err(),
            update_squashed(repository.root(), "HEAD").unwrap_err(),
        ] {
            assert!(
                error.to_string().starts_with(".contributors.toml"),
                "{error}"
            );
        }
    }

    #[test]
    fn check_refuses_shallow_clones_and_reports_unreadable_files() {
        let repository = GitRepository::new();
        repository.write("src/lib.rs", "pub fn first() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add source",
        );
        repository.write("src/lib.rs", "pub fn second() {}\n");
        repository.commit(
            "Bob",
            "bob@example.com",
            "2025-01-02T03:04:05+00:00",
            "Change source",
        );

        let directory = tempdir().unwrap();
        let clone = directory.path().join("clone");
        let source = format!("file://{}", repository.root().display());
        crate::test_support::assert_success(
            &std::process::Command::new("git")
                .args(["clone", "--quiet", "--depth", "1", &source])
                .arg(&clone)
                .output()
                .unwrap(),
        );
        let error = check(&clone).unwrap_err().to_string();
        assert!(error.contains("shallow clone"), "{error}");
        assert!(error.contains("fetch-depth: 0"), "{error}");

        assert!(check(directory.path()).is_err());

        repository.write(".contributors.toml", "not toml");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2025-01-03T03:04:05+00:00",
            "Add malformed contributions",
        );
        assert!(check(repository.root()).is_err());

        let mut operations = CheckOperations::default();
        let invalid = directory.path().join("invalid.md");
        fs::write(&invalid, [0xff]).unwrap();
        let error = operations
            .replace_if_changed(&invalid, "content")
            .unwrap_err()
            .to_string();
        assert!(error.contains("invalid.md"), "{error}");
        assert!(operations.changed.is_empty());
    }

    #[test]
    fn leaves_generated_sources_to_their_generator() {
        let generated =
            "// Generated by `cargo bake --regenerate`; do not edit.\nuse base_project as _;\n";
        let repository = GitRepository::new();
        repository.write("bake/src/bake_generated_tasks/mod.rs", generated);
        repository.write("src/lib.rs", "pub fn example() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add generated tasks",
        );

        assert_eq!(update(repository.root()).unwrap().source_files, 1);
        assert_eq!(
            fs::read_to_string(
                repository
                    .root()
                    .join("bake/src/bake_generated_tasks/mod.rs")
            )
            .unwrap(),
            generated
        );
    }

    #[test]
    fn skips_missing_readmes_deleted_sources_and_files_without_authors() {
        let repository = GitRepository::new();
        repository.write("src/deleted.rs", "pub fn deleted() {}\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add deleted source",
        );
        repository.write("src/generated.rs", "pub fn generated() {}\n");
        repository.commit(
            "automation[bot]",
            "bot@example.com",
            "2025-02-03T04:05:06+00:00",
            "Add generated source",
        );
        fs::remove_file(repository.root().join("src/deleted.rs")).unwrap();
        assert!(
            authorship::rust_files(repository.root())
                .unwrap()
                .contains(&"src/deleted.rs".to_owned())
        );

        assert_eq!(
            update(repository.root()).unwrap(),
            UpdateSummary {
                source_files: 0,
                files_changed: 1,
            }
        );
        assert!(!repository.root().join("readme.md").exists());
        assert_eq!(
            fs::read_to_string(repository.root().join("src/generated.rs")).unwrap(),
            "pub fn generated() {}\n"
        );
    }

    #[test]
    fn reports_invalid_readme_and_source_text() {
        let readme = GitRepository::new();
        readme.write("readme.md", [0xff]);
        readme.write("src/lib.rs", "pub fn example() {}\n");
        readme.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add invalid readme",
        );
        assert!(update(readme.root()).is_err());

        let source = GitRepository::new();
        source.write("src/lib.rs", [0xff]);
        source.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add invalid source",
        );
        assert!(update(source.root()).is_err());
    }

    #[test]
    fn propagates_errors_from_each_project_update_stage() {
        for failure in [
            "contributors",
            "tracked-files",
            "repository",
            "replace-license",
            "replace-readme",
            "rust-files",
            "file",
            "replace-source",
        ] {
            let directory = tempdir().unwrap();
            if failure == "replace-readme" {
                fs::write(
                    directory.path().join("readme.md"),
                    "# Project\n\n## License\n\nMIT terms.\n",
                )
                .unwrap();
            }
            if matches!(failure, "file" | "replace-source") {
                let source = directory.path().join("src/lib.rs");
                fs::create_dir_all(source.parent().unwrap()).unwrap();
                fs::write(source, "pub fn example() {}\n").unwrap();
            }

            let mut operations = FailingOperations { failure };
            let error =
                update_with(directory.path(), &History::commits(), &mut operations).unwrap_err();
            assert!(error.to_string().contains(failure), "{failure}: {error}");
        }

        let directory = tempdir().unwrap();
        let mut operations = FailingOperations { failure: "unused" };
        assert!(update_with(directory.path(), &History::commits(), &mut operations).is_ok());
        assert!(
            operations
                .replace_if_changed(&directory.path().join("other.md"), "content")
                .is_ok()
        );
    }

    #[test]
    fn replace_if_changed_creates_updates_and_preserves_file_permissions() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("license.md");
        assert!(replace_if_changed(&path, "first\n").unwrap());
        assert!(!replace_if_changed(&path, "first\n").unwrap());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        }

        assert!(replace_if_changed(&path, "second\n").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "second\n");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o640
            );
        }
    }

    #[test]
    fn reports_invalid_target_text_missing_parent_and_unreadable_directories() {
        let directory = tempdir().unwrap();
        let invalid = directory.path().join("invalid.md");
        fs::write(&invalid, [0xff]).unwrap();
        assert!(replace_if_changed(&invalid, "content").is_err());

        assert!(replace_if_changed(Path::new(""), "content").is_err());
        assert!(replace_if_changed(&directory.path().join("missing/file.md"), "content").is_err());

        let folder = directory.path().join("folder");
        fs::create_dir(&folder).unwrap();
        assert!(replace_if_changed(&folder, "content").is_err());
    }

    #[test]
    fn propagates_temporary_replacement_failures() {
        #[derive(Clone, Copy)]
        enum Failure {
            Write,
            Permissions,
            Sync,
            Persist,
            Pass,
        }

        struct FailingFile(Failure);

        impl Write for FailingFile {
            fn write(&mut self, contents: &[u8]) -> std::io::Result<usize> {
                if matches!(self.0, Failure::Write) {
                    Err(std::io::Error::other("injected write failure"))
                } else {
                    Ok(contents.len())
                }
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl TemporaryReplacementFile for FailingFile {
            fn set_permissions(&self, _permissions: fs::Permissions) -> std::io::Result<()> {
                if matches!(self.0, Failure::Permissions) {
                    Err(std::io::Error::other("injected permissions failure"))
                } else {
                    Ok(())
                }
            }

            fn sync_all(&self) -> std::io::Result<()> {
                if matches!(self.0, Failure::Sync) {
                    Err(std::io::Error::other("injected sync failure"))
                } else {
                    Ok(())
                }
            }

            fn persist(self, _path: &Path) -> std::io::Result<()> {
                if matches!(self.0, Failure::Persist) {
                    Err(std::io::Error::other("injected persist failure"))
                } else {
                    Ok(())
                }
            }
        }

        let directory = tempdir().unwrap();
        let target = directory.path().join("target");
        fs::write(&target, "old").unwrap();

        for (failure, expected) in [
            (Failure::Write, "write"),
            (Failure::Permissions, "permissions"),
            (Failure::Sync, "sync"),
            (Failure::Persist, "persist"),
        ] {
            assert!(
                write_temporary_file(FailingFile(failure), &target, "new")
                    .unwrap_err()
                    .to_string()
                    .contains(expected)
            );
        }

        let mut passing_file = FailingFile(Failure::Pass);
        passing_file.flush().unwrap();
        assert!(write_temporary_file(passing_file, &target, "new").is_ok());

        assert!(
            replace_if_changed_using(&directory.path().join("other"), "new", |_, _, _| {
                Err(Error::new("injected replacement failure"))
            })
            .unwrap_err()
            .to_string()
            .contains("injected replacement failure")
        );
    }

    #[test]
    fn reports_a_temporary_file_that_cannot_be_persisted() {
        let directory = tempdir().unwrap();
        let temporary = NamedTempFile::new_in(directory.path()).unwrap();

        assert!(
            TemporaryReplacementFile::persist(temporary, &directory.path().join("missing/target"))
                .is_err()
        );
    }

    /// A workspace whose suite package holds files ported from an origin under the Apache License 2.0, and a data file that came with them.
    fn ported_repository() -> GitRepository {
        let repository = GitRepository::new();
        repository.write(
            "Cargo.toml",
            "[package]\nname = \"root\"\nlicense = \"MIT\"\n\n[workspace]\nmembers = [\"crates/suite\"]\n",
        );
        repository.write("src/lib.rs", "pub fn root() {}\n");
        repository.write(
            "crates/suite/Cargo.toml",
            "[package]\nname = \"suite\"\nlicense = \"MIT AND Apache-2.0\"\n",
        );
        repository.write("crates/suite/src/lib.rs", "pub mod ported;\n");
        repository.write(
            "crates/suite/src/ported.rs",
            "// Ported from Upstream, and modified by Alice in 2024, as `license-upstream.md` lists.\n\npub fn ported() {}\n",
        );
        repository.write("crates/suite/data/cases.json", "{}\n");
        repository.write(
            ".contributors.toml",
            concat!(
                "[[contribution]]\n",
                "paths = [\"crates/suite/src/ported.rs\", \"crates/suite/data/cases.json\"]\n",
                "origin = \"upstream\"\n",
                "license = \"Apache-2.0\"\n",
                "time = 2011-05-01\n",
                "author = { name = \"Upstream GmbH\" }\n",
            ),
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-02T03:04:05+00:00",
            "Add the suite",
        );
        repository.write("src/lib.rs", "pub fn root() {}\npub fn more() {}\n");
        repository.commit(
            "Bob",
            "bob@example.com",
            "2025-01-02T03:04:05+00:00",
            "Change the root",
        );
        repository
    }

    #[test]
    fn writes_each_origins_license_files_and_headers_and_points_license_md_to_them() {
        let repository = ported_repository();
        let read = |path: &str| fs::read_to_string(repository.root().join(path)).unwrap();

        assert_eq!(
            check(repository.root()).unwrap(),
            [
                PathBuf::from("license.md"),
                PathBuf::from("license-upstream.md"),
                PathBuf::from("crates/suite/license-upstream.md"),
                PathBuf::from("crates/suite/src/lib.rs"),
                PathBuf::from("crates/suite/src/ported.rs"),
                PathBuf::from("src/lib.rs"),
            ]
        );
        assert_eq!(
            update(repository.root()).unwrap(),
            UpdateSummary {
                source_files: 3,
                files_changed: 6,
            }
        );

        // Upstream GmbH holds no copyright of the MIT files.
        let license = read("license.md");
        assert!(
            license.starts_with("# MIT License\n\nCopyright, 2024, by Alice.\\\nCopyright, 2025, by Bob.\n\nPermission"),
            "{license}"
        );
        assert!(
            license.ends_with("SOFTWARE.\n\n<!-- Some files are released under other licenses, which license-upstream.md lists. -->\n"),
            "{license}"
        );
        assert_eq!(normalize_markdown(&license).unwrap(), license);

        let suite = read("crates/suite/license-upstream.md");
        assert!(
            suite.starts_with("# Apache License\n\nVersion 2.0, January 2004\n\nCopyright, 2011, by Upstream GmbH.\\\nCopyright, 2024, by Alice.\n\n```text\n"),
            "{suite}"
        );
        assert!(
            suite.ends_with(&format!(
                "```\n\n## Files\n\nThe license above applies to these files, which come from `upstream`:\n\n- `data/cases.json`\n- `src/ported.rs`\n\n{}\n",
                licensing::MARKER
            )),
            "{suite}"
        );
        let root = read("license-upstream.md");
        assert!(
            root.contains("- `crates/suite/data/cases.json`\n- `crates/suite/src/ported.rs`\n"),
            "{root}"
        );

        assert_eq!(
            read("crates/suite/src/ported.rs"),
            "// Released under the Apache License 2.0.\n// Copyright, 2011, by Upstream GmbH.\n// Copyright, 2024, by Alice.\n\n// Ported from Upstream, and modified by Alice in 2024, as `license-upstream.md` lists.\n\npub fn ported() {}\n"
        );
        assert!(
            read("crates/suite/src/lib.rs")
                .starts_with("// Released under the MIT License.\n// Copyright, 2024, by Alice.\n")
        );

        // Notices written after the marker are kept by the next update.
        let notices = format!("{suite}\n## The changes\n\nAlice ported the cases.\n");
        fs::write(
            repository.root().join("crates/suite/license-upstream.md"),
            &notices,
        )
        .unwrap();
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-02-02T03:04:05+00:00",
            "Write the license files",
        );
        assert!(check(repository.root()).unwrap().is_empty());
        assert_eq!(update(repository.root()).unwrap().files_changed, 0);
        assert_eq!(read("crates/suite/license-upstream.md"), notices);
    }

    #[test]
    fn refuses_a_package_license_that_does_not_match_its_files_before_writing() {
        let repository = ported_repository();
        repository.write(
            "crates/suite/Cargo.toml",
            "[package]\nname = \"suite\"\nlicense = \"MIT\"\n",
        );
        let error = update(repository.root()).unwrap_err().to_string();
        assert_eq!(
            error,
            "crates/suite/Cargo.toml: the package's files are released under `MIT` and `Apache-2.0`, but its `license` is \"MIT\"; set `license = \"MIT AND Apache-2.0\"`"
        );
        assert!(check(repository.root()).is_err());
        assert!(!repository.root().join("license.md").exists());
        assert!(!repository.root().join("license-upstream.md").exists());
    }

    #[test]
    fn refuses_to_replace_a_hand_written_license_file_before_writing() {
        let repository = ported_repository();
        repository.write(
            "crates/suite/license-upstream.md",
            "# Apache License 2.0\n\nBy hand.\n",
        );
        let error = update(repository.root()).unwrap_err().to_string();
        assert!(
            error.starts_with(
                "crates/suite/license-upstream.md was not written by `cargo bake license:update`"
            ),
            "{error}"
        );
        assert!(!repository.root().join("license.md").exists());
    }

    #[test]
    fn refuses_a_license_file_whose_origin_has_no_files_there() {
        let repository = ported_repository();
        update(repository.root()).unwrap();
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-02-02T03:04:05+00:00",
            "Write the license files",
        );
        // The ported file moves to the root package, so the suite's license file is left behind.
        assert_success(&repository.git(&["mv", "crates/suite/src/ported.rs", "src/ported.rs"]));
        fs::create_dir(repository.root().join("data")).unwrap();
        assert_success(&repository.git(&["mv", "crates/suite/data/cases.json", "data/cases.json"]));
        repository.write(
            ".contributors.toml",
            "[[contribution]]\npaths = [\"src/ported.rs\", \"data/cases.json\"]\norigin = \"upstream\"\nlicense = \"Apache-2.0\"\ntime = 2011-05-01\nauthor = { name = \"Upstream GmbH\" }\n",
        );
        repository.write(
            "Cargo.toml",
            "[package]\nname = \"root\"\nlicense = \"MIT AND Apache-2.0\"\n",
        );
        repository.write(
            "crates/suite/Cargo.toml",
            "[package]\nname = \"suite\"\nlicense = \"MIT\"\n",
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-03-02T03:04:05+00:00",
            "Move the ported file",
        );
        let error = check(repository.root()).unwrap_err().to_string();
        assert_eq!(
            error,
            "crates/suite/license-upstream.md is the license file of origin `upstream`, but `.contributors.toml` attributes no file there to it; remove it, or record the files there that come from `upstream`"
        );

        // A hand-written file of the same form is not bake-license's, nor is one that is not UTF-8.
        fs::write(
            repository.root().join("crates/suite/license-upstream.md"),
            "# Fonts\n",
        )
        .unwrap();
        repository.write(
            "docs/license-upstream.md",
            [b"\xff\n".as_slice(), licensing::MARKER.as_bytes()].concat(),
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-04-02T03:04:05+00:00",
            "Replace the suite's license file",
        );
        assert!(check(repository.root()).is_ok());

        // One that bake-license wrote is stale wherever it is, such as in a directory that is no longer a package.
        repository.write(
            "docs/license-upstream.md",
            format!("# Apache License\n\n{}\n", licensing::MARKER),
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-04-03T03:04:05+00:00",
            "Leave a license file behind",
        );
        let error = check(repository.root()).unwrap_err().to_string();
        assert!(
            error.starts_with("docs/license-upstream.md is the license file of origin `upstream`"),
            "{error}"
        );
        // Deleted, it is no longer there to describe anything, even before the deletion is committed.
        fs::remove_file(repository.root().join("docs/license-upstream.md")).unwrap();
        assert!(check(repository.root()).is_ok());
        assert_success(&repository.git(&["rm", "--quiet", "docs/license-upstream.md"]));
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-04-04T03:04:05+00:00",
            "Remove it",
        );
        assert!(check(repository.root()).is_ok());

        // Without its origin, the root file is stale too.
        assert_success(&repository.git(&["rm", "--quiet", "crates/suite/license-upstream.md"]));
        repository.write(".contributors.toml", "");
        repository.write(
            "Cargo.toml",
            "[package]\nname = \"root\"\nlicense = \"MIT\"\n",
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-05-02T03:04:05+00:00",
            "Remove the origin",
        );
        let error = check(repository.root()).unwrap_err().to_string();
        assert!(
            error.starts_with("license-upstream.md is the license file of origin `upstream`, but `.contributors.toml` attributes no file there to it"),
            "{error}"
        );
    }

    #[test]
    fn lists_a_generated_origin_file_without_writing_its_header() {
        let repository = ported_repository();
        let generated = "// @generated by `scripts/cases.py` from its table; do not edit.\n\npub const CASES: &[&str] = &[];\n";
        repository.write("crates/suite/src/list.rs", generated);
        repository.write(
            ".contributors.toml",
            fs::read_to_string(repository.root().join(".contributors.toml"))
                .unwrap()
                .replace(
                    "\"crates/suite/data/cases.json\"",
                    "\"crates/suite/data/cases.json\", \"crates/suite/src/list.rs\"",
                ),
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-02-02T03:04:05+00:00",
            "Generate the list",
        );
        update(repository.root()).unwrap();
        let read = |path: &str| fs::read_to_string(repository.root().join(path)).unwrap();
        assert_eq!(read("crates/suite/src/list.rs"), generated);
        assert!(
            read("crates/suite/license-upstream.md")
                .contains("- `src/list.rs`\n- `src/ported.rs`\n"),
            "{}",
            read("crates/suite/license-upstream.md")
        );
        assert!(check(repository.root()).is_ok());
    }

    #[test]
    fn refuses_an_origin_file_that_bake_license_leaves_out() {
        let repository = ported_repository();
        repository.write("vendor/upstream/a.rs", "pub fn a() {}\n");
        repository.write(
            ".contributors.toml",
            "[[contribution]]\npath = \"vendor/upstream/a.rs\"\norigin = \"upstream\"\nlicense = \"Apache-2.0\"\ntime = 2011-05-01\nauthor = { name = \"Upstream GmbH\" }\n",
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-02-02T03:04:05+00:00",
            "Vendor the upstream",
        );
        assert_eq!(
            check(repository.root()).unwrap_err().to_string(),
            ".contributors.toml: \"vendor/upstream/a.rs\" comes from an origin, but bake-license leaves out files under `vendor`, `target` and `.git`; record only the project's own files"
        );
        assert!(!repository.root().join("license-upstream.md").exists());
    }

    #[test]
    fn reports_unreadable_manifests_and_license_files() {
        // A manifest that is not UTF-8 is no package, like one that is not TOML.
        let repository = ported_repository();
        repository.write(
            "tests/fixtures/bad/Cargo.toml",
            b"[package]\nlicense = \"\xff\"\n".as_slice(),
        );
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-02-02T03:04:05+00:00",
            "Add a fixture",
        );
        update(repository.root()).unwrap();

        let repository = ported_repository();
        fs::remove_file(repository.root().join("crates/suite/Cargo.toml")).unwrap();
        fs::create_dir(repository.root().join("crates/suite/Cargo.toml")).unwrap();
        let error = update(repository.root()).unwrap_err().to_string();
        assert!(error.contains("crates/suite/Cargo.toml"), "{error}");

        let repository = ported_repository();
        fs::create_dir(repository.root().join("license-upstream.md")).unwrap();
        let error = update(repository.root()).unwrap_err().to_string();
        assert!(error.contains("license-upstream.md"), "{error}");

        // A deleted manifest is no longer a package, as a deleted source gets no header.
        let repository = ported_repository();
        fs::remove_file(repository.root().join("crates/suite/Cargo.toml")).unwrap();
        let error = update(repository.root()).unwrap_err().to_string();
        assert!(
            error.starts_with("Cargo.toml: the package's files are released under"),
            "{error}"
        );

        // A tracked license file that cannot be read, where it could be stale, is reported too.
        let repository = ported_repository();
        repository.write("crates/suite/license-other.md", "\n");
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-02-02T03:04:05+00:00",
            "Add another license file",
        );
        fs::remove_file(repository.root().join("crates/suite/license-other.md")).unwrap();
        fs::create_dir(repository.root().join("crates/suite/license-other.md")).unwrap();
        let error = update(repository.root()).unwrap_err().to_string();
        assert!(error.contains("crates/suite/license-other.md"), "{error}");
    }

    #[test]
    fn reports_errors_finding_a_license_files_copyrights() {
        struct FailingFile;

        impl UpdateOperations for FailingFile {
            fn history(
                &mut self,
                _root: &Path,
                _history: &History,
                _path: &Path,
            ) -> Result<Vec<Copyright>> {
                Err(Error::new("injected file failure"))
            }
        }

        let repository = ported_repository();
        let error =
            update_with(repository.root(), &History::commits(), &mut FailingFile).unwrap_err();
        assert_eq!(error.to_string(), "injected file failure");
    }

    #[test]
    fn reports_errors_writing_a_license_file() {
        struct FailingDocument;

        impl UpdateOperations for FailingDocument {
            fn replace_if_changed(&mut self, path: &Path, contents: &str) -> Result<bool> {
                if licensing::document_origin(&path.to_string_lossy()).is_some() {
                    return Err(Error::new("injected document failure"));
                }
                replace_if_changed(path, contents)
            }
        }

        let repository = ported_repository();
        let error =
            update_with(repository.root(), &History::commits(), &mut FailingDocument).unwrap_err();
        assert_eq!(error.to_string(), "injected document failure");
    }

    #[test]
    fn lists_mit_work_in_an_origins_file_in_license_md_and_its_header_only() {
        let repository = ported_repository();
        // MIT code from a third project, ported into a file from the origin, and an earlier contribution of the origin.
        let contributions = fs::read_to_string(repository.root().join(".contributors.toml"))
            .unwrap()
            + "\n[[contribution]]\npath = \"crates/suite/src/ported.rs\"\ntime = 2013-06-08\nauthor = { name = \"Third GmbH\" }\n"
            + "\n[[contribution]]\npath = \"crates/suite/src/ported.rs\"\norigin = \"upstream\"\nlicense = \"Apache-2.0\"\ntime = 2009-01-01\nauthor = { name = \"Upstream GmbH\" }\n";
        repository.write(".contributors.toml", contributions);
        repository.commit(
            "Alice",
            "alice@example.com",
            "2024-01-03T03:04:05+00:00",
            "Record the third project",
        );
        update(repository.root()).unwrap();
        let read = |path: &str| fs::read_to_string(repository.root().join(path)).unwrap();

        assert!(
            read("license.md").starts_with("# MIT License\n\nCopyright, 2013, by Third GmbH.\\\nCopyright, 2024, by Alice.\\\nCopyright, 2025, by Bob.\n\n"),
            "{}",
            read("license.md")
        );
        assert!(
            read("crates/suite/license-upstream.md").contains("\n\nCopyright, 2009-2011, by Upstream GmbH.\\\nCopyright, 2024, by Alice.\n\n```text\n"),
            "{}",
            read("crates/suite/license-upstream.md")
        );
        assert!(read("crates/suite/src/ported.rs").starts_with(
            "// Released under the Apache License 2.0.\n// Copyright, 2009-2011, by Upstream GmbH.\n// Copyright, 2013, by Third GmbH.\n// Copyright, 2024, by Alice.\n\n"
        ));
    }
}
