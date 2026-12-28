use super::types::{FileKind, FilePatch, Hunk, HunkLine, LineOp, Patch, PatchError, PatchLimits};
use crate::path::RelativePath;

const MAX_LINE_NUMBER: usize = 1 << 31;
const REGULAR_MODE: u32 = 0o100_644;
const EXECUTABLE_MODE: u32 = 0o100_755;

struct Parser<'a> {
    lines: Vec<&'a [u8]>,
    index: usize,
    limits: &'a PatchLimits,
    total_lines: usize,
}

#[derive(Default)]
struct Header {
    git_paths: Option<(RelativePath, RelativePath)>,
    old_mode: Option<u32>,
    new_mode: Option<u32>,
    created: Option<u32>,
    deleted: Option<u32>,
    rename_from: Option<RelativePath>,
    rename_to: Option<RelativePath>,
    index_mode: Option<u32>,
}

pub fn parse_patch(input: &[u8], limits: &PatchLimits) -> Result<Patch, PatchError> {
    if input.len() > limits.max_patch_bytes {
        return Err(PatchError::LimitExceeded {
            what: "patch size",
            limit: limits.max_patch_bytes as u64,
        });
    }
    let mut lines: Vec<&[u8]> = input.split(|byte| *byte == b'\n').collect();
    if lines.last().is_some_and(|last| last.is_empty()) {
        lines.pop();
    }
    let mut parser = Parser { lines, index: 0, limits, total_lines: 0 };
    parser.run()
}

fn trim_carriage_return(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn parse_error(line: usize, reason: &'static str) -> PatchError {
    PatchError::Parse { line, reason }
}

fn decode_quoted(text: &[u8]) -> Result<(Vec<u8>, &[u8]), &'static str> {
    let mut decoded = Vec::new();
    let mut index = 1;
    while index < text.len() {
        match text[index] {
            b'"' => return Ok((decoded, &text[index + 1..])),
            b'\\' => {
                index += 1;
                let escape = *text.get(index).ok_or("a quoted path ends inside an escape")?;
                match escape {
                    b'a' => decoded.push(7),
                    b'b' => decoded.push(8),
                    b'f' => decoded.push(12),
                    b'n' => decoded.push(b'\n'),
                    b'r' => decoded.push(b'\r'),
                    b't' => decoded.push(b'\t'),
                    b'v' => decoded.push(11),
                    b'\\' => decoded.push(b'\\'),
                    b'"' => decoded.push(b'"'),
                    b'0'..=b'3' => {
                        let digits =
                            text.get(index..index + 3).ok_or("a truncated octal escape")?;
                        if !digits.iter().all(|digit| (b'0'..=b'7').contains(digit)) {
                            return Err("a malformed octal escape");
                        }
                        let value = digits
                            .iter()
                            .fold(0_u32, |value, digit| value * 8 + u32::from(digit - b'0'));
                        decoded
                            .push(u8::try_from(value).map_err(|_| "an octal escape is too large")?);
                        index += 2;
                    }
                    _ => return Err("an unknown escape in a quoted path"),
                }
            }
            other => decoded.push(other),
        }
        index += 1;
    }
    Err("a quoted path is not closed")
}

fn parse_mode(text: &str, line: usize) -> Result<u32, PatchError> {
    let mode =
        u32::from_str_radix(text.trim(), 8).map_err(|_| parse_error(line, "bad file mode"))?;
    if mode != REGULAR_MODE && mode != EXECUTABLE_MODE {
        return Err(PatchError::Unsupported {
            what: "a file mode other than 100644 or 100755 (links and submodules)",
        });
    }
    Ok(mode)
}

fn parse_number(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|number| *number <= MAX_LINE_NUMBER)
}

fn parse_range(text: &str) -> Option<(usize, usize)> {
    match text.split_once(',') {
        Some((start, length)) => Some((parse_number(start)?, parse_number(length)?)),
        None => Some((parse_number(text)?, 1)),
    }
}

fn parse_hunk_header(line: &[u8]) -> Result<(usize, usize, usize, usize), &'static str> {
    let text =
        std::str::from_utf8(trim_carriage_return(line)).map_err(|_| "a hunk header is not text")?;
    let rest = text.strip_prefix("@@ -").ok_or("a hunk header must start with @@ -")?;
    let (ranges, _) = rest.split_once(" @@").ok_or("a hunk header is not closed with @@")?;
    let (old, new) = ranges.split_once(" +").ok_or("a hunk header has no new range")?;
    let (old_start, old_len) = parse_range(old).ok_or("a bad old range in a hunk header")?;
    let (new_start, new_len) = parse_range(new).ok_or("a bad new range in a hunk header")?;
    Ok((old_start, old_len, new_start, new_len))
}

