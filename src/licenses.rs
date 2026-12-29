// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! The licenses a file can be released under: how a Rust header names each, and the text its license file holds.

/// A license bake-license can write, identified by its SPDX identifier.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct License {
    /// The SPDX identifier, as `.contributors.toml` and Cargo's `license` field give it.
    pub(crate) identifier: &'static str,
    /// The name that the Rust header's `// Released under the …` line gives it.
    pub(crate) name: &'static str,
    /// The license file's heading, and any lines of the license's text that follow it before its copyright lines, as Markdown.
    ///
    /// GitHub's license detection, licensee, strips a heading's `#` but not its text, and strips a license's title, version and URL lines only at the start of the file, so these must be the license's own, and come first, for the file to be detected.
    pub(crate) title: &'static str,
    /// The rest of the text, as the license file holds it after its copyright lines.
    pub(crate) text: &'static str,
    /// Whether the text is laid out with indentation and line breaks that Markdown would reflow, and so goes in a `text` code block.
    pub(crate) preformatted: bool,
}

/// The license of every file that `.contributors.toml` does not attribute to an origin.
pub(crate) const MIT: License = License {
    identifier: "MIT",
    name: "MIT License",
    title: "# MIT License",
    text: include_str!("licenses/mit.txt"),
    preformatted: false,
};

/// The Apache License 2.0, as apache.org publishes it, through "END OF TERMS AND CONDITIONS": its title and version, as the heading and the line under it, and its terms, as published, in a code block.
///
/// licensee strips the title and version lines only at the start of the file, not inside the code block, where they would stop it detecting the file. It does not strip the URL under them once `normalize_markdown` makes it an autolink, so that is left out, as is the appendix, on how to apply the license, which is not part of its terms. licensee ignores what follows "END OF TERMS AND CONDITIONS", so a license file can list its files and keep hand-written notices after it and still be detected.
pub(crate) const APACHE_2_0: License = License {
    identifier: "Apache-2.0",
    name: "Apache License 2.0",
    title: "# Apache License\n\nVersion 2.0, January 2004",
    text: include_str!("licenses/apache-2.0.txt"),
    preformatted: true,
};

/// The zlib License, as zlib and the projects derived from it, such as zlib-rs, distribute it: its title, as the heading, and its terms, in a code block, since Markdown would reflow its numbered restrictions. It has no version, and the copyright lines go before its terms, where zlib puts its own.
pub(crate) const ZLIB: License = License {
    identifier: "Zlib",
    name: "zlib License",
    title: "# zlib License",
    text: include_str!("licenses/zlib.txt"),
    preformatted: true,
};

/// Every license bake-license can write, in the order of their identifiers.
pub(crate) const LICENSES: [&License; 3] = [&APACHE_2_0, &MIT, &ZLIB];

/// The license with this SPDX identifier, compared exactly, in its canonical form; SPDX matches identifiers in any case, so the package check refuses a known one written in another.
pub(crate) fn find(identifier: &str) -> Option<&'static License> {
    LICENSES
        .into_iter()
        .find(|license| license.identifier == identifier)
}

/// The known identifiers, for error messages: "`Apache-2.0`, `MIT` or `Zlib`".
pub(crate) fn known() -> String {
    let identifiers: Vec<_> = LICENSES
        .iter()
        .map(|license| format!("`{}`", license.identifier))
        .collect();
    let (last, rest) = identifiers
        .split_last()
        .expect("bake-license knows at least one license");
    format!("{} or {last}", rest.join(", "))
}

impl License {
    /// The Rust header's first line, without its line ending.
    pub(crate) fn header(&self) -> String {
        format!("// Released under the {}.", self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_licenses_by_their_exact_identifiers() {
        assert_eq!(find("MIT"), Some(&MIT));
        assert_eq!(find("Apache-2.0"), Some(&APACHE_2_0));
        assert_eq!(find("Zlib"), Some(&ZLIB));
        assert_eq!(find("apache-2.0"), None);
        assert_eq!(find("zlib"), None);
        assert_eq!(find("GPL-3.0-only"), None);
        assert_eq!(known(), "`Apache-2.0`, `MIT` or `Zlib`");
        assert!(LICENSES.is_sorted_by_key(|license| license.identifier));
    }

    #[test]
    fn names_each_license_in_its_header() {
        assert_eq!(MIT.header(), "// Released under the MIT License.");
        assert_eq!(
            APACHE_2_0.header(),
            "// Released under the Apache License 2.0."
        );
        assert_eq!(ZLIB.header(), "// Released under the zlib License.");
    }

    #[test]
    fn holds_each_full_text() {
        assert!(MIT.text.starts_with("Permission is hereby granted"));
        assert!(MIT.text.ends_with("DEALINGS IN THE\nSOFTWARE.\n"));
        assert!(
            APACHE_2_0
                .text
                .starts_with("   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION\n")
        );
        assert!(
            APACHE_2_0
                .text
                .ends_with("\n   END OF TERMS AND CONDITIONS\n")
        );
        assert!(!APACHE_2_0.text.contains("APPENDIX"));
        assert!(ZLIB.text.starts_with("This software is provided 'as-is'"));
        assert!(ZLIB.text.ends_with(
            "3. This notice may not be removed or altered from any source distribution.\n"
        ));
        // licensee would not strip the title block inside the code block, nor the URL that `normalize_markdown` makes an autolink.
        assert_eq!(
            APACHE_2_0.title,
            "# Apache License\n\nVersion 2.0, January 2004"
        );
        assert!(!APACHE_2_0.text.contains("Version 2.0") && !APACHE_2_0.title.contains("://"));
        for license in LICENSES {
            assert!(
                license.text.lines().all(|line| line == line.trim_end()),
                "{}",
                license.identifier
            );
        }
    }
}
