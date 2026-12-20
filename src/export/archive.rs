//! Read a single size-bounded zstd frame and validate the complete tar
//! structure. Never extract paths or let extensions reinterpret a member.
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};

pub(crate) const MAX_ARCHIVE: usize = 34 * 1024 * 1024;
const DATA_LIMIT: usize = 32 * 1024 * 1024;
const TAR_LIMIT: usize = DATA_LIMIT + 64 * 1024;
const INVALID: &str = "invalid or truncated tar.zst archive";
type Result<T> = std::result::Result<T, &'static str>;

pub(super) fn decompress(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > MAX_ARCHIVE || !bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return Err(INVALID);
    }
    let mut decoder = zstd::Decoder::with_buffer(Cursor::new(bytes))
        .map_err(|_| INVALID)?
        .single_frame();
    decoder.window_log_max(25).map_err(|_| INVALID)?;
    let mut plain = Vec::new();
    (&mut decoder)
        .take(TAR_LIMIT as u64 + 1)
        .read_to_end(&mut plain)
        .map_err(|_| INVALID)?;
    if plain.len() > TAR_LIMIT
        || plain.len() % 512 != 0
        || decoder.finish().position() != bytes.len() as u64
    {
        return Err("oversized, incomplete or concatenated archive");
    }
    Ok(plain)
}

pub(super) fn members(plain: &[u8]) -> Result<BTreeMap<String, &[u8]>> {
    let mut archive = tar::Archive::new(Cursor::new(plain));
    let mut members = BTreeMap::new();
    let mut next = 0;
    let mut remaining = DATA_LIMIT;
    for entry in archive.entries().map_err(|_| INVALID)?.raw(true) {
        let entry = entry.map_err(|_| INVALID)?;
        if !entry.header().entry_type().is_file() || entry.raw_header_position() != next as u64 {
            return Err("only consecutive regular tar members are accepted");
        }
        if members.len() > super::STREAMS.len() {
            return Err("too many archive members");
        }
        let name =
            String::from_utf8(entry.header().path_bytes().into_owned()).map_err(|_| INVALID)?;
        // An exact allowlist also rejects alternate spellings and traversal.
        let size = usize::try_from(entry.size()).map_err(|_| INVALID)?;
        if name == "manifest.json" {
            if size > 16 * 1024 {
                return Err("manifest exceeds 16 KiB");
            }
        } else if super::STREAMS
            .iter()
            .any(|kind| name == format!("data/{kind}.ndjson"))
        {
            remaining = remaining
                .checked_sub(size)
                .ok_or("combined stream data exceeds 32 MiB")?;
        } else {
            return Err("unsupported or unsafe archive member");
        }
        let start = next + 512;
        let end = start + size;
        let data = plain.get(start..end).ok_or(INVALID)?;
        if members.insert(name, data).is_some() {
            return Err("duplicate archive member");
        }
        next = end.next_multiple_of(512);
        if plain[end..next].iter().any(|b| *b != 0) {
            return Err(INVALID);
        }
    }
    if plain.len() < next + 1024 || plain[next..].iter().any(|b| *b != 0) {
        return Err("missing tar terminator or unexpected trailing data");
    }
    Ok(members)
}
