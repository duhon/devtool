//! The three-way comparison of a configuration file between the local source, a shared
//! source and the cache (the shared source as of the last sync, the common base). Files are
//! compared by record: a Dictionary by set and variable, Templates by service, section and
//! template, Functions by service, hints line by line. A record both sides changed differently
//! is a conflict; the rest merges by itself. Without a base (the first sync) a record only one
//! side has is added to the other; only records both have differently conflict.
//!
//! Texts come out in a stable form (sorted keys, one record per line) so a difference shown
//! to the user is a record.

use super::sources::{DICTIONARY, FUNCTIONS, HINTS, TEMPLATES};
use serde_json::{Map, Value};
use similar::{Algorithm, capture_diff_slices};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dictionary,
    Templates,
    Functions,
    Hints,
}

impl Kind {
    /// The kind of a source's configuration file path.
    pub fn of(path: &str) -> Option<Self> {
        match path.split('/').collect::<Vec<_>>().as_slice() {
            [DICTIONARY] => Some(Self::Dictionary),
            [TEMPLATES] => Some(Self::Templates),
            [FUNCTIONS] => Some(Self::Functions),
            [HINTS, file] if file.ends_with(".md") => Some(Self::Hints),
            _ => None,
        }
    }
}

/// What differs between the local file, the shared one and their base.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Same,
    /// Only the local file changed since the base.
    Local,
    /// Only the shared file changed since the base.
    Source,
    /// Both changed, in different records.
    Both,
    Conflict,
}

/// The merged file: the two sides are the same unless `conflicts` records differ; then
/// `left` has the local side of them and `right` the shared one.
#[derive(Debug, PartialEq, Eq)]
pub struct Merged {
    pub left: String,
    pub right: String,
    pub conflicts: usize,
}

type Groups = BTreeMap<String, BTreeMap<String, Value>>;

/// A parsed Dictionary or Templates file.
#[derive(Default)]
struct Document {
    order: Vec<String>,
    groups: Groups,
}

fn parse(kind: Kind, text: &str) -> Result<Document, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let object = value
        .as_object()
        .ok_or("The file must hold a JSON object")?;
    let mut document = Document::default();
    let sets = match kind {
        Kind::Dictionary => {
            document.order = object
                .get("order")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            // A dictionary written before sets were named so keeps its sets in "profiles".
            object
                .get("sets")
                .or_else(|| object.get("profiles"))
                .and_then(Value::as_object)
                .ok_or(
                    "The Dictionary must hold {\"sets\": {\"<set>\": {\"<VARIABLE>\": value}}}",
                )?
        }
        // One group of records: the services.
        Kind::Functions => {
            document
                .groups
                .insert(String::new(), object.clone().into_iter().collect());
            return Ok(document);
        }
        _ => object,
    };
    for (name, records) in sets {
        let records = records
            .as_object()
            .ok_or_else(|| format!("\"{name}\" must be an object"))?;
        document.groups.insert(
            name.clone(),
            records
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
    }
    Ok(document)
}

fn render(kind: Kind, order: &[String], groups: &Groups) -> String {
    if kind == Kind::Functions {
        let services: Map<String, Value> = groups
            .values()
            .flatten()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let mut text = serde_json::to_string_pretty(&Value::Object(services)).unwrap_or_default();
        text.push('\n');
        return text;
    }
    let sets: Map<String, Value> = groups
        .iter()
        .map(|(name, records)| {
            let records: Map<String, Value> = records
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            (name.clone(), Value::Object(records))
        })
        .collect();
    let value = match kind {
        Kind::Dictionary => {
            let mut object = Map::new();
            object.insert(
                "order".into(),
                Value::Array(
                    order
                        .iter()
                        .filter(|name| groups.contains_key(*name))
                        .map(|name| Value::String(name.clone()))
                        .collect(),
                ),
            );
            object.insert("sets".into(), Value::Object(sets));
            Value::Object(object)
        }
        _ => Value::Object(sets),
    };
    let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
    text.push('\n');
    text
}

