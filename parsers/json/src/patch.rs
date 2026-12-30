use std::{borrow::Cow, fmt};

use crate::owned::member_index;
use crate::value::{array_index, pointer_tokens};
use crate::{OwnedValue, PointerError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchErrorKind {
    ExpectedArray,
    InvalidOperation,
    InvalidPointer,
    AmbiguousKey,
    TargetNotFound,
    InvalidMove,
    TestFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatchError {
    /// Zero-based operation index, absent if the patch is not an array.
    pub operation: Option<usize>,
    pub kind: PatchErrorKind,
}

impl fmt::Display for PatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(index) = self.operation {
            write!(formatter, "JSON Patch operation {index}: ")?;
        }
        formatter.write_str(match self.kind {
            PatchErrorKind::ExpectedArray => "expected a JSON Patch array",
            PatchErrorKind::InvalidOperation => {
                "unknown operation or missing or invalid operation member"
            }
            PatchErrorKind::InvalidPointer => "invalid JSON Pointer syntax",
            PatchErrorKind::AmbiguousKey => "duplicate object key makes the operation ambiguous",
            PatchErrorKind::TargetNotFound => "path does not identify a valid target",
            PatchErrorKind::InvalidMove => "cannot move a value into its own descendant",
            PatchErrorKind::TestFailed => "the JSON values differ",
        })
    }
}

impl std::error::Error for PatchError {}

impl From<PointerError> for PatchErrorKind {
    fn from(error: PointerError) -> Self {
        match error {
            PointerError::InvalidSyntax => Self::InvalidPointer,
            PointerError::AmbiguousKey => Self::AmbiguousKey,
        }
    }
}

/// Applies an RFC 6902 JSON Patch transactionally. Removing the root produces
/// JSON null. A failing operation leaves the original target intact.
pub fn apply_patch(target: &mut OwnedValue, patch: &OwnedValue) -> Result<(), PatchError> {
    let OwnedValue::Array(operations) = patch else {
        return Err(PatchError {
            operation: None,
            kind: PatchErrorKind::ExpectedArray,
        });
    };
    let mut undo = Vec::new();
    for (index, operation) in operations.iter().enumerate() {
        match apply(target, operation) {
            Ok(Some(entry)) if index + 1 < operations.len() => undo.push(entry),
            Ok(_) => {}
            Err(kind) => {
                for entry in undo.into_iter().rev() {
                    entry.restore(target);
                }
                return Err(PatchError {
                    operation: Some(index),
                    kind,
                });
            }
        }
    }
    Ok(())
}

type Path<'a> = Vec<Cow<'a, str>>;
type ResultKind<T> = Result<T, PatchErrorKind>;

fn apply(target: &mut OwnedValue, operation: &OwnedValue) -> ResultKind<Option<Undo>> {
    let OwnedValue::Object(fields) = operation else {
        return Err(PatchErrorKind::InvalidOperation);
    };
    let kind = string_member(fields, "op")?;
    let path = path_member(fields, "path")?;
    match kind {
        "add" => {
            let value = member(fields, "value")?;
            let placement = Placement::for_add(target, &path)?;
            Ok(Some(Undo::Added(placement.put(target, value.clone()))))
        }
        "remove" => {
            let (place, _) = indexed_path(target, &path)?;
            let (removal, value) = Removal::take(target, place);
            Ok(Some(Undo::Removed(removal, value)))
        }
        "replace" => {
            let value = member(fields, "value")?;
            let (place, _) = indexed_path(target, &path)?;
            Ok(Some(Undo::Added(
                Placement::Replace(place).put(target, value.clone()),
            )))
        }
        "move" => {
            let from = path_member(fields, "from")?;
            if path == from {
                return target
                    .at(&from)?
                    .map(|_| None)
                    .ok_or(PatchErrorKind::TargetNotFound);
            }
            if path.starts_with(&from) {
                return Err(PatchErrorKind::InvalidMove);
            }
            let (source, _) = indexed_path(target, &from)?;
            let (removal, value) = Removal::take(target, source);
            match Placement::for_add(target, &path) {
                Ok(placement) => Ok(Some(Undo::Moved(removal, placement.put(target, value)))),
                Err(error) => {
                    removal.restore(target, value);
                    Err(error)
                }
            }
        }
        "copy" => {
            let from = path_member(fields, "from")?;
            let value = target.at(&from)?.ok_or(PatchErrorKind::TargetNotFound)?;
            let placement = Placement::for_add(target, &path)?;
            Ok(Some(Undo::Added(placement.put(target, value.clone()))))
        }
        "test" => {
            let expected = member(fields, "value")?;
            let actual = target.at(&path)?.ok_or(PatchErrorKind::TargetNotFound)?;
            if json_equal(actual, expected)? {
                Ok(None)
            } else {
                Err(PatchErrorKind::TestFailed)
            }
        }
        _ => Err(PatchErrorKind::InvalidOperation),
    }
}