fn hunk_begin(start: usize, length: usize) -> usize {
    if length == 0 { start } else { start.saturating_sub(1) }
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a [u8]> {
        self.lines.get(self.index).copied()
    }

    fn run(&mut self) -> Result<Patch, PatchError> {
        while let Some(line) = self.peek() {
            let next = self.lines.get(self.index + 1).copied();
            if line.starts_with(b"diff --git ")
                || (line.starts_with(b"--- ") && next.is_some_and(|next| next.starts_with(b"+++ ")))
            {
                break;
            }
            self.index += 1;
        }
        let mut patch = Patch::default();
        while self.peek().is_some() {
            if patch.files.len() >= self.limits.max_files {
                return Err(PatchError::LimitExceeded {
                    what: "files in a patch",
                    limit: self.limits.max_files as u64,
                });
            }
            patch.files.push(self.file()?);
        }
        if patch.files.is_empty() {
            return Err(parse_error(1, "the text contains no file patch"));
        }
        Ok(patch)
    }

    fn git_paths(&self, rest: &[u8]) -> Result<(RelativePath, RelativePath), PatchError> {
        let line = self.index + 1;
        let rest = trim_carriage_return(rest);
        let bad = |reason| parse_error(line, reason);
        let path = |bytes: &[u8]| {
            RelativePath::parse_bytes(bytes).map_err(|source| PatchError::BadPath { line, source })
        };
        if rest.first() == Some(&b'"') {
            let (left, tail) = decode_quoted(rest).map_err(bad)?;
            let tail = tail.strip_prefix(b" ").ok_or_else(|| bad("two paths are expected"))?;
            let right = if tail.first() == Some(&b'"') {
                decode_quoted(tail).map_err(bad)?.0
            } else {
                tail.to_vec()
            };
            let left =
                left.strip_prefix(b"a/").ok_or_else(|| bad("the old path needs an a/ prefix"))?;
            let right =
                right.strip_prefix(b"b/").ok_or_else(|| bad("the new path needs a b/ prefix"))?;
            return Ok((path(left)?, path(right)?));
        }
        let mut first = None;
        let mut candidate = 0;
        while let Some(offset) = rest[candidate..].windows(3).position(|window| window == b" b/") {
            let split = candidate + offset;
            candidate = split + 1;
            let Some(left) = rest[..split].strip_prefix(b"a/") else {
                continue;
            };
            let right = &rest[split + 3..];
            let (Ok(old), Ok(new)) = (path(left), path(right)) else {
                continue;
            };
            if old == new {
                return Ok((old, new));
            }
            first.get_or_insert((old, new));
        }
        first.ok_or_else(|| bad("the diff --git line has no a/ and b/ paths"))
    }

    fn side_path(
        &self,
        line_text: &[u8],
        marker: &str,
        prefix: u8,
    ) -> Result<Option<RelativePath>, PatchError> {
        let line = self.index + 1;
        let bad = |reason| parse_error(line, reason);
        let rest = trim_carriage_return(&line_text[marker.len()..]);
        let raw = if rest.first() == Some(&b'"') {
            decode_quoted(rest).map_err(bad)?.0
        } else {
            let end = rest.iter().position(|byte| *byte == b'\t').unwrap_or(rest.len());
            rest[..end].to_vec()
        };
        if raw == b"/dev/null" {
            return Ok(None);
        }
        let stripped = raw
            .strip_prefix(&[prefix, b'/'])
            .ok_or_else(|| bad("a path needs its a/ or b/ prefix"))?;
        RelativePath::parse_bytes(stripped)
            .map(Some)
            .map_err(|source| PatchError::BadPath { line, source })
    }

    fn rename_path(&self, text: &[u8]) -> Result<RelativePath, PatchError> {
        let line = self.index + 1;
        let text = trim_carriage_return(text);
        let raw = if text.first() == Some(&b'"') {
            decode_quoted(text).map_err(|reason| parse_error(line, reason))?.0
        } else {
            text.to_vec()
        };
        RelativePath::parse_bytes(&raw).map_err(|source| PatchError::BadPath { line, source })
    }

    fn extended_header(&mut self, header: &mut Header) -> Result<(), PatchError> {
        while let Some(raw) = self.peek() {
            if raw.starts_with(b"--- ")
                || raw.starts_with(b"@@ ")
                || raw.starts_with(b"diff --git ")
            {
                break;
            }
            let line = self.index + 1;
            let text = std::str::from_utf8(trim_carriage_return(raw))
                .map_err(|_| parse_error(line, "a header line is not text"))?;
            if let Some(mode) = text.strip_prefix("old mode ") {
                header.old_mode = Some(parse_mode(mode, line)?);
            } else if let Some(mode) = text.strip_prefix("new mode ") {
                header.new_mode = Some(parse_mode(mode, line)?);
            } else if let Some(mode) = text.strip_prefix("new file mode ") {
                header.created = Some(parse_mode(mode, line)?);
            } else if let Some(mode) = text.strip_prefix("deleted file mode ") {
                header.deleted = Some(parse_mode(mode, line)?);
            } else if let Some(path) = text.strip_prefix("rename from ") {
                header.rename_from = Some(self.rename_path(path.as_bytes())?);
            } else if let Some(path) = text.strip_prefix("rename to ") {
                header.rename_to = Some(self.rename_path(path.as_bytes())?);
            } else if text.starts_with("copy from ") || text.starts_with("copy to ") {
                return Err(PatchError::Unsupported { what: "copies" });
            } else if text.starts_with("Binary files ") || text.starts_with("GIT binary patch") {
                return Err(PatchError::Unsupported { what: "binary patches" });
            } else if text.starts_with("similarity index ")
                || text.starts_with("dissimilarity index ")
            {
            } else if let Some(rest) = text.strip_prefix("index ") {
                let mut parts = rest.split_whitespace();
                let _ = parts.next();
                if let Some(mode) = parts.next() {
                    header.index_mode = Some(parse_mode(mode, line)?);
                }
            } else {
                return Err(parse_error(line, "an unknown line in a file header"));
            }
            self.index += 1;
        }
        Ok(())
    }

    fn file(&mut self) -> Result<FilePatch, PatchError> {
        let start = self.index + 1;
        let mut header = Header::default();
        let mut has_git_header = false;
        if let Some(rest) = self.peek().and_then(|line| line.strip_prefix(b"diff --git ")) {
            header.git_paths = Some(self.git_paths(rest)?);
            has_git_header = true;
            self.index += 1;
            self.extended_header(&mut header)?;
        }
        let mut old_path = None;
        let mut new_path = None;
        let mut has_sides = false;
        if let Some(line) = self.peek().filter(|line| line.starts_with(b"--- ")) {
            old_path = self.side_path(line, "--- ", b'a')?;
            self.index += 1;
            let plus = self
                .peek()
                .filter(|line| line.starts_with(b"+++ "))
                .ok_or_else(|| parse_error(self.index + 1, "a --- line must be followed by +++"))?;
            new_path = self.side_path(plus, "+++ ", b'b')?;
            self.index += 1;
            has_sides = true;
        } else if !has_git_header {
            return Err(parse_error(start, "a file patch must start with diff --git or ---"));
        }
        let hunks = self.hunks()?;
        let patch = assemble(&header, old_path, new_path, has_sides, hunks, start)?;
        validate_hunks(&patch, start)?;
        Ok(patch)
    }

    fn hunks(&mut self) -> Result<Vec<Hunk>, PatchError> {
        let mut hunks = Vec::new();
        while self.peek().is_some_and(|line| line.starts_with(b"@@ ")) {
            if hunks.len() >= self.limits.max_hunks_per_file {
                return Err(PatchError::LimitExceeded {
                    what: "hunks in a file",
                    limit: self.limits.max_hunks_per_file as u64,
                });
            }
            hunks.push(self.hunk()?);
        }
        Ok(hunks)
    }

    fn hunk(&mut self) -> Result<Hunk, PatchError> {
        let header_line = self.index + 1;
        let header = self.lines[self.index];
        let (old_start, old_len, new_start, new_len) =
            parse_hunk_header(header).map_err(|reason| parse_error(header_line, reason))?;
        if old_len == 0 && new_len == 0 {
            return Err(parse_error(header_line, "a hunk without lines"));
        }
        self.index += 1;
        let (mut old_seen, mut new_seen) = (0_usize, 0_usize);
        let mut lines: Vec<HunkLine> = Vec::new();
        while old_seen < old_len || new_seen < new_len {
            let number = self.index + 1;
            let Some(raw) = self.peek() else {
                return Err(parse_error(number, "a hunk is shorter than its header says"));
            };
            let (op, text) = match raw.first() {
                Some(b' ') => (LineOp::Context, &raw[1..]),
                None => (LineOp::Context, raw),
                Some(b'-') => (LineOp::Remove, &raw[1..]),
                Some(b'+') => (LineOp::Add, &raw[1..]),
                Some(_) => return Err(parse_error(number, "an unexpected line inside a hunk")),
            };
            match op {
                LineOp::Context => {
                    old_seen += 1;
                    new_seen += 1;
                }
                LineOp::Remove => old_seen += 1,
                LineOp::Add => new_seen += 1,
            }
            if old_seen > old_len || new_seen > new_len {
                return Err(parse_error(number, "a hunk is longer than its header says"));
            }
            self.total_lines += 1;
            if self.total_lines > self.limits.max_total_lines {
                return Err(PatchError::LimitExceeded {
                    what: "lines in a patch",
                    limit: self.limits.max_total_lines as u64,
                });
            }
            if text.len() > self.limits.max_line_bytes {
                return Err(PatchError::LimitExceeded {
                    what: "bytes in a patch line",
                    limit: self.limits.max_line_bytes as u64,
                });
            }
            lines.push(HunkLine { op, text: text.to_vec(), newline: true });
            self.index += 1;
            if self.peek().is_some_and(|next| next.starts_with(b"\\")) {
                if let Some(last) = lines.last_mut() {
                    last.newline = false;
                }
                self.index += 1;
            }
        }
        Ok(Hunk { old_start, old_len, new_start, new_len, lines })
    }
}

