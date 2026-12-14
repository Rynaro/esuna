//! Lossless number handling for hook settings and backup comparisons.

use crate::records::{json_elements, json_members, validate_json};
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::BTreeMap;

type Object<'a> = BTreeMap<String, Json<'a>>;

const RESERVED_KEY: &str = "$serde_json::private::RawValue";
const RESERVED_KEY_ERROR: &str = "unsupported JSON object key reserved by the settings parser";

#[derive(Serialize, PartialEq)]
#[serde(untagged)]
pub(super) enum Json<'a> {
    Object(Object<'a>),
    Array(Vec<Json<'a>>),
    String(String),
    Number(Number<'a>),
    Bool(bool),
    Null,
}

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct Number<'a>(&'a RawValue);

impl PartialEq for Number<'_> {
    fn eq(&self, other: &Self) -> bool {
        // A changed token is evidence of a later edit. Compare it without
        // rounding, so a backup cannot replace a distinct value.
        self.0.get() == other.0.get()
    }
}

impl<'a> Json<'a> {
    pub(super) fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes).map_err(|err| err.to_string())?;
        let raw = validate_json(text).map_err(|err| {
            if err.starts_with("unsupported nesting of RawValue") {
                RESERVED_KEY_ERROR.to_owned()
            } else {
                err
            }
        })?;
        Self::from_raw(raw)
    }

    fn from_raw(raw: &'a RawValue) -> Result<Self, String> {
        Ok(match raw.get().as_bytes()[0] {
            b'{' => {
                let members = json_members(raw)?;
                // The RawValue reader can reject this key when it appears
                // first. Reject it in any position before reordering keys.
                if members.contains_key(RESERVED_KEY) {
                    return Err(RESERVED_KEY_ERROR.to_owned());
                }
                Self::Object(
                    members
                        .into_iter()
                        .map(|(key, value)| Ok((key, Self::from_raw(value)?)))
                        .collect::<Result<_, String>>()?,
                )
            }
            b'[' => Self::Array(
                json_elements(raw)?
                    .into_iter()
                    .map(Self::from_raw)
                    .collect::<Result<_, _>>()?,
            ),
            b'"' => Self::String(serde_json::from_str(raw.get()).map_err(|err| err.to_string())?),
            b't' => Self::Bool(true),
            b'f' => Self::Bool(false),
            b'n' => Self::Null,
            _ => Self::Number(Number(raw)),
        })
    }

    pub(super) fn object<const N: usize>(entries: [(&str, Self); N]) -> Self {
        Self::Object(entries.map(|(key, value)| (key.to_owned(), value)).into())
    }

    pub(super) fn one() -> Self {
        Self::Number(Number(
            serde_json::from_str("1").expect("valid JSON number"),
        ))
    }

    pub(super) fn is_one(&self) -> bool {
        matches!(self, Self::Number(number) if number.0.get() == "1")
    }

    pub(super) fn get(&self, key: &str) -> Option<&Self> {
        self.as_object()?.get(key)
    }

    pub(super) fn get_mut(&mut self, key: &str) -> Option<&mut Self> {
        self.as_object_mut()?.get_mut(key)
    }

    pub(super) fn as_object(&self) -> Option<&Object<'a>> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    pub(super) fn as_object_mut(&mut self) -> Option<&mut Object<'a>> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    pub(super) fn as_array(&self) -> Option<&Vec<Self>> {
        match self {
            Self::Array(array) => Some(array),
            _ => None,
        }
    }

    pub(super) fn as_array_mut(&mut self) -> Option<&mut Vec<Self>> {
        match self {
            Self::Array(array) => Some(array),
            _ => None,
        }
    }

    pub(super) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(string) => Some(string),
            _ => None,
        }
    }
}
