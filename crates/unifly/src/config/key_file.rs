//! API keys read from a file that a profile's `api_key_file` names.
//!
//! Messages from this module name the file and never quote what it holds.

use std::fs::{File, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};

use secrecy::SecretString;

/// Longer than any API key, and short enough that naming a log file or a
/// device by mistake reads next to nothing of it.
pub const MAX_KEY_BYTES: u64 = 4096;

/// The file `configured` stands for: `~` is the home directory, and a
/// relative path starts at the directory that holds `config.toml`.
pub fn resolve_path(configured: &Path) -> PathBuf {
    let config = super::config_path();
    resolve_against(configured, config.parent().unwrap_or(Path::new(".")))
}

/// `path` with a leading `~` expanded, starting at `base` when relative.
pub fn resolve_against(path: &Path, base: &Path) -> PathBuf {
    match (path.strip_prefix("~"), std::env::home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => base.join(path),
    }
}

/// Read the key in the file at `path`. On Unix the file must belong to the
/// current user and be closed to everyone else.
pub fn read(path: &Path) -> Result<SecretString, String> {
    let shown = path.display();
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Opening a FIFO for reading waits for a writer without this.
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
    }
    let file = options
        .open(path)
        .map_err(|error| format!("cannot open {shown}: {error}"))?;
    // Asked of the open file, not the path, which may name another by now.
    let metadata = file
        .metadata()
        .map_err(|error| format!("cannot inspect {shown}: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("{shown} is not a regular file"));
    }
    require_private(path, &metadata)?;
    read_key(file).map_err(|problem| format!("{shown} {problem}"))
}

#[cfg(unix)]
fn require_private(path: &Path, metadata: &Metadata) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;

    let shown = path.display();
    if metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(format!(
            "{shown} belongs to another user. Use a file you own, with mode 600"
        ));
    }
    if metadata.mode() & 0o066 != 0 {
        return Err(format!(
            "{shown} is open to other users (mode {:03o}). Fix it with: chmod 600 '{}'",
            metadata.mode() & 0o777,
            path.to_string_lossy().replace('\'', "'\\''")
        ));
    }
    Ok(())
}

/// Windows guards a file with access lists, which are not checked.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn require_private(_path: &Path, _metadata: &Metadata) -> Result<(), String> {
    Ok(())
}

/// Read one API key from `source`, without the newline that may end it. The
/// error says what is wrong with the source, to follow its name.
pub fn read_key(source: impl Read) -> Result<SecretString, String> {
    let mut bytes = Vec::new();
    source
        .take(MAX_KEY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot be read: {error}"))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_KEY_BYTES {
        return Err(format!(
            "holds more than {MAX_KEY_BYTES} bytes, which is no API key"
        ));
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Err("is empty".into());
    }
    match String::from_utf8(bytes) {
        Ok(key) if key.bytes().all(|byte| byte.is_ascii_graphic()) => Ok(SecretString::from(key)),
        _ => Err(
            "must hold one API key and nothing else: it has spaces, more lines, or \
                  characters no key has"
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use secrecy::ExposeSecret;

    use super::{MAX_KEY_BYTES, read, read_key, resolve_against};

    fn key_file(dir: &Path, content: &[u8], mode: u32) -> std::path::PathBuf {
        let path = dir.join("site-manager.key");
        std::fs::write(&path, content).expect("key file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("mode");
        }
        #[cfg(not(unix))]
        let _ = mode;
        path
    }

    #[test]
    fn one_trailing_newline_is_not_part_of_the_key() {
        for content in ["fixture-key", "fixture-key\n", "fixture-key\r\n"] {
            let key = read_key(content.as_bytes()).expect("one key");
            assert_eq!(key.expose_secret(), "fixture-key");
        }
    }

    #[test]
    fn a_source_that_holds_no_single_key_is_refused_without_quoting_it() {
        let oversized = "k".repeat(usize::try_from(MAX_KEY_BYTES).expect("small") + 1);
        for (content, problem) in [
            ("", "is empty"),
            ("\n", "is empty"),
            (" \t\n", "is empty"),
            ("fixture-key\n\n", "one API key"),
            ("fixture-key\nother", "one API key"),
            ("fixture key", "one API key"),
            ("fixture-k\u{e9}y", "one API key"),
            (oversized.as_str(), "more than 4096 bytes"),
        ] {
            let message = read_key(content.as_bytes()).expect_err("no key");
            assert!(message.contains(problem), "{message}");
            assert!(
                !message.contains("fixture") && !message.contains("kkk"),
                "{message}"
            );
        }
    }

    #[test]
    fn paths_expand_home_and_start_at_the_given_directory() {
        let home = std::env::home_dir().expect("home");
        let base = Path::new("/base");
        assert_eq!(
            resolve_against(Path::new("~/a.key"), base),
            home.join("a.key")
        );
        assert_eq!(
            resolve_against(Path::new("keys/a.key"), base),
            base.join("keys/a.key")
        );
        assert_eq!(
            resolve_against(Path::new("~other/a.key"), base),
            base.join("~other/a.key")
        );
        #[cfg(unix)]
        assert_eq!(
            resolve_against(Path::new("/etc/a.key"), base),
            Path::new("/etc/a.key")
        );
    }

    #[test]
    fn a_missing_file_and_a_directory_are_named() {
        let dir = tempfile::tempdir().expect("tempdir");
        for path in [dir.path().join("gone.key"), dir.path().to_owned()] {
            let message = read(&path).expect_err("no key there");
            assert!(message.contains(&path.display().to_string()), "{message}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_others_can_open_is_refused_with_the_fix() {
        let dir = tempfile::tempdir().expect("tempdir");
        for mode in [0o640, 0o620, 0o604, 0o602, 0o644] {
            let path = key_file(dir.path(), b"fixture-key\n", mode);
            let message = read(&path).expect_err("open to others");
            assert!(
                message.contains(&format!("chmod 600 '{}'", path.display())),
                "{message}"
            );
            assert!(!message.contains("fixture-key"), "{message}");
        }
        for mode in [0o600, 0o400] {
            let path = dir.path().join("site-manager.key");
            std::fs::remove_file(&path).expect("remove");
            let path = key_file(dir.path(), b"fixture-key\n", mode);
            assert_eq!(read(&path).expect("private").expose_secret(), "fixture-key");
        }
    }

    /// Without a writer, opening a FIFO the ordinary way never returns.
    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_instead_of_waited_on() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .expect("mkfifo runs");
        assert!(made.success());
        let message = read(&path).expect_err("not a file");
        assert!(message.contains("not a regular file"), "{message}");
    }
}