fn assemble(
    header: &Header,
    old_path: Option<RelativePath>,
    new_path: Option<RelativePath>,
    has_sides: bool,
    hunks: Vec<Hunk>,
    start: usize,
) -> Result<FilePatch, PatchError> {
    let bad = |reason| parse_error(start, reason);
    let (old_path, new_path) = if has_sides {
        if let Some((git_old, git_new)) = &header.git_paths {
            let renamed = header.rename_from.is_some() || header.rename_to.is_some();
            let old_matches = old_path
                .as_ref()
                .is_none_or(|path| path == header.rename_from.as_ref().unwrap_or(git_old));
            let new_matches = new_path
                .as_ref()
                .is_none_or(|path| path == header.rename_to.as_ref().unwrap_or(git_new));
            if !old_matches || !new_matches || (!renamed && git_old != git_new) {
                return Err(bad("the paths of the header lines disagree"));
            }
        }
        (old_path, new_path)
    } else {
        let (git_old, git_new) =
            header.git_paths.clone().ok_or_else(|| bad("a file patch without paths"))?;
        let old = header.rename_from.clone().unwrap_or(git_old);
        let new = header.rename_to.clone().unwrap_or(git_new);
        let old = if header.created.is_some() { None } else { Some(old) };
        let new = if header.deleted.is_some() { None } else { Some(new) };
        (old, new)
    };
    let kind = match (&old_path, &new_path) {
        (None, Some(_)) => FileKind::Create,
        (Some(_), None) => FileKind::Delete,
        (Some(old), Some(new)) if old != new => FileKind::Rename,
        (Some(_), Some(_)) => FileKind::Modify,
        (None, None) => return Err(bad("a file patch that is neither created nor deleted")),
    };
    if (header.created.is_some() && kind != FileKind::Create)
        || (header.deleted.is_some() && kind != FileKind::Delete)
    {
        return Err(bad("a file mode line contradicts the paths"));
    }
    if (header.rename_from.is_some() || header.rename_to.is_some()) && kind != FileKind::Rename {
        return Err(bad("rename lines without a rename"));
    }
    if kind == FileKind::Rename && (header.rename_from.is_none() || header.rename_to.is_none()) {
        return Err(bad("a rename without rename from and rename to lines"));
    }
    let old_mode = header.old_mode.or(header.deleted).or(header.index_mode);
    let new_mode = header.new_mode.or(header.created).or(header.index_mode);
    Ok(FilePatch { kind, old_path, new_path, old_mode, new_mode, hunks })
}

fn validate_hunks(file: &FilePatch, start: usize) -> Result<(), PatchError> {
    let bad = |reason| parse_error(start, reason);
    let mut previous_end = 0_usize;
    for hunk in &file.hunks {
        let begin = hunk_begin(hunk.old_start, hunk.old_len);
        if begin < previous_end {
            return Err(bad("hunks overlap or are out of order"));
        }
        previous_end = begin.saturating_add(hunk.old_len);
        match file.kind {
            FileKind::Create if hunk.lines.iter().any(|line| line.op != LineOp::Add) => {
                return Err(bad("a created file may only have added lines"));
            }
            FileKind::Delete if hunk.lines.iter().any(|line| line.op != LineOp::Remove) => {
                return Err(bad("a deleted file may only have removed lines"));
            }
            _ => {}
        }
    }
    Ok(())
}
