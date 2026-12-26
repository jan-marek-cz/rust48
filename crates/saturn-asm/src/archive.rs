//! Reads the assembly sources in an rlib, which is a GNU `ar` archive.

/// The text of every object file in an archive. Other members, such as crate
/// metadata, are skipped.
pub fn objects(archive: &[u8]) -> Result<Vec<&str>, String> {
    let mut rest = archive.strip_prefix(b"!<arch>\n").ok_or("not an archive")?;
    let mut long_names = "";
    let mut objects = Vec::new();
    while !rest.is_empty() {
        let (header, after) = rest
            .split_at_checked(60)
            .ok_or("truncated archive header")?;
        let header = str::from_utf8(header).map_err(|_| "bad archive header")?;
        let field = |range| {
            header
                .get(range)
                .map(str::trim_end)
                .ok_or("bad archive header")
        };
        let size: usize = field(48..58)?
            .parse()
            .map_err(|_| "bad archive member size")?;
        let (data, after) = after
            .split_at_checked(size)
            .ok_or("truncated archive member")?;
        // Members start at even offsets.
        rest = after.get(size % 2..).unwrap_or_default();

        let text = || str::from_utf8(data).map_err(|_| "archive member is not text");
        let mut name = field(0..16)?;
        if name == "//" {
            long_names = text()?;
            continue;
        }
        // "/123" is an offset into the table of long names.
        if let Some(offset) = name.strip_prefix('/').and_then(|n| n.parse::<usize>().ok()) {
            name = long_names
                .get(offset..)
                .and_then(|n| n.lines().next())
                .ok_or("bad name")?;
        }
        if name.trim_end_matches('/').ends_with(".o") {
            objects.push(text()?);
        }
    }
    Ok(objects)
}