fn member<'a>(members: &'a [(String, OwnedValue)], key: &str) -> ResultKind<&'a OwnedValue> {
    let index = member_index(members, key)?.ok_or(PatchErrorKind::InvalidOperation)?;
    Ok(&members[index].1)
}

fn string_member<'a>(members: &'a [(String, OwnedValue)], key: &str) -> ResultKind<&'a str> {
    match member(members, key)? {
        OwnedValue::String(text) => Ok(text),
        _ => Err(PatchErrorKind::InvalidOperation),
    }
}

fn path_member<'a>(members: &'a [(String, OwnedValue)], key: &str) -> ResultKind<Path<'a>> {
    Ok(pointer_tokens(string_member(members, key)?)?.collect())
}

// Positions refer to the topology at the time of each edit. Reversing edits
// in order restores that topology, including object order and array shifts.
enum Undo {
    Added(Addition),
    Removed(Removal, OwnedValue),
    Moved(Removal, Addition),
}

impl Undo {
    fn restore(self, target: &mut OwnedValue) {
        match self {
            Self::Added(addition) => {
                addition.take_back(target);
            }
            Self::Removed(removal, value) => removal.restore(target, value),
            Self::Moved(removal, addition) => {
                let value = addition.take_back(target);
                removal.restore(target, value);
            }
        }
    }
}

fn indexed_path<'a>(
    mut value: &'a OwnedValue,
    path: &[Cow<'_, str>],
) -> ResultKind<(Vec<usize>, &'a OwnedValue)> {
    let mut indices = Vec::with_capacity(path.len());
    for token in path {
        let (index, child) = match value {
            OwnedValue::Array(items) => {
                let index = array_index(token)
                    .filter(|&index| index < items.len())
                    .ok_or(PatchErrorKind::TargetNotFound)?;
                (index, &items[index])
            }
            OwnedValue::Object(members) => {
                let index = member_index(members, token)?.ok_or(PatchErrorKind::TargetNotFound)?;
                (index, &members[index].1)
            }
            _ => return Err(PatchErrorKind::TargetNotFound),
        };
        indices.push(index);
        value = child;
    }
    Ok((indices, value))
}

fn at_indices<'a>(mut value: &'a mut OwnedValue, indices: &[usize]) -> &'a mut OwnedValue {
    for &index in indices {
        value = match value {
            OwnedValue::Array(items) => &mut items[index],
            OwnedValue::Object(members) => &mut members[index].1,
            _ => unreachable!("resolved container"),
        };
    }
    value
}

enum Placement {
    Replace(Vec<usize>),
    InsertArray(Vec<usize>, usize),
    InsertMember(Vec<usize>, String),
}

impl Placement {
    fn for_add(target: &OwnedValue, path: &[Cow<'_, str>]) -> ResultKind<Self> {
        let Some((key, parent_path)) = path.split_last() else {
            return Ok(Self::Replace(Vec::new()));
        };
        let (mut indices, parent) = indexed_path(target, parent_path)?;
        match parent {
            OwnedValue::Array(items) => {
                let index = if key == "-" {
                    items.len()
                } else {
                    array_index(key)
                        .filter(|&index| index <= items.len())
                        .ok_or(PatchErrorKind::TargetNotFound)?
                };
                Ok(Self::InsertArray(indices, index))
            }
            OwnedValue::Object(members) => {
                if let Some(index) = member_index(members, key)? {
                    indices.push(index);
                    Ok(Self::Replace(indices))
                } else {
                    Ok(Self::InsertMember(indices, key.to_string()))
                }
            }
            _ => Err(PatchErrorKind::TargetNotFound),
        }
    }

    fn put(self, target: &mut OwnedValue, value: OwnedValue) -> Addition {
        match self {
            Self::Replace(place) => {
                let old = std::mem::replace(at_indices(target, &place), value);
                Addition::Replaced(place, old)
            }
            Self::InsertArray(mut parent, index) => {
                let OwnedValue::Array(items) = at_indices(target, &parent) else {
                    unreachable!("resolved array")
                };
                items.insert(index, value);
                parent.push(index);
                Addition::Inserted(parent)
            }
            Self::InsertMember(mut parent, key) => {
                let OwnedValue::Object(members) = at_indices(target, &parent) else {
                    unreachable!("resolved object")
                };
                parent.push(members.len());
                members.push((key, value));
                Addition::Inserted(parent)
            }
        }
    }
}

enum Addition {
    Inserted(Vec<usize>),
    Replaced(Vec<usize>, OwnedValue),
}

impl Addition {
    fn take_back(self, target: &mut OwnedValue) -> OwnedValue {
        match self {
            Self::Inserted(place) => Removal::take(target, place).1,
            Self::Replaced(place, old) => std::mem::replace(at_indices(target, &place), old),
        }
    }
}

struct Removal {
    place: Vec<usize>,
    key: Option<String>,
}

impl Removal {
    fn take(target: &mut OwnedValue, place: Vec<usize>) -> (Self, OwnedValue) {
        let (key, value) = match place.split_last() {
            None => (None, std::mem::replace(target, OwnedValue::Null)),
            Some((&index, parent)) => match at_indices(target, parent) {
                OwnedValue::Array(items) => (None, items.remove(index)),
                OwnedValue::Object(members) => {
                    let (key, value) = members.remove(index);
                    (Some(key), value)
                }
                _ => unreachable!("resolved parent"),
            },
        };
        (Self { place, key }, value)
    }

