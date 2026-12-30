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
    if operations.is_empty() {
        return Ok(());
    }
    if let [operation] = operations.as_slice() {
        let err = |kind| PatchError {
            operation: Some(0),
            kind,
        };
        let (fields, kind) = operation_parts(operation).map_err(err)?;
        // Unlike move, the other operations resolve every fallible path
        // before mutating, so one such operation never needs a snapshot.
        if kind != "move" {
            return apply(target, fields, kind).map_err(err);
        }
    }
    let mut working = target.clone();
    for (index, operation) in operations.iter().enumerate() {
        let err = |kind| PatchError {
            operation: Some(index),
            kind,
        };
        let (fields, kind) = operation_parts(operation).map_err(err)?;
        apply(&mut working, fields, kind).map_err(err)?;
    }
    *target = working;
    Ok(())
}

type Path<'a> = Vec<Cow<'a, str>>;
type ResultKind<T> = Result<T, PatchErrorKind>;

fn operation_parts(operation: &OwnedValue) -> ResultKind<(&[(String, OwnedValue)], &str)> {
    let OwnedValue::Object(fields) = operation else {
        return Err(PatchErrorKind::InvalidOperation);
    };
    Ok((fields, string_member(fields, "op")?))
}

fn apply(target: &mut OwnedValue, fields: &[(String, OwnedValue)], kind: &str) -> ResultKind<()> {
    let path = path_member(fields, "path")?;
    match kind {
        "add" => add(target, &path, member(fields, "value")?.clone()),
        "remove" => remove(target, &path).map(|_| ()),
        "replace" => {
            let value = member(fields, "value")?;
            *target
                .at_mut(&path)?
                .ok_or(PatchErrorKind::TargetNotFound)? = value.clone();
            Ok(())
        }
        "move" => {
            let from = path_member(fields, "from")?;
            if path == from {
                return target
                    .at(&from)?
                    .map(|_| ())
                    .ok_or(PatchErrorKind::TargetNotFound);
            }
            if path.starts_with(&from) {
                return Err(PatchErrorKind::InvalidMove);
            }
            let value = remove(target, &from)?;
            add(target, &path, value)
        }
        "copy" => {
            let from = path_member(fields, "from")?;
            let value = target
                .at(&from)?
                .ok_or(PatchErrorKind::TargetNotFound)?
                .clone();
            add(target, &path, value)
        }
        "test" => {
            let expected = member(fields, "value")?;
            let actual = target.at(&path)?.ok_or(PatchErrorKind::TargetNotFound)?;
            if json_equal(actual, expected)? {
                Ok(())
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

fn add(target: &mut OwnedValue, path: &[Cow<'_, str>], value: OwnedValue) -> ResultKind<()> {
    let Some((key, parent_path)) = path.split_last() else {
        *target = value;
        return Ok(());
    };
    let parent = target
        .at_mut(parent_path)?
        .ok_or(PatchErrorKind::TargetNotFound)?;
    match parent {
        OwnedValue::Array(items) => {
            let index = if key == "-" {
                items.len()
            } else {
                array_index(key)
                    .filter(|&index| index <= items.len())
                    .ok_or(PatchErrorKind::TargetNotFound)?
            };
            items.insert(index, value);
        }
        OwnedValue::Object(members) => {
            if let Some(index) = member_index(members, key)? {
                members[index].1 = value;
            } else {
                members.push((key.to_string(), value));
            }
        }
        _ => return Err(PatchErrorKind::TargetNotFound),
    }
    Ok(())
}

fn remove(target: &mut OwnedValue, path: &[Cow<'_, str>]) -> ResultKind<OwnedValue> {
    let Some((key, parent_path)) = path.split_last() else {
        return Ok(std::mem::replace(target, OwnedValue::Null));
    };
    let parent = target
        .at_mut(parent_path)?
        .ok_or(PatchErrorKind::TargetNotFound)?;
    match parent {
        OwnedValue::Array(items) => {
            let index = array_index(key)
                .filter(|&index| index < items.len())
                .ok_or(PatchErrorKind::TargetNotFound)?;
            Ok(items.remove(index))
        }
        OwnedValue::Object(members) => {
            let index = member_index(members, key)?.ok_or(PatchErrorKind::TargetNotFound)?;
            Ok(members.remove(index).1)
        }
        _ => Err(PatchErrorKind::TargetNotFound),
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