/// The stable form of a file.
pub fn stable(kind: Kind, text: &str) -> Result<String, String> {
    match kind {
        Kind::Hints => Ok(text.to_owned()),
        _ => {
            let document = parse(kind, text)?;
            Ok(render(kind, &document.order, &document.groups))
        }
    }
}

/// What each side keeps of a record and whether they conflict.
type Picked<'a, T> = (Option<&'a T>, Option<&'a T>, bool);

/// One record in the three versions: what each side keeps and whether they conflict.
/// `base` is `None` without a base, `Some(None)` for a record the base lacks.
fn pick<'a, T: PartialEq + ?Sized>(
    base: Option<Option<&'a T>>,
    local: Option<&'a T>,
    source: Option<&'a T>,
) -> Picked<'a, T> {
    if local == source {
        return (local, source, false);
    }
    match base {
        Some(base) if base == local => (source, source, false),
        Some(base) if base == source => (local, local, false),
        // Without a base a record one side lacks is new on the other.
        None if local.is_none() => (source, source, false),
        None if source.is_none() => (local, local, false),
        _ => (local, source, true),
    }
}

/// The pieces of a Templates section: the text before the first template (key ``) and each
/// template from its `@name` line to the next one, by name (a repeated name gets `#n`). A
/// piece is compared without the newlines that end it; those are kept as its separator.
fn pieces(text: &str) -> Vec<(String, String)> {
    let mut pieces: Vec<(String, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(header) = line.strip_prefix('@') {
            let name: String = header
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != '(')
                .collect();
            let mut key = format!("@{name}");
            let mut n = 1;
            while pieces.iter().any(|(other, _)| *other == key) {
                n += 1;
                key = format!("@{name}#{n}");
            }
            pieces.push((key, line.to_owned()));
        } else if let Some((_, text)) = pieces.last_mut() {
            text.push_str(line);
        } else {
            pieces.push((String::new(), line.to_owned()));
        }
    }
    pieces
}

/// A piece without its ending newlines, and those newlines.
fn trimmed(piece: &str) -> (String, String) {
    let body = piece.trim_end_matches('\n');
    (body.to_owned(), piece[body.len()..].to_owned())
}

/// The section text of the kept pieces, in `order`, separated by their own newlines (one at
/// least); it ends as `like` does.
fn join(
    order: &[String],
    kept: &BTreeMap<&String, &String>,
    tails: &BTreeMap<String, String>,
    like: &str,
) -> String {
    let mut text = String::new();
    let mut tail = String::new();
    for key in order {
        if let Some(piece) = kept.get(key) {
            if !text.is_empty() {
                text.push_str(if tail.is_empty() { "\n" } else { &tail });
            }
            text.push_str(piece);
            tail = tails.get(key).cloned().unwrap_or_default();
        }
    }
    if !text.is_empty() {
        text.push_str(&trimmed(like).1);
    }
    text
}

/// A Templates section both sides changed: merged template by template. The two sides' texts
/// (`None` for a side without the section) and the templates that conflict.
fn merge_section(
    base: Option<Option<&str>>,
    local: Option<&str>,
    source: Option<&str>,
) -> (Option<String>, Option<String>, usize) {
    let split =
        |text: Option<&str>| -> Vec<(String, String)> { text.map(pieces).unwrap_or_default() };
    let (b, l, s) = (base.map(&split), split(local), split(source));
    let mut tails = BTreeMap::new();
    for (key, piece) in s.iter().chain(&l) {
        tails.insert(key.clone(), trimmed(piece).1);
    }
    let map = |pieces: &[(String, String)]| -> BTreeMap<String, String> {
        pieces
            .iter()
            .map(|(key, piece)| (key.clone(), trimmed(piece).0))
            .collect()
    };
    let (bm, lm, sm) = (b.as_deref().map(map), map(&l), map(&s));
    let mut order: Vec<String> = l.iter().map(|(key, _)| key.clone()).collect();
    for (key, _) in &s {
        if !order.contains(key) {
            order.push(key.clone());
        }
    }
    let (mut left, mut right) = (BTreeMap::new(), BTreeMap::new());
    let mut conflicts = 0;
    for key in &order {
        let (kept_left, kept_right, conflict) = pick(
            bm.as_ref().map(|base| base.get(key)),
            lm.get(key),
            sm.get(key),
        );
        conflicts += usize::from(conflict);
        if let Some(text) = kept_left {
            left.insert(key, text);
        }
        if let Some(text) = kept_right {
            right.insert(key, text);
        }
    }
    let like = local.or(source).unwrap_or_default();
    let side = |kept: &BTreeMap<&String, &String>, had: bool| {
        (had || !kept.is_empty()).then(|| join(&order, kept, &tails, like))
    };
    let had = local.is_some() || source.is_some();
    (side(&left, had), side(&right, had), conflicts)
}

