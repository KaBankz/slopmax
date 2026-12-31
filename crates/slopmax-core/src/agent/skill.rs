//! The skill that tells an agent about slopmax: a `SKILL.md` in the agent's
//! own skills directory, so that "how many tokens did I use today?" is
//! answered from slopmax's ledger by an agent that was told nothing else.
//!
//! `agent connect` writes it and `agent disconnect` removes it. A running
//! proxy brings the ones it finds up to date after an update. A file there
//! that slopmax did not write is never touched.

use std::io;
use std::path::{Path, PathBuf};

use super::{AGENTS, Agent};
use crate::fsx;
use crate::paths::Home;

/// The skill, for every agent alike.
pub const TEXT: &str = include_str!("skill.md");
/// Its name, and its directory's, which agents need to match. Codex shows
/// its model the names of skills alone, without what they are for, so the
/// name itself says what to ask slopmax.
const NAME: &str = "slopmax-ai-usage-cost-and-accounts";
/// The line that says the file is slopmax's to rewrite and remove.
const MARK: &str = "managed-by: slopmax";

/// Where `agent` looks for the skill.
pub fn path(agent: &dyn Agent, home: &Home) -> PathBuf {
    agent.skills(home).join(NAME).join("SKILL.md")
}

/// The file's text, when it is there.
fn read(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether `agent` has slopmax's skill, whatever its version.
pub fn has(agent: &dyn Agent, home: &Home) -> bool {
    matches!(read(&path(agent, home)), Ok(Some(text)) if text.contains(MARK))
}

/// Writes the skill for `agent`, unless someone else's is in its place.
/// Returns the file, when it holds the skill now.
pub(super) fn write(agent: &dyn Agent, home: &Home) -> io::Result<Option<PathBuf>> {
    let path = path(agent, home);
    match read(&path)? {
        Some(text) if text == TEXT => return Ok(Some(path)),
        Some(text) if !text.contains(MARK) => return Ok(None),
        _ => {}
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    fsx::write_private(&path, TEXT.as_bytes())?;
    Ok(Some(path))
}

/// Removes `agent`'s skill, if slopmax wrote it, and its directory if that
/// leaves it empty.
pub(super) fn remove(agent: &dyn Agent, home: &Home) -> io::Result<()> {
    if !has(agent, home) {
        return Ok(());
    }
    let path = path(agent, home);
    std::fs::remove_file(&path)?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}

/// Brings the skills slopmax wrote before up to date with this version. An
/// agent without one is left without.
pub fn refresh(home: &Home) {
    for agent in AGENTS {
        if has(agent, home)
            && let Err(e) = write(agent, home)
        {
            crate::log::warn!("updating {}'s slopmax skill: {e}", agent.title());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{ClaudeCode, Codex};

    fn home(name: &str) -> Home {
        let root =
            std::env::temp_dir().join(format!("slopmax-skill-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        Home::sandbox(root)
    }

    #[test]
    fn it_is_written_refreshed_and_removed() {
        let home = home("cycle");
        assert!(!has(&ClaudeCode, &home));
        refresh(&home);
        assert!(!has(&ClaudeCode, &home), "refresh adds none");

        let file = write(&ClaudeCode, &home).unwrap().unwrap();
        assert!(file.ends_with(Path::new("skills").join(NAME).join("SKILL.md")));
        assert!(has(&ClaudeCode, &home) && !has(&Codex, &home));

        std::fs::write(&file, format!("---\nmetadata:\n  {MARK}\n---\nold")).unwrap();
        refresh(&home);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), TEXT);

        remove(&ClaudeCode, &home).unwrap();
        assert!(!file.parent().unwrap().exists());
        remove(&ClaudeCode, &home).unwrap();
        let _ = std::fs::remove_dir_all(home.user());
    }

    #[test]
    fn someone_elses_is_left_alone() {
        let home = home("foreign");
        let file = path(&Codex, &home);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "my own notes").unwrap();
        assert_eq!(write(&Codex, &home).unwrap(), None);
        remove(&Codex, &home).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "my own notes");
        let _ = std::fs::remove_dir_all(home.user());
    }

    #[test]
    fn it_reads_as_a_skill() {
        let mut parts = TEXT.splitn(3, "---\n");
        assert_eq!(parts.next(), Some(""));
        let front = parts.next().unwrap();
        assert!(front.starts_with(&format!("name: {NAME}\n")));
        assert!(NAME.len() <= 64);
        let description = front
            .lines()
            .find_map(|l| l.strip_prefix("description: "))
            .unwrap();
        // Agents cut longer ones off, and a colon followed by a space ends
        // a plain YAML value.
        assert!(description.len() <= 1024, "{}", description.len());
        assert!(!description.contains(": "));
        assert!(TEXT.contains(MARK));
    }
}
