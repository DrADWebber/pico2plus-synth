// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files inside archives for the render commands (`song.zip:song.mod`) and `synth-host ls-archive` (PLAN M8.20,
//! UI-10), through `synth_core::fs::archive` reading the file in pieces as the board will.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use synth_core::fs::archive::{Archive, ArchiveError, ReadAt, ReadError, Workspace, is_archive_name};

/// An archive on disk, read at offsets.
pub(crate) struct DiskFile {
    file: File,
    len: u64,
}

impl ReadAt for DiskFile {
    fn size(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, ReadError> {
        self.file.seek(SeekFrom::Start(offset)).map_err(|_| ReadError)?;
        self.file.read(buf).map_err(|_| ReadError)
    }
}

pub(crate) fn open_disk(path: &str) -> Result<DiskFile, String> {
    let file = File::open(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let len = file.metadata().map_err(|e| format!("cannot read {path}: {e}"))?.len();
    Ok(DiskFile { file, len })
}

pub(crate) fn err(path: &str, e: ArchiveError) -> String {
    format!("{path}: {}", e.message())
}

/// Splits `archive.zip:inner/name.mod` into the archive and the inner name, if the part before a `:` names an
/// archive (`.zip`, `.tar.gz`, `.tgz`, `.gz`).
fn split(path: &str) -> Option<(&str, &str)> {
    path.match_indices(':')
        .map(|(i, _)| (&path[..i], &path[i + 1..]))
        .find(|(outer, _)| is_archive_name(outer.as_bytes()))
}

/// The bytes of `path`: a plain file, `archive:inner` for a file inside an archive, or `archive:` for the first
/// playable file in it.
pub fn read_input(path: &str) -> Result<Vec<u8>, String> {
    let Some((outer, inner)) = split(path) else {
        return std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"));
    };
    let mut rd = open_disk(outer)?;
    let mut ws = Box::new(Workspace::new());
    let archive = Archive::open(&mut rd, &mut ws, outer.as_bytes()).map_err(|e| err(outer, e))?;
    let loc = if inner.is_empty() {
        let mut name = [0u8; 256];
        let (loc, n) = archive
            .first_playable(&mut rd, &mut ws, &mut name)
            .map_err(|e| err(outer, e))?;
        println!("{outer}: playing {}", String::from_utf8_lossy(&name[..n]));
        loc
    } else {
        archive
            .find(&mut rd, &mut ws, inner.as_bytes())
            .map_err(|e| format!("{outer}: {inner}: {}", e.message()))?
    };
    let size = usize::try_from(loc.size).map_err(|_| format!("{path}: too big"))?;
    let mut out = vec![0u8; size];
    archive
        .extract(&mut rd, &mut ws, &loc, &mut out)
        .map_err(|e| err(path, e))?;
    Ok(out)
}

/// `synth-host ls-archive <file>`: one line per file, size and name, playable ones marked `*`.
pub fn ls(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: synth-host ls-archive <file.zip|.tar.gz|.tgz|.gz>".to_string());
    };
    let mut rd = open_disk(path)?;
    let mut ws = Box::new(Workspace::new());
    let archive = Archive::open(&mut rd, &mut ws, path.as_bytes()).map_err(|e| err(path, e))?;
    println!("{path}: {:?}", archive.format());
    let count = archive
        .list(&mut rd, &mut ws, |e| {
            let mark = if synth_core::fs::archive::is_playable(e.name) {
                '*'
            } else {
                ' '
            };
            let cut = if e.name_truncated { "…" } else { "" };
            println!("{mark} {:>10}  {}{cut}", e.size(), String::from_utf8_lossy(e.name));
            true
        })
        .map_err(|e| err(path, e))?;
    println!("{count} files");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: UI-10
    #[test]
    fn archive_paths_split_at_the_archive_name() {
        assert_eq!(split("a/x.zip:b/c.mod"), Some(("a/x.zip", "b/c.mod")));
        assert_eq!(split("x.tar.gz:"), Some(("x.tar.gz", "")));
        assert_eq!(split("odd:name/x.TGZ:y.xm"), Some(("odd:name/x.TGZ", "y.xm")));
        assert_eq!(split("plain.mod"), None);
        assert_eq!(split("c:/music/plain.mod"), None);
    }
}