fn merge_documents(
    kind: Kind,
    base: Option<&Document>,
    local: &Document,
    source: &Document,
) -> Merged {
    let names: BTreeSet<&String> = local.groups.keys().chain(source.groups.keys()).collect();
    let none = BTreeMap::new();
    let (mut left, mut right) = (Groups::new(), Groups::new());
    let mut conflicts = 0;
    for name in names {
        let base_group = base.map(|base| base.groups.get(name).unwrap_or(&none));
        let (l, s) = (
            local.groups.get(name).unwrap_or(&none),
            source.groups.get(name).unwrap_or(&none),
        );
        let keys: BTreeSet<&String> = l
            .keys()
            .chain(s.keys())
            .chain(base_group.into_iter().flat_map(|group| group.keys()))
            .collect();
        let (mut left_group, mut right_group) = (BTreeMap::new(), BTreeMap::new());
        for key in keys {
            let base_value = base_group.map(|group| group.get(key));
            let (kept_left, kept_right, conflict) = pick(base_value, l.get(key), s.get(key));
            let texts = [kept_left, kept_right]
                .iter()
                .all(|value| value.is_none_or(Value::is_string));
            if conflict && kind == Kind::Templates && texts {
                // A section both changed merges by template.
                let (merged_left, merged_right, count) = merge_section(
                    base_value.map(|value| value.and_then(Value::as_str)),
                    kept_left.and_then(Value::as_str),
                    kept_right.and_then(Value::as_str),
                );
                conflicts += count;
                if let Some(value) = merged_left {
                    left_group.insert(key.clone(), Value::String(value));
                }
                if let Some(value) = merged_right {
                    right_group.insert(key.clone(), Value::String(value));
                }
                continue;
            }
            conflicts += usize::from(conflict);
            if let Some(value) = kept_left {
                left_group.insert(key.clone(), value.clone());
            }
            if let Some(value) = kept_right {
                right_group.insert(key.clone(), value.clone());
            }
        }
        // A set without variables stays or goes like a record.
        let marker = Value::Bool(true);
        let has = |document: &Document| document.groups.contains_key(name).then_some(&marker);
        let (kept_left, kept_right, _) = pick(
            base.map(|base| base.groups.contains_key(name).then_some(&marker)),
            has(local),
            has(source),
        );
        if kept_left.is_some() || !left_group.is_empty() {
            left.insert(name.clone(), left_group);
        }
        if kept_right.is_some() || !right_group.is_empty() {
            right.insert(name.clone(), right_group);
        }
    }
    let order = merged_order(base, local, source);
    Merged {
        left: render(kind, &order, &left),
        right: render(kind, &order, &right),
        conflicts,
    }
}

/// The set order: a side's own change wins; both sides' changes keep the local order with
/// the shared side's new names after it.
fn merged_order(base: Option<&Document>, local: &Document, source: &Document) -> Vec<String> {
    let base = base.map(|base| &base.order);
    if local.order == source.order {
        return local.order.clone();
    }
    if base == Some(&local.order) {
        return source.order.clone();
    }
    if base == Some(&source.order) {
        return local.order.clone();
    }
    let mut order = local.order.clone();
    for name in &source.order {
        if !order.contains(name) {
            order.push(name.clone());
        }
    }
    order
}

