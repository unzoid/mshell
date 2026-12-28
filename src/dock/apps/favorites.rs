//! The pinned items of the Windows taskbar, as Explorer keeps them in `Taskband\Favorites`.
//!
//! The value is a run of items: a zero byte, a little-endian u32 length, then a shell ID list of
//! that length, and a 0xff byte at the very end. A pinned shortcut is an ID of type 0x32 in that
//! list. Its file name is the ANSI text at offset 14, and its blocks carry the app user model id as
//! UTF-16 text behind the tag `1d 00 ef be 02 00`. Items that are not shortcuts are skipped.

/// One pinned shortcut, in the order Explorer keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PinnedEntry {
    /// The shortcut's file name in the TaskBar folder, such as `Helium.lnk`.
    pub file: String,
    pub aumid: Option<String>,
}

/// Reads the items of a `Favorites` value. A damaged value gives what could be read before the damage.
pub(crate) fn parse_favorites(blob: &[u8]) -> Vec<PinnedEntry> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < blob.len() && blob[at] == 0 {
        let Some(size) = read_u32(blob, at + 1) else {
            break;
        };
        let start = at + 5;
        let Some(end) = start.checked_add(size as usize) else {
            break;
        };
        if end > blob.len() {
            break;
        }
        if let Some(entry) = parse_item(&blob[start..end]) {
            out.push(entry);
        }
        at = end;
    }
    out
}

fn parse_item(item: &[u8]) -> Option<PinnedEntry> {
    let mut at = 0;
    while at + 2 <= item.len() {
        let cb = read_u16(item, at)? as usize;
        if cb == 0 || at + cb > item.len() {
            break;
        }
        let id = &item[at..at + cb];
        if read_u16(id, 2) == Some(0x32)
            && let Some(entry) = parse_link(id)
        {
            return Some(entry);
        }
        at += cb;
    }
    None
}

fn parse_link(id: &[u8]) -> Option<PinnedEntry> {
    let name = id.get(14..)?;
    let end = name.iter().position(|&b| b == 0)?;
    let short = std::str::from_utf8(&name[..end]).ok()?.trim();
    if short.is_empty() {
        return None;
    }
    // The short name is the 8.3 form, as in `DISCOR~1.LNK`. The long one is the first UTF-16 text of
    // the block that follows, 46 bytes in. Without it the short name is the best there is.
    let block = 14 + end + 1 + (14 + end + 1) % 2;
    let file = read_utf16(id, block + 46)
        .filter(|long| long.to_ascii_lowercase().ends_with(".lnk"))
        .unwrap_or_else(|| short.to_string());
    Some(PinnedEntry {
        file,
        aumid: find_string_block(id, 0x1d),
    })
}

