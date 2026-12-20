//! Bounded reads, without following final symlinks or blocking on named pipes.
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use crate::CliError;

pub(crate) fn read(
    path: &Path,
    limit: usize,
    secret: bool,
    failure: &'static str,
) -> Result<Vec<u8>, CliError> {
    let invalid = || CliError::File(failure);
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(invalid());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| invalid())?;
    let info = file.metadata().map_err(|_| invalid())?;
    if !info.is_file() || info.len() > limit as u64 {
        return Err(invalid());
    }
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        if !matches!(info.permissions().mode() & 0o777, 0o400 | 0o600) {
            return Err(CliError::File(
                "bearer file must be private (mode 0600 or 0400)",
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = secret;
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > limit {
        return Err(invalid());
    }
    Ok(bytes)
}

pub(crate) fn local(path: &Path) -> Result<&Path, CliError> {
    let Some(raw) = path.to_str() else {
        return Ok(path);
    };
    if let Some(file) = raw.strip_prefix("file://") {
        if Path::new(file).is_absolute() && !file.contains(['?', '#']) {
            return Ok(Path::new(file));
        }
    } else if !raw.contains("://") {
        return Ok(path);
    }
    Err(CliError::File("use a local path or absolute file:// URI"))
}

pub(crate) fn require_new(output: &Path) -> Result<(), CliError> {
    match fs::symlink_metadata(output) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && output.file_name().is_some() => {
            Ok(())
        }
        _ => Err(CliError::File("output already exists or is inaccessible")),
    }
}

/// Publish a complete, verified archive with owner-only permissions on Unix.
/// Even a destination created after the initial existence check must survive.
pub(crate) fn publish(output: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let invalid = |_| CliError::File("cannot write private archive in the output directory");
    let dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(invalid)?;
    file.write_all(bytes).map_err(invalid)?;
    file.as_file().sync_all().map_err(invalid)?;
    file.persist_noclobber(output).map_err(|_| {
        CliError::File("cannot publish archive without overwriting an existing path")
    })?;
    Ok(())
}