/// A run of lines both sides agree on, or the two sides' versions of a piece they changed.
enum Chunk {
    Same(String),
    Conflict(String, String),
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// A piece of the base a side replaced: base lines `start..end` became `lines`.
struct Hunk<'a> {
    start: usize,
    end: usize,
    lines: Vec<&'a str>,
}

fn hunks<'a>(base: &[&str], side: &[&'a str]) -> Vec<Hunk<'a>> {
    capture_diff_slices(Algorithm::Myers, base, side)
        .into_iter()
        .filter_map(|op| {
            let (tag, old, new) = op.as_tag_tuple();
            (tag != similar::DiffTag::Equal).then(|| Hunk {
                start: old.start,
                end: old.end,
                lines: side[new].to_vec(),
            })
        })
        .collect()
}

fn overlaps(hunk: &Hunk, start: usize, end: usize) -> bool {
    hunk.start < end || (hunk.start == end && hunk.end == hunk.start && start == end)
}

fn apply(base: &[&str], start: usize, end: usize, hunks: &[Hunk]) -> String {
    let mut text = String::new();
    let mut at = start;
    for hunk in hunks {
        text.extend(base[at..hunk.start].iter().copied());
        text.extend(hunk.lines.iter().copied());
        at = hunk.end;
    }
    text.extend(base[at..end].iter().copied());
    text
}

