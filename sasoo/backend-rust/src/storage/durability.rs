use std::{fs, io, path::Path};

pub(crate) fn sync_file(path: &Path) -> io::Result<()> {
    // FlushFileBuffers requires a writable handle on Windows.
    fs::OpenOptions::new()
        .read(true)
        .write(cfg!(windows))
        .open(path)?
        .sync_all()
}

#[cfg(unix)]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}

#[cfg(not(unix))]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    // Windows has no portable directory fsync. Callers still flush the file.
    // Directory entry durability after power loss needs separate verification.
    if !fs::metadata(path)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "Expected a directory",
        ));
    }
    Ok(())
}