/// UTF-16 text from `at` up to a zero unit, if it is well formed.
fn read_utf16(id: &[u8], at: usize) -> Option<String> {
    let mut units = Vec::new();
    let mut p = at;
    while let Some(unit) = read_u16(id, p) {
        if unit == 0 {
            break;
        }
        units.push(unit);
        p += 2;
    }
    let text = String::from_utf16(&units).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A text block of a link ID: `1d 00 ef be 02 00` and then UTF-16 text up to a zero unit.
fn find_string_block(id: &[u8], tag: u16) -> Option<String> {
    let needle = [tag as u8, (tag >> 8) as u8, 0xef, 0xbe, 0x02, 0x00];
    let at = id.windows(needle.len()).position(|w| w == needle)?;
    let mut units = Vec::new();
    let mut p = at + needle.len();
    while let Some(unit) = read_u16(id, p) {
        if unit == 0 {
            break;
        }
        units.push(unit);
        p += 2;
    }
    let text = String::from_utf16_lossy(&units);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let raw: [u8; 2] = bytes.get(at..at + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(raw))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::{PinnedEntry, parse_favorites};

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain([0, 0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn text_block(tag: u16, text: &str) -> Vec<u8> {
        let body = utf16(text);
        let mut out = vec![0x1a, 0x00];
        out.extend((body.len() as u32 + 10).to_le_bytes());
        out.extend(tag.to_le_bytes());
        out.extend([0xef, 0xbe, 0x02, 0x00]);
        out.extend(body);
        out
    }

    /// A link ID as Explorer writes it: the 8.3 name at offset 14, then a block whose UTF-16 long
    /// name starts 46 bytes in.
    fn link_id(short: &str, long: &str, aumid: Option<&str>) -> Vec<u8> {
        let mut body = vec![0xac, 0x09, 0x00, 0x00, 0xe6, 0x5c, 0x73, 0x5a, 0x20, 0x00];
        body.extend(short.bytes());
        body.push(0);
        if body.len() % 2 == 1 {
            body.push(0);
        }
        body.extend([0x46, 0x00, 0x09, 0x00, 0x04, 0x00, 0xef, 0xbe]);
        body.resize(body.len() + 38, 0);
        body.extend(utf16(long));
        if let Some(id) = aumid {
            body.extend(text_block(0x1d, id));
        }
        body.extend(text_block(0x1e, "UserPinned"));
        body.extend([0x1a, 0x00]);
        let mut out = Vec::new();
        out.extend(((body.len() + 4) as u16).to_le_bytes());
        out.extend(0x32u16.to_le_bytes());
        out.extend(body);
        out
    }

    fn item(ids: &[Vec<u8>]) -> Vec<u8> {
        let mut list = Vec::new();
        for id in ids {
            list.extend(id);
        }
        list.extend([0, 0]);
        let mut out = vec![0x00];
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(list);
        out
    }

    fn folder_id() -> Vec<u8> {
        let mut id = vec![0x3a, 0x00, 0x1f, 0x80];
        id.resize(0x3a, 0);
        id
    }

    fn blob(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out: Vec<u8> = items.iter().flatten().copied().collect();
        out.push(0xff);
        out
    }

    #[test]
    fn reads_names_and_ids_in_order() {
        let data = blob(&[
            item(&[
                folder_id(),
                link_id("HELIUM~1.LNK", "Helium.lnk", Some("Helium.XEWN")),
            ]),
            item(&[
                folder_id(),
                link_id(
                    "DISCOR~1.LNK",
                    "Discord Phoenix.lnk",
                    Some("com.discord.libdiscord"),
                ),
            ]),
            item(&[folder_id(), link_id("POLARI~1.LNK", "Polarity.lnk", None)]),
        ]);
        assert_eq!(
            parse_favorites(&data),
            vec![
                PinnedEntry {
                    file: "Helium.lnk".into(),
                    aumid: Some("Helium.XEWN".into()),
                },
                PinnedEntry {
                    file: "Discord Phoenix.lnk".into(),
                    aumid: Some("com.discord.libdiscord".into()),
                },
                PinnedEntry {
                    file: "Polarity.lnk".into(),
                    aumid: None,
                },
            ]
        );
    }

    #[test]
    fn skips_items_that_are_not_shortcuts() {
        let data = blob(&[
            item(&[folder_id()]),
            item(&[
                folder_id(),
                link_id("HELIUM~1.LNK", "Helium.lnk", Some("Helium.XEWN")),
            ]),
        ]);
        assert_eq!(parse_favorites(&data).len(), 1);
        assert_eq!(parse_favorites(&data)[0].file, "Helium.lnk");
    }

    #[test]
    fn a_short_name_is_used_when_the_long_one_is_missing() {
        let mut id = link_id("HELIUM~1.LNK", "Helium.lnk", Some("Helium.XEWN"));
        let long = utf16("Helium.lnk");
        let at = id
            .windows(long.len())
            .position(|w| w == long.as_slice())
            .unwrap();
        id[at..at + long.len()].fill(0);
        let data = blob(&[item(&[folder_id(), id])]);
        let entries = parse_favorites(&data);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file, "HELIUM~1.LNK");
        assert_eq!(entries[0].aumid.as_deref(), Some("Helium.XEWN"));
    }

    #[test]
    fn damaged_values_give_what_came_before() {
        let good = item(&[
            folder_id(),
            link_id("HELIUM~1.LNK", "Helium.lnk", Some("Helium.XEWN")),
        ]);
        let mut cut = blob(std::slice::from_ref(&good));
        cut.truncate(good.len() + 3);
        assert_eq_one(&parse_favorites(&cut));
        assert!(parse_favorites(&[]).is_empty());
        assert!(parse_favorites(&[0xff]).is_empty());
        assert!(parse_favorites(&[0x01, 0x02, 0x03]).is_empty());
    }

    fn assert_eq_one(entries: &[PinnedEntry]) {
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file, "Helium.lnk");
        assert_eq!(entries[0].aumid.as_deref(), Some("Helium.XEWN"));
    }
}
