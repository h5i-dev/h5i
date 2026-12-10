//! The agent skill, carried by the binary.

use std::path::{Path, PathBuf};


/// One page of the skill: its path relative to the skill root, and its text.
pub struct Page {
    pub path: &'static str,
    pub text: &'static str,
}

/// Every page, in the order `install` writes them.
pub const PAGES: &[Page] = &[
    Page {
        path: "SKILL.md",
        text: include_str!("../skills/h5i/SKILL.md"),
    },
    Page {
        path: "references/app.md",
        text: include_str!("../skills/h5i/references/app.md"),
    },
    Page {
        path: "references/embedded.md",
        text: include_str!("../skills/h5i/references/embedded.md"),
    },
    Page {
        path: "references/temporal.md",
        text: include_str!("../skills/h5i/references/temporal.md"),
    },
];

/// The name the skill installs under.
pub const NAME: &str = "h5i";

/// Where an install writes by default: the per-user skill directory for the
/// runtime we are running under. `$H5I_SKILL_DIR` overrides it.
pub fn default_target() -> std::io::Result<PathBuf> {
    if let Ok(dir) = std::env::var("H5I_SKILL_DIR")
        && !dir.trim().is_empty()
    {
        return Ok(PathBuf::from(dir).join(NAME));
    }
    let home = std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| {
            std::io::Error::other("cannot locate HOME — pass --target <dir>")
        })?;
    let runtime = match std::env::var("H5I_AGENT").as_deref() {
        Ok("codex") => "codex",
        _ => "claude",
    };
    Ok(PathBuf::from(home)
        .join(format!(".{runtime}"))
        .join("skills")
        .join(NAME))
}

/// An I/O error naming the path it happened at.
pub(crate) fn at(e: std::io::Error, path: &Path) -> std::io::Error {
    std::io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Write every page under `target`, creating directories as needed. Returns the
/// paths written, so the caller can report exactly what landed where.
pub fn install(target: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for page in PAGES {
        let path = target.join(page.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| at(e, parent))?;
        }
        std::fs::write(&path, page.text.as_bytes()).map_err(|e| at(e, &path))?;
        written.push(path);
    }
    Ok(written)
}

/// One page's text by its relative path. `None` for the main page.
pub fn page(name: Option<&str>) -> Result<&'static str, String> {
    let wanted = match name {
        None => "SKILL.md",
        Some(n) => n,
    };
    // Accept `policy`, `references/policy.md` and `policy.md` alike: the caller
    // is usually an agent typing from memory.
    let candidates = [
        wanted.to_string(),
        format!("{wanted}.md"),
        format!("references/{wanted}"),
        format!("references/{wanted}.md"),
    ];
    PAGES
        .iter()
        .find(|p| candidates.iter().any(|c| c == p.path))
        .map(|p| p.text)
        .ok_or_else(|| {
            let known: Vec<&str> = PAGES.iter().map(|p| p.path).collect();
            format!("no skill page '{wanted}' — known pages: {}", known.join(", "))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn every_page_has_content() {
        for p in PAGES {
            assert!(!p.text.trim().is_empty(), "{} is empty", p.path);
        }
    }

    #[test]
    fn every_file_in_the_skill_directory_is_embedded() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/h5i");
        for path in crate::speckit::tests::files_under(&root) {
            assert!(
                PAGES.iter().any(|p| p.path == path),
                "skills/h5i/{path} is not in PAGES"
            );
        }
    }

    #[test]
    fn skill_md_carries_frontmatter() {
        let text = page(None).unwrap();
        assert!(text.starts_with("---\nname: h5i\n"), "{}", &text[..40]);
        assert!(text.contains("description:"));
    }

    #[test]
    fn install_writes_every_page() {
        let td = TempDir::new().unwrap();
        let target = td.path().join("h5i");
        let written = install(&target).unwrap();
        assert_eq!(written.len(), PAGES.len());
        for p in PAGES {
            assert!(target.join(p.path).is_file(), "{} missing", p.path);
        }
    }

    #[test]
    fn install_is_idempotent() {
        let td = TempDir::new().unwrap();
        let target = td.path().join("h5i");
        install(&target).unwrap();
        install(&target).unwrap();
        assert_eq!(
            std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
            page(None).unwrap()
        );
    }

    #[test]
    fn pages_resolve_by_short_name() {
        assert!(page(Some("app")).is_ok());
        assert!(page(Some("app.md")).is_ok());
        assert!(page(Some("references/app.md")).is_ok());
        assert!(page(Some("embedded")).is_ok());
        assert!(page(Some("references/temporal.md")).is_ok());
        assert!(page(Some("nope")).is_err());
    }
}