    fn restore(self, target: &mut OwnedValue, value: OwnedValue) {
        match self.place.split_last() {
            None => *target = value,
            Some((&index, parent)) => match at_indices(target, parent) {
                OwnedValue::Array(items) => items.insert(index, value),
                OwnedValue::Object(members) => members.insert(index, (self.key.unwrap(), value)),
                _ => unreachable!("restored parent"),
            },
        }
    }
}

fn json_equal(left: &OwnedValue, right: &OwnedValue) -> ResultKind<bool> {
    let mut pending = vec![(left, right)];
    while let Some((left, right)) = pending.pop() {
        match (left, right) {
            (OwnedValue::Null, OwnedValue::Null) => {}
            (OwnedValue::Bool(a), OwnedValue::Bool(b)) if a == b => {}
            (OwnedValue::String(a), OwnedValue::String(b)) if a == b => {}
            (OwnedValue::Number(a), OwnedValue::Number(b))
                if numbers_equal(a.as_str(), b.as_str()) => {}
            (OwnedValue::Array(a), OwnedValue::Array(b)) if a.len() == b.len() => {
                pending.extend(a.iter().zip(b));
            }
            (OwnedValue::Object(a), OwnedValue::Object(b)) if a.len() == b.len() => {
                let left = sort_members(a)?;
                let right = sort_members(b)?;
                for ((key, value), (other_key, other_value)) in left.into_iter().zip(right) {
                    if key != other_key {
                        return Ok(false);
                    }
                    pending.push((value, other_value));
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

fn sort_members(members: &[(String, OwnedValue)]) -> ResultKind<Vec<&(String, OwnedValue)>> {
    let mut sorted: Vec<_> = members.iter().collect();
    sorted.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    if sorted.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(PatchErrorKind::AmbiguousKey);
    }
    Ok(sorted)
}

struct Decimal<'a> {
    negative: bool,
    significant: &'a str,
    exponent: &'a str,
    adjustment: i128,
}

impl<'a> Decimal<'a> {
    // A zero has no significant digits. Otherwise retain the exact digit
    // sequence with leading and trailing zeros removed and adjust its scale.
    fn from_lexeme(raw: &'a str) -> Option<Self> {
        let (mantissa, exponent) = raw.split_once(['e', 'E']).unwrap_or((raw, "0"));
        let negative = mantissa.starts_with('-');
        let magnitude = mantissa.strip_prefix('-').unwrap_or(mantissa);
        let first = magnitude.find(|c: char| matches!(c, '1'..='9'))?;
        let end = magnitude.rfind(|c: char| matches!(c, '1'..='9')).unwrap() + 1;
        let fraction = magnitude
            .split_once('.')
            .map_or(0, |(_, digits)| digits.len());
        let trailing = magnitude[end..]
            .bytes()
            .filter(|&byte| byte == b'0')
            .count();
        Some(Self {
            negative,
            significant: &magnitude[first..end],
            exponent,
            adjustment: trailing as i128 - fraction as i128,
        })
    }
}

fn numbers_equal(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (Decimal::from_lexeme(left), Decimal::from_lexeme(right)) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.negative == b.negative
                && a.significant
                    .bytes()
                    .filter(|&byte| byte != b'.')
                    .eq(b.significant.bytes().filter(|&byte| byte != b'.'))
                && exponents_equal(a.exponent, b.exponent, a.adjustment - b.adjustment)
        }
        _ => false,
    }
}

fn exponents_equal(left: &str, right: &str, mut carry: i128) -> bool {
    let a_sign = if left.starts_with('-') { -1 } else { 1 };
    let b_sign = if right.starts_with('-') { -1 } else { 1 };
    let mut a = left.trim_start_matches(['-', '+']).bytes().rev();
    let mut b = right.trim_start_matches(['-', '+']).bytes().rev();
    // Check the zero difference one decimal place at a time. Even an exponent
    // longer than a machine integer only needs a bounded carry.
    loop {
        let (left, right) = (a.next(), b.next());
        if left.is_none() && right.is_none() {
            return carry == 0;
        }
        carry += a_sign * i128::from(left.unwrap_or(b'0') - b'0')
            - b_sign * i128::from(right.unwrap_or(b'0') - b'0');
        if carry % 10 != 0 {
            return false;
        }
        carry /= 10;
    }
}
