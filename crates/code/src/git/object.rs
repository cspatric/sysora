use serde::Serialize;

use super::error::GitError;
use super::id::{ID_BYTES, ObjectId, ObjectKind};

const MAX_PARENTS: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub time: i64,
    pub offset_minutes: i32,
}

impl Signature {
    pub fn parse(line: &[u8]) -> Self {
        let text = String::from_utf8_lossy(line);
        let Some(close) = text.rfind('>') else {
            return Self {
                name: text.trim().to_owned(),
                email: String::new(),
                time: 0,
                offset_minutes: 0,
            };
        };
        let Some(open) = text[..close].rfind('<') else {
            return Self {
                name: text.trim().to_owned(),
                email: String::new(),
                time: 0,
                offset_minutes: 0,
            };
        };
        let name = text[..open].trim().to_owned();
        let email = text[open + 1..close].to_owned();
        let mut rest = text[close + 1..].split_whitespace();
        let time = rest.next().and_then(|value| value.parse().ok()).unwrap_or(0);
        let offset_minutes = rest.next().map_or(0, parse_offset);
        Self { name, email, time, offset_minutes }
    }
}

fn parse_offset(text: &str) -> i32 {
    let bytes = text.as_bytes();
    if bytes.len() != 5 || !matches!(bytes[0], b'+' | b'-') {
        return 0;
    }
    let Ok(hours) = text[1..3].parse::<i32>() else {
        return 0;
    };
    let Ok(minutes) = text[3..5].parse::<i32>() else {
        return 0;
    };
    let total = hours * 60 + minutes;
    if bytes[0] == b'-' { -total } else { total }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Commit {
    pub tree: ObjectId,
    pub parents: Vec<ObjectId>,
    pub author: Signature,
    pub committer: Signature,
    pub message: String,
    pub signed: bool,
}

impl Commit {
    pub fn parse(id: ObjectId, data: &[u8]) -> Result<Self, GitError> {
        let corrupt = |reason| GitError::CorruptObject { id, reason };
        let (header, message) = split_header(data);
        let mut tree = None;
        let mut parents = Vec::new();
        let mut author = None;
        let mut committer = None;
        let mut signed = false;
        for line in header.split(|byte| *byte == b'\n') {
            if line.is_empty() || line[0] == b' ' {
                continue;
            }
            let (key, value) = match line.iter().position(|byte| *byte == b' ') {
                Some(position) => (&line[..position], &line[position + 1..]),
                None => (line, &line[line.len()..]),
            };
            match key {
                b"tree" => {
                    tree = Some(parse_hex_id(value).ok_or_else(|| corrupt("bad tree id"))?);
                }
                b"parent" => {
                    if parents.len() >= MAX_PARENTS {
                        return Err(corrupt("too many parents"));
                    }
                    parents.push(parse_hex_id(value).ok_or_else(|| corrupt("bad parent id"))?);
                }
                b"author" => author = Some(Signature::parse(value)),
                b"committer" => committer = Some(Signature::parse(value)),
                b"gpgsig" | b"gpgsig-sha256" => signed = true,
                _ => {}
            }
        }
        let tree = tree.ok_or_else(|| corrupt("no tree"))?;
        let committer = committer.ok_or_else(|| corrupt("no committer"))?;
        let author = author.unwrap_or_else(|| committer.clone());
        Ok(Self {
            tree,
            parents,
            author,
            committer,
            message: String::from_utf8_lossy(message).into_owned(),
            signed,
        })
    }

    pub fn summary(&self) -> &str {
        self.message.lines().next().unwrap_or_default().trim_end()
    }
}

fn split_header(data: &[u8]) -> (&[u8], &[u8]) {
    let Some(position) = data.windows(2).position(|window| window == b"\n\n") else {
        return (data, &[]);
    };
    (&data[..position], &data[position + 2..])
}

fn parse_hex_id(value: &[u8]) -> Option<ObjectId> {
    ObjectId::from_hex(std::str::from_utf8(value).ok()?.trim())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub target: ObjectId,
    pub target_kind: ObjectKind,
    pub name: String,
    pub tagger: Option<Signature>,
    pub message: String,
}

impl Tag {
    pub fn parse(id: ObjectId, data: &[u8]) -> Result<Self, GitError> {
        let corrupt = |reason| GitError::CorruptObject { id, reason };
        let (header, message) = split_header(data);
        let mut target = None;
        let mut target_kind = None;
        let mut name = String::new();
        let mut tagger = None;
        for line in header.split(|byte| *byte == b'\n') {
            let Some(position) = line.iter().position(|byte| *byte == b' ') else {
                continue;
            };
            let (key, value) = (&line[..position], &line[position + 1..]);
            match key {
                b"object" => {
                    target = Some(parse_hex_id(value).ok_or_else(|| corrupt("bad target id"))?);
                }
                b"type" => {
                    target_kind =
                        Some(ObjectKind::parse(value).ok_or_else(|| corrupt("bad target type"))?);
                }
                b"tag" => name = String::from_utf8_lossy(value).into_owned(),
                b"tagger" => tagger = Some(Signature::parse(value)),
                _ => {}
            }
        }
        Ok(Self {
            target: target.ok_or_else(|| corrupt("no target"))?,
            target_kind: target_kind.ok_or_else(|| corrupt("no target type"))?,
            name,
            tagger,
            message: String::from_utf8_lossy(message).into_owned(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryType {
    Tree,
    File { executable: bool },
    Symlink,
    Gitlink,
    Unknown,
}

impl EntryType {
    pub fn from_mode(mode: u32) -> Self {
        match mode & 0o170_000 {
            0o040_000 => Self::Tree,
            0o100_000 => Self::File { executable: mode & 0o111 != 0 },
            0o120_000 => Self::Symlink,
            0o160_000 => Self::Gitlink,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub mode: u32,
    pub name: Vec<u8>,
    pub id: ObjectId,
}

impl TreeEntry {
    pub fn entry_type(&self) -> EntryType {
        EntryType::from_mode(self.mode)
    }

    pub fn is_tree(&self) -> bool {
        self.entry_type() == EntryType::Tree
    }

    pub fn name_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.name).ok()
    }
}

pub fn parse_tree(
    id: ObjectId,
    data: &[u8],
    max_entries: usize,
) -> Result<Vec<TreeEntry>, GitError> {
    let corrupt = |reason| GitError::CorruptObject { id, reason };
    let mut entries = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        if entries.len() >= max_entries {
            return Err(GitError::LimitExceeded {
                what: "tree entries",
                limit: max_entries as u64,
            });
        }
        let space = rest
            .iter()
            .position(|byte| *byte == b' ')
            .ok_or_else(|| corrupt("tree entry without mode"))?;
        let mode = parse_octal(&rest[..space]).ok_or_else(|| corrupt("bad tree entry mode"))?;
        rest = &rest[space + 1..];
        let nul = rest
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| corrupt("tree entry without name"))?;
        let name = rest[..nul].to_vec();
        if name.is_empty() {
            return Err(corrupt("empty tree entry name"));
        }
        rest = &rest[nul + 1..];
        if rest.len() < ID_BYTES {
            return Err(corrupt("truncated tree entry"));
        }
        let entry_id = ObjectId::from_slice(&rest[..ID_BYTES])
            .ok_or_else(|| corrupt("truncated tree entry"))?;
        rest = &rest[ID_BYTES..];
        entries.push(TreeEntry { mode, name, id: entry_id });
    }
    Ok(entries)
}

fn parse_octal(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 7 {
        return None;
    }
    digits.iter().try_fold(0_u32, |value, digit| match digit {
        b'0'..=b'7' => Some(value * 8 + u32::from(digit - b'0')),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Commit, EntryType, Signature, Tag, parse_tree};
    use crate::git::error::GitError;
    use crate::git::id::{ObjectId, ObjectKind};

    fn id(byte: u8) -> ObjectId {
        ObjectId::from_bytes([byte; 20])
    }

    #[test]
    fn a_signature_is_split_into_name_email_time_and_offset() {
        let signature = Signature::parse(b"Ada Lovelace <ada@example.com> 1700000000 +0130");
        assert_eq!(signature.name, "Ada Lovelace");
        assert_eq!(signature.email, "ada@example.com");
        assert_eq!(signature.time, 1_700_000_000);
        assert_eq!(signature.offset_minutes, 90);
        let west = Signature::parse(b"A <a@example.com> 5 -0800");
        assert_eq!(west.offset_minutes, -480);
        let odd = Signature::parse(b"no brackets at all");
        assert_eq!((odd.time, odd.email.as_str()), (0, ""));
        let broken = Signature::parse(b"A <a@example.com> notatime +xx00");
        assert_eq!((broken.time, broken.offset_minutes), (0, 0));
        let nested = Signature::parse(b"A <b> <c@example.com> 7 +0000");
        assert_eq!((nested.email.as_str(), nested.time), ("c@example.com", 7));
    }

    #[test]
    fn a_commit_with_parents_and_a_signature_block_parses() {
        let body = format!(
            "tree {}\nparent {}\nparent {}\nauthor A <a@example.com> 10 +0000\ncommitter C <c@example.com> 20 +0000\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n abc\n -----END PGP SIGNATURE-----\n\nsubject line\n\nbody text\n",
            id(1),
            id(2),
            id(3)
        );
        let commit = Commit::parse(id(9), body.as_bytes()).unwrap();
        assert_eq!(commit.tree, id(1));
        assert_eq!(commit.parents, [id(2), id(3)]);
        assert_eq!(commit.author.name, "A");
        assert_eq!(commit.committer.time, 20);
        assert!(commit.signed);
        assert_eq!(commit.summary(), "subject line");
        assert!(commit.message.ends_with("body text\n"));
    }

    #[test]
    fn a_commit_without_a_message_or_author_is_tolerated_and_one_without_a_tree_is_not() {
        let body = format!("tree {}\ncommitter C <c@example.com> 20 +0000\n", id(1));
        let commit = Commit::parse(id(9), body.as_bytes()).unwrap();
        assert_eq!(commit.message, "");
        assert_eq!(commit.author, commit.committer);
        let no_tree = Commit::parse(id(9), b"committer C <c@example.com> 20 +0000\n\nmsg");
        assert!(matches!(no_tree, Err(GitError::CorruptObject { reason: "no tree", .. })));
        let bad = Commit::parse(id(9), b"tree zz\ncommitter C <c> 1 +0000\n\n");
        assert!(matches!(bad, Err(GitError::CorruptObject { reason: "bad tree id", .. })));
    }

    #[test]
    fn a_tag_names_its_target() {
        let body = format!(
            "object {}\ntype commit\ntag v1\ntagger T <t@example.com> 30 +0000\n\nrelease\n",
            id(4)
        );
        let tag = Tag::parse(id(9), body.as_bytes()).unwrap();
        assert_eq!(
            (tag.target, tag.target_kind, tag.name.as_str()),
            (id(4), ObjectKind::Commit, "v1")
        );
        assert_eq!(tag.tagger.unwrap().time, 30);
        assert!(Tag::parse(id(9), b"type commit\n\n").is_err());
    }

    fn tree_bytes(entries: &[(&str, &[u8], ObjectId)]) -> Vec<u8> {
        let mut data = Vec::new();
        for (mode, name, entry) in entries {
            data.extend_from_slice(mode.as_bytes());
            data.push(b' ');
            data.extend_from_slice(name);
            data.push(0);
            data.extend_from_slice(entry.as_bytes());
        }
        data
    }

    #[test]
    fn a_tree_lists_entries_with_their_modes() {
        let data = tree_bytes(&[
            ("40000", b"dir", id(1)),
            ("100644", b"file.txt", id(2)),
            ("100755", b"run.sh", id(3)),
            ("120000", b"link", id(4)),
            ("160000", b"module", id(5)),
        ]);
        let entries = parse_tree(id(9), &data, 100).unwrap();
        let types: Vec<_> = entries.iter().map(super::TreeEntry::entry_type).collect();
        assert_eq!(
            types,
            [
                EntryType::Tree,
                EntryType::File { executable: false },
                EntryType::File { executable: true },
                EntryType::Symlink,
                EntryType::Gitlink
            ]
        );
        assert_eq!(entries[1].name_str(), Some("file.txt"));
        assert!(entries[0].is_tree());
    }

    #[test]
    fn malformed_trees_are_refused_and_never_panic() {
        let good = tree_bytes(&[("100644", b"a", id(1))]);
        for cut in 0..good.len() {
            let result = parse_tree(id(9), &good[..cut], 10);
            if cut != 0 {
                assert!(result.is_err(), "cut at {cut}");
            }
        }
        assert!(parse_tree(id(9), &tree_bytes(&[("10x644", b"a", id(1))]), 10).is_err());
        assert!(parse_tree(id(9), &tree_bytes(&[("100644", b"", id(1))]), 10).is_err());
        assert!(parse_tree(id(9), &tree_bytes(&[("11111111", b"a", id(1))]), 10).is_err());
        let two = tree_bytes(&[("100644", b"a", id(1)), ("100644", b"b", id(2))]);
        assert!(matches!(
            parse_tree(id(9), &two, 1),
            Err(GitError::LimitExceeded { what: "tree entries", limit: 1 })
        ));
    }
}