fn merge_lines(base: &[&str], local: &[&str], source: &[&str]) -> Vec<Chunk> {
    let (local_hunks, source_hunks) = (hunks(base, local), hunks(base, source));
    let (mut i, mut j, mut at) = (0, 0, 0);
    let mut chunks = Vec::new();
    while i < local_hunks.len() || j < source_hunks.len() {
        let local_first = j >= source_hunks.len()
            || (i < local_hunks.len() && local_hunks[i].start <= source_hunks[j].start);
        let (first, from) = if local_first {
            (&local_hunks[i], 0)
        } else {
            (&source_hunks[j], 1)
        };
        let (start, mut end) = (first.start, first.end);
        let (i0, j0) = (i, j);
        if from == 0 {
            i += 1;
        } else {
            j += 1;
        }
        loop {
            let mut grew = false;
            if i < local_hunks.len() && overlaps(&local_hunks[i], start, end) {
                end = end.max(local_hunks[i].end);
                i += 1;
                grew = true;
            }
            if j < source_hunks.len() && overlaps(&source_hunks[j], start, end) {
                end = end.max(source_hunks[j].end);
                j += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        chunks.push(Chunk::Same(base[at..start].concat()));
        let mine = apply(base, start, end, &local_hunks[i0..i]);
        let theirs = apply(base, start, end, &source_hunks[j0..j]);
        chunks.push(if mine == theirs {
            Chunk::Same(mine)
        } else if i0 == i {
            Chunk::Same(theirs)
        } else if j0 == j {
            Chunk::Same(mine)
        } else {
            Chunk::Conflict(mine, theirs)
        });
        at = end;
    }
    chunks.push(Chunk::Same(base[at..].concat()));
    chunks
}

/// Without a base lines only one side has are added; lines both changed conflict.
fn compare_lines(local: &[&str], source: &[&str]) -> Vec<Chunk> {
    capture_diff_slices(Algorithm::Myers, local, source)
        .into_iter()
        .map(|op| {
            let (tag, old, new) = op.as_tag_tuple();
            let (mine, theirs) = (local[old].concat(), source[new].concat());
            match tag {
                similar::DiffTag::Equal => Chunk::Same(mine),
                similar::DiffTag::Insert => Chunk::Same(theirs),
                similar::DiffTag::Delete => Chunk::Same(mine),
                similar::DiffTag::Replace => Chunk::Conflict(mine, theirs),
            }
        })
        .collect()
}

/// Merges `local` and `source` (of `kind`) given their `base`, if any.
pub fn merge(kind: Kind, base: Option<&str>, local: &str, source: &str) -> Result<Merged, String> {
    if kind == Kind::Hints {
        let (l, s) = (lines(local), lines(source));
        let chunks = match base {
            Some(base) => merge_lines(&lines(base), &l, &s),
            None => compare_lines(&l, &s),
        };
        let (mut left, mut right, mut conflicts) = (String::new(), String::new(), 0);
        for chunk in chunks {
            match chunk {
                Chunk::Same(text) => {
                    left.push_str(&text);
                    right.push_str(&text);
                }
                Chunk::Conflict(mine, theirs) => {
                    left.push_str(&mine);
                    right.push_str(&theirs);
                    conflicts += 1;
                }
            }
        }
        return Ok(Merged {
            left,
            right,
            conflicts,
        });
    }
    let local = parse(kind, local).map_err(|e| format!("the local file: {e}"))?;
    let source = parse(kind, source).map_err(|e| format!("the shared file: {e}"))?;
    let base = base.and_then(|base| parse(kind, base).ok());
    Ok(merge_documents(kind, base.as_ref(), &local, &source))
}

/// What differs between the three versions of a file.
pub fn state(kind: Kind, base: Option<&str>, local: &str, source: &str) -> Result<State, String> {
    let merged = merge(kind, base, local, source)?;
    let (stable_local, stable_source) = (stable(kind, local)?, stable(kind, source)?);
    if stable_local == stable_source {
        return Ok(State::Same);
    }
    let Some(base) = base.and_then(|base| stable(kind, base).ok()) else {
        // Without a base: the merge either only adds to one side or conflicts.
        return Ok(if merged.conflicts > 0 {
            State::Conflict
        } else if merged.left == stable_local {
            State::Local
        } else if merged.left == stable_source {
            State::Source
        } else {
            State::Both
        });
    };
    Ok(if base == stable_local {
        State::Source
    } else if base == stable_source {
        State::Local
    } else if merged.conflicts > 0 {
        State::Conflict
    } else {
        State::Both
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dictionary(sets: Value) -> String {
        serde_json::to_string(&json!({"sets": sets})).unwrap()
    }

    #[test]
    fn records_of_a_dictionary_merge_by_variable() {
        let base = dictionary(json!({"dev": {"HOST": "a", "PORT": "1"}}));
        let local = dictionary(json!({"dev": {"HOST": "b", "PORT": "1"}}));
        let source = dictionary(json!({"dev": {"HOST": "a", "PORT": "2"}, "qa": {"X": "1"}}));
        assert_eq!(
            state(Kind::Dictionary, Some(&base), &local, &source),
            Ok(State::Both)
        );
        let merged = merge(Kind::Dictionary, Some(&base), &local, &source).unwrap();
        assert_eq!(merged.conflicts, 0);
        assert_eq!(merged.left, merged.right);
        let value: Value = serde_json::from_str(&merged.left).unwrap();
        assert_eq!(
            value["sets"],
            json!({"dev": {"HOST": "b", "PORT": "2"}, "qa": {"X": "1"}})
        );
    }

    #[test]
    fn one_side_changing_is_not_a_conflict() {
        let base = dictionary(json!({"dev": {"HOST": "a"}}));
        let changed = dictionary(json!({"dev": {"HOST": "b"}}));
        assert_eq!(
            state(Kind::Dictionary, Some(&base), &changed, &base),
            Ok(State::Local)
        );
        assert_eq!(
            state(Kind::Dictionary, Some(&base), &base, &changed),
            Ok(State::Source)
        );
        assert_eq!(
            state(Kind::Dictionary, Some(&base), &changed, &changed),
            Ok(State::Same)
        );
    }

    #[test]
    fn the_same_record_changed_on_both_sides_conflicts_and_shows_both_versions() {
        let base = dictionary(json!({"dev": {"HOST": "a", "PORT": "1"}}));
        let local = dictionary(json!({"dev": {"HOST": "b", "PORT": "2"}}));
        let source = dictionary(json!({"dev": {"HOST": "c", "PORT": "1"}}));
        assert_eq!(
            state(Kind::Dictionary, Some(&base), &local, &source),
            Ok(State::Conflict)
        );
        let merged = merge(Kind::Dictionary, Some(&base), &local, &source).unwrap();
        assert_eq!(merged.conflicts, 1);
        let left: Value = serde_json::from_str(&merged.left).unwrap();
        let right: Value = serde_json::from_str(&merged.right).unwrap();
        // The record both changed differs; the one only the local side changed is merged in.
        assert_eq!(left["sets"]["dev"], json!({"HOST": "b", "PORT": "2"}));
        assert_eq!(right["sets"]["dev"], json!({"HOST": "c", "PORT": "2"}));
    }

    #[test]
    fn deleting_a_record_the_other_side_changed_conflicts() {
        let base = dictionary(json!({"dev": {"HOST": "a", "PORT": "1"}}));
        let local = dictionary(json!({"dev": {"PORT": "1"}}));
        let source = dictionary(json!({"dev": {"HOST": "b", "PORT": "1"}}));
        assert_eq!(
            state(Kind::Dictionary, Some(&base), &local, &source),
            Ok(State::Conflict)
        );
    }

    #[test]
    fn without_a_base_records_one_side_lacks_are_added_and_different_ones_conflict() {
        let local = dictionary(json!({"dev": {"HOST": "a"}, "mine": {"X": "1"}}));
        let source = dictionary(json!({"dev": {"HOST": "a", "PORT": "1"}}));
        assert_eq!(
            state(Kind::Dictionary, None, &local, &source),
            Ok(State::Both)
        );
        let merged = merge(Kind::Dictionary, None, &local, &source).unwrap();
        let value: Value = serde_json::from_str(&merged.left).unwrap();
        assert_eq!(
            value["sets"],
            json!({"dev": {"HOST": "a", "PORT": "1"}, "mine": {"X": "1"}})
        );
        let only_added = dictionary(json!({"dev": {"HOST": "a", "PORT": "1"}, "mine": {}}));
        assert_eq!(
            state(Kind::Dictionary, None, &only_added, &source),
            Ok(State::Local)
        );
        let other = dictionary(json!({"dev": {"HOST": "b"}}));
        assert_eq!(
            state(Kind::Dictionary, None, &local, &other),
            Ok(State::Conflict)
        );
        assert_eq!(
            state(Kind::Dictionary, None, &local, &local),
            Ok(State::Same)
        );
    }

    #[test]
    fn a_section_both_changed_merges_by_template() {
        let library =
            |check: &str| serde_json::to_string(&json!({"rest": {"check": check}})).unwrap();
        let base = library("@a(x) A\nbody a\n\n@b B\nbody b");
        let local = library("@a(x) A\nbody a2\n\n@b B\nbody b\n@c C\nnew c");
        let source = library("@a(x) A\nbody a\n\n@b B\nbody b2\n@d D\nnew d");
        let merged = merge(Kind::Templates, Some(&base), &local, &source).unwrap();
        assert_eq!(merged.conflicts, 0);
        let value: Value = serde_json::from_str(&merged.left).unwrap();
        assert_eq!(
            value["rest"]["check"],
            "@a(x) A\nbody a2\n\n@b B\nbody b2\n@c C\nnew c\n@d D\nnew d"
        );
        // Without a base, templates only one side has are added too.
        let merged = merge(
            Kind::Templates,
            None,
            &local,
            &library("@a(x) A\nbody a2\n\n@e E\ne"),
        )
        .unwrap();
        assert_eq!(merged.conflicts, 0);
        let value: Value = serde_json::from_str(&merged.left).unwrap();
        assert_eq!(
            value["rest"]["check"],
            "@a(x) A\nbody a2\n\n@b B\nbody b\n@c C\nnew c\n@e E\ne"
        );
        let clash = library("@a(x) A\nbody a3\n\n@b B\nbody b");
        let merged = merge(Kind::Templates, Some(&base), &local, &clash).unwrap();
        assert_eq!(merged.conflicts, 1);
        let right: Value = serde_json::from_str(&merged.right).unwrap();
        assert_eq!(
            right["rest"]["check"],
            "@a(x) A\nbody a3\n\n@b B\nbody b\n@c C\nnew c"
        );
    }

    #[test]
    fn set_order_merges_without_a_conflict() {
        let with = |order: Value, sets: Value| {
            serde_json::to_string(&json!({"order": order, "sets": sets})).unwrap()
        };
        let base = with(json!(["a"]), json!({"a": {}}));
        let local = with(json!(["a", "b"]), json!({"a": {}, "b": {"X": "1"}}));
        let source = with(json!(["a", "c"]), json!({"a": {}, "c": {"Y": "1"}}));
        let merged = merge(Kind::Dictionary, Some(&base), &local, &source).unwrap();
        assert_eq!(merged.conflicts, 0);
        let value: Value = serde_json::from_str(&merged.left).unwrap();
        assert_eq!(value["order"], json!(["a", "b", "c"]));
    }

    #[test]
    fn templates_merge_by_section() {
        let library = |check: &str, send: &str| {
            serde_json::to_string(&json!({"rest": {"check": check, "send": send}})).unwrap()
        };
        let base = library("@a\nx\n", "@b\ny\n");
        let local = library("@a\nx2\n", "@b\ny\n");
        let source = library("@a\nx\n", "@b\ny2\n");
        let merged = merge(Kind::Templates, Some(&base), &local, &source).unwrap();
        assert_eq!(merged.conflicts, 0);
        let value: Value = serde_json::from_str(&merged.left).unwrap();
        assert_eq!(
            value["rest"],
            json!({"check": "@a\nx2\n", "send": "@b\ny2\n"})
        );
        let clash = library("@a\nx3\n", "@b\ny\n");
        let merged = merge(Kind::Templates, Some(&base), &local, &clash).unwrap();
        assert_eq!(merged.conflicts, 1);
    }

    #[test]
    fn functions_merge_by_service() {
        let library = |global: &str, alpha: &str| {
            serde_json::to_string(&json!({"*": global, "alpha": alpha})).unwrap()
        };
        let base = library("def a: 1;", "def b: 2;");
        let local = library("def a: 10;", "def b: 2;");
        let source = library("def a: 1;", "def b: 20;");
        let merged = merge(Kind::Functions, Some(&base), &local, &source).unwrap();
        assert_eq!(merged.conflicts, 0);
        let value: Value = serde_json::from_str(&merged.left).unwrap();
        assert_eq!(value, json!({"*": "def a: 10;", "alpha": "def b: 20;"}));
        let clash = library("def a: 30;", "def b: 2;");
        let merged = merge(Kind::Functions, Some(&base), &local, &clash).unwrap();
        assert_eq!(merged.conflicts, 1);
    }

    #[test]
    fn hints_merge_by_line() {
        let base = "one\ntwo\nthree\nfour\n";
        let local = "ONE\ntwo\nthree\nfour\n";
        let source = "one\ntwo\nthree\nFOUR\n";
        let merged = merge(Kind::Hints, Some(base), local, source).unwrap();
        assert_eq!(merged.conflicts, 0);
        assert_eq!(merged.left, "ONE\ntwo\nthree\nFOUR\n");
        assert_eq!(
            state(Kind::Hints, Some(base), local, source),
            Ok(State::Both)
        );
        let clash = "one\nTWO!\nthree\nfour\n";
        let both = "one\nTWO\nthree\nfour\n";
        let merged = merge(Kind::Hints, Some(base), both, clash).unwrap();
        assert_eq!(merged.conflicts, 1);
        assert_eq!(merged.left, both);
        assert_eq!(merged.right, clash);
        assert_eq!(
            state(Kind::Hints, Some(base), both, clash),
            Ok(State::Conflict)
        );
    }

    #[test]
    fn hints_without_a_base_conflict_where_they_differ() {
        let merged = merge(Kind::Hints, None, "a\nb\nc\n", "a\nx\nc\n").unwrap();
        assert_eq!(merged.conflicts, 1);
        assert_eq!(merged.left, "a\nb\nc\n");
        assert_eq!(merged.right, "a\nx\nc\n");
        let merged = merge(Kind::Hints, None, "a\nb\n", "a\nb\nc\n").unwrap();
        assert_eq!((merged.conflicts, merged.left.as_str()), (0, "a\nb\nc\n"));
    }
}
