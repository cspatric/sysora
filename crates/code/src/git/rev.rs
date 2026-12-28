use super::error::GitError;
use super::id::{ObjectId, ObjectKind, hex_value};
use super::object::Tag;
use super::refs::validate_reference_name;
use super::repo::Repository;
use crate::path::RelativePath;

const MAX_SPEC_BYTES: usize = 1024;
const MAX_ANCESTOR_STEPS: usize = 100_000;
const MAX_PEEL_STEPS: usize = 16;
const PSEUDO_REFERENCES: [&str; 4] = ["ORIG_HEAD", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeelTarget {
    Any,
    Commit,
    Tree,
    Blob,
    Tag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Suffix {
    Parent(usize),
    Ancestor(usize),
    Peel(PeelTarget),
}

fn split_spec(spec: &str) -> (&str, Option<&str>) {
    let mut depth = 0_usize;
    for (index, character) in spec.char_indices() {
        match character {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => return (&spec[..index], Some(&spec[index + 1..])),
            _ => {}
        }
    }
    (spec, None)
}

fn split_number(text: &str) -> Result<(usize, &str), &'static str> {
    let end = text.find(|character: char| !character.is_ascii_digit()).unwrap_or(text.len());
    let (digits, rest) = text.split_at(end);
    if digits.is_empty() {
        return Ok((1, rest));
    }
    let number = digits.parse().map_err(|_| "the number is too large")?;
    Ok((number, rest))
}

fn parse_suffixes(mut rest: &str) -> Result<Vec<Suffix>, &'static str> {
    let mut suffixes = Vec::new();
    while let Some(first) = rest.chars().next() {
        rest = &rest[first.len_utf8()..];
        match first {
            '^' => {
                if let Some(inner) = rest.strip_prefix('{') {
                    let close = inner.find('}').ok_or("unterminated ^{ operator")?;
                    let target = match &inner[..close] {
                        "" => PeelTarget::Any,
                        "commit" => PeelTarget::Commit,
                        "tree" => PeelTarget::Tree,
                        "blob" => PeelTarget::Blob,
                        "tag" => PeelTarget::Tag,
                        _ => return Err("unsupported ^{...} operator"),
                    };
                    suffixes.push(Suffix::Peel(target));
                    rest = &inner[close + 1..];
                } else {
                    let (number, tail) = split_number(rest)?;
                    suffixes.push(Suffix::Parent(number));
                    rest = tail;
                }
            }
            '~' => {
                let (number, tail) = split_number(rest)?;
                suffixes.push(Suffix::Ancestor(number));
                rest = tail;
            }
            _ => return Err("unexpected character after the revision name"),
        }
    }
    Ok(suffixes)
}

fn is_hexadecimal(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| hex_value(byte).is_some())
}

impl Repository {
    pub fn resolve(&self, spec: &str) -> Result<ObjectId, GitError> {
        let bad = |reason| GitError::BadRevision { spec: spec.to_owned(), reason };
        if spec.is_empty() || spec.len() > MAX_SPEC_BYTES {
            return Err(bad("the revision is empty or too long"));
        }
        if spec.chars().any(char::is_control) {
            return Err(bad("the revision contains control characters"));
        }
        if spec.contains("@{") || spec.contains("..") || spec.starts_with(':') {
            return Err(bad("reflog, range and index syntaxes are not supported"));
        }
        let (revision, path) = split_spec(spec);
        let end = revision.find(['^', '~']).unwrap_or(revision.len());
        let (base, rest) = revision.split_at(end);
        let suffixes = parse_suffixes(rest).map_err(bad)?;
        let mut id = self.resolve_base(base, spec)?;
        for suffix in suffixes {
            id = self.apply_suffix(id, suffix, spec)?;
        }
        if let Some(path) = path {
            let tree = self.peel_to_tree(&id)?;
            if path.is_empty() {
                return Ok(tree);
            }
            let path = RelativePath::parse(path)?;
            let entry = self
                .entry_in_tree(&tree, &path)?
                .ok_or_else(|| bad("the path does not exist in that revision"))?;
            return Ok(entry.id);
        }
        if !self.contains(&id)? {
            return Err(GitError::MissingObject { id });
        }
        Ok(id)
    }

    pub fn resolve_commit(&self, spec: &str) -> Result<ObjectId, GitError> {
        let id = self.resolve(spec)?;
        self.peel_to_commit(&id)
    }

