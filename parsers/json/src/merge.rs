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
    if !matches!(patch, OwnedValue::Object(_)) {
        *target = patch.clone();
        return Ok(());
    }
    let mut working = match target {
        OwnedValue::Object(_) => target.clone(),
        _ => OwnedValue::Null,
    };
    merge(&mut working, patch)?;
    *target = working;
    Ok(())
}

fn merge(target: &mut OwnedValue, patch: &OwnedValue) -> Result<(), MergePatchError> {
    let OwnedValue::Object(changes) = patch else {
        *target = patch.clone();
        return Ok(());
    };
    if !matches!(target, OwnedValue::Object(_)) {
        *target = OwnedValue::Object(Vec::new());
    }
    let OwnedValue::Object(members) = target else {
        unreachable!("ensured object")
    };

    let mut keys = HashSet::with_capacity(changes.len());
    for (key, value) in changes {
        let ambiguous = || MergePatchError { key: key.clone() };
        if !keys.insert(key) {
            return Err(ambiguous());
        }
        let existing = member_index(members, key).map_err(|_| ambiguous())?;
        match (existing, value) {
            (Some(index), OwnedValue::Null) => {
                members.remove(index);
            }
            (None, OwnedValue::Null) => {}
            (Some(index), value) => merge(&mut members[index].1, value)?,
            (None, value) => {
                let mut entry = OwnedValue::Null;
                merge(&mut entry, value)?;
                members.push((key.clone(), entry));
            }
        }
    }
    Ok(())
}
