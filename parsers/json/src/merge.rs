use std::{collections::HashSet, fmt};

use crate::owned::member_index;
use crate::OwnedValue;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergePatchError {
    /// The decoded key that appeared more than once in an object being merged.
    pub key: String,
}

impl fmt::Display for MergePatchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ambiguous JSON Merge Patch key {:?}", self.key)
    }
}

impl std::error::Error for MergePatchError {}

/// Applies an RFC 7396 JSON Merge Patch. A duplicate key in a patch object,
/// or a duplicate target key being edited, leaves the target intact.
pub fn apply_merge_patch(
    target: &mut OwnedValue,
    patch: &OwnedValue,
) -> Result<(), MergePatchError> {
    check_keys(Some(target), patch)?;
    merge(target, patch);
    Ok(())
}

fn check_keys(target: Option<&OwnedValue>, patch: &OwnedValue) -> Result<(), MergePatchError> {
    let OwnedValue::Object(changes) = patch else {
        return Ok(());
    };
    let members = match target {
        Some(OwnedValue::Object(members)) => members.as_slice(),
        _ => &[],
    };
    let mut keys = HashSet::new();
    for (key, value) in changes {
        let ambiguous = || MergePatchError { key: key.clone() };
        if changes.len() > 1 && !keys.insert(key) {
            return Err(ambiguous());
        }
        let existing = member_index(members, key).map_err(|_| ambiguous())?;
        check_keys(existing.map(|index| &members[index].1), value)?;
    }
    Ok(())
}

fn merge(target: &mut OwnedValue, patch: &OwnedValue) {
    let OwnedValue::Object(changes) = patch else {
        *target = patch.clone();
        return;
    };
    if !matches!(target, OwnedValue::Object(_)) {
        *target = OwnedValue::Object(Vec::new());
    }
    let OwnedValue::Object(members) = target else {
        unreachable!("ensured object")
    };

    // Each object in the patch has unique keys and the touched target keys
    // were checked above. Edits to one key cannot affect another key's match.
    for (key, value) in changes {
        let existing = members.iter().position(|(name, _)| name == key);
        match (existing, value) {
            (Some(index), OwnedValue::Null) => {
                members.remove(index);
            }
            (None, OwnedValue::Null) => {}
            (Some(index), value) => merge(&mut members[index].1, value),
            (None, value) => {
                let mut entry = OwnedValue::Null;
                merge(&mut entry, value);
                members.push((key.clone(), entry));
            }
        }
    }
}