    fn resolve_base(&self, base: &str, spec: &str) -> Result<ObjectId, GitError> {
        let bad = |reason| GitError::BadRevision { spec: spec.to_owned(), reason };
        if base.is_empty() {
            return Err(bad("the revision has no name"));
        }
        if base == "@" || base == "HEAD" {
            return self
                .head_commit()?
                .ok_or_else(|| bad("HEAD points to a branch without commits"));
        }
        if let Some(id) = ObjectId::from_hex(base) {
            return Ok(id);
        }
        if PSEUDO_REFERENCES.contains(&base)
            && let Some(id) = self.refs.resolve(base)?
        {
            return Ok(id);
        }
        let mut candidates = Vec::with_capacity(6);
        if base.contains('/') {
            candidates.push(base.to_owned());
        }
        candidates.extend([
            format!("refs/{base}"),
            format!("refs/tags/{base}"),
            format!("refs/heads/{base}"),
            format!("refs/remotes/{base}"),
            format!("refs/remotes/{base}/HEAD"),
        ]);
        for candidate in candidates {
            if validate_reference_name(&candidate).is_err() {
                continue;
            }
            if let Some(id) = self.refs.resolve(&candidate)? {
                return Ok(id);
            }
        }
        if is_hexadecimal(base) && base.len() < 40 {
            return self.expand_prefix(base);
        }
        Err(bad("no reference or object has this name"))
    }

    fn apply_suffix(&self, id: ObjectId, suffix: Suffix, spec: &str) -> Result<ObjectId, GitError> {
        let bad = |reason| GitError::BadRevision { spec: spec.to_owned(), reason };
        match suffix {
            Suffix::Parent(0) | Suffix::Peel(PeelTarget::Commit) => self.peel_to_commit(&id),
            Suffix::Parent(number) => {
                let commit = self.commit(&self.peel_to_commit(&id)?)?;
                commit
                    .parents
                    .get(number - 1)
                    .copied()
                    .ok_or_else(|| bad("the commit has no such parent"))
            }
            Suffix::Ancestor(steps) => {
                if steps > MAX_ANCESTOR_STEPS {
                    return Err(bad("the ancestor distance is too large"));
                }
                let mut current = self.peel_to_commit(&id)?;
                for _ in 0..steps {
                    current =
                        *self.commit(&current)?.parents.first().ok_or_else(|| {
                            bad("the history is shorter than the requested distance")
                        })?;
                }
                Ok(current)
            }
            Suffix::Peel(PeelTarget::Tree) => self.peel_to_tree(&id),
            Suffix::Peel(PeelTarget::Tag) => {
                if self.read_object(&id)?.kind == ObjectKind::Tag {
                    Ok(id)
                } else {
                    Err(bad("the object is not a tag"))
                }
            }
            Suffix::Peel(target) => {
                let peeled = self.peel_tags(id)?;
                if target == PeelTarget::Blob && self.read_object(&peeled)?.kind != ObjectKind::Blob
                {
                    return Err(bad("the object is not a blob"));
                }
                Ok(peeled)
            }
        }
    }

    fn peel_tags(&self, id: ObjectId) -> Result<ObjectId, GitError> {
        let mut current = id;
        for _ in 0..MAX_PEEL_STEPS {
            let object = self.read_object(&current)?;
            if object.kind != ObjectKind::Tag {
                return Ok(current);
            }
            current = Tag::parse(current, &object.data)?.target;
        }
        Err(GitError::LimitExceeded { what: "tag nesting", limit: MAX_PEEL_STEPS as u64 })
    }
}

#[cfg(test)]
mod tests {
    use super::{PeelTarget, Suffix, parse_suffixes, split_spec};

    #[test]
    fn a_specification_is_split_at_the_first_colon_outside_braces() {
        assert_eq!(split_spec("HEAD:src/a.rs"), ("HEAD", Some("src/a.rs")));
        assert_eq!(split_spec("v1^{tree}:a"), ("v1^{tree}", Some("a")));
        assert_eq!(split_spec("main"), ("main", None));
        assert_eq!(split_spec("a:b:c"), ("a", Some("b:c")));
    }

    #[test]
    fn suffixes_are_parsed_in_order_with_default_counts() {
        assert_eq!(
            parse_suffixes("~2^^2^{tree}~").unwrap(),
            vec![
                Suffix::Ancestor(2),
                Suffix::Parent(1),
                Suffix::Parent(2),
                Suffix::Peel(PeelTarget::Tree),
                Suffix::Ancestor(1),
            ]
        );
        assert_eq!(parse_suffixes("^0").unwrap(), vec![Suffix::Parent(0)]);
        assert_eq!(parse_suffixes("^{}").unwrap(), vec![Suffix::Peel(PeelTarget::Any)]);
    }

    #[test]
    fn malformed_suffixes_are_rejected() {
        for text in ["^{commit", "^{bogus}", "~99999999999999999999999", "^x", "~~x"] {
            assert!(parse_suffixes(text).is_err(), "{text}");
        }
    }
}
