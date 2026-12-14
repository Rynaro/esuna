use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};

const MAX_DEPTH: usize = 128;

pub(super) struct Pointer<'a> {
    name: &'a str,
    tokens: Vec<String>,
}

impl<'a> Pointer<'a> {
    pub(super) fn name(&self) -> &'a str {
        self.name
    }

    pub(super) fn parse(name: &'a str) -> Result<Self, String> {
        let mut tokens = Vec::new();
        if !name.is_empty() {
            let path = name
                .strip_prefix('/')
                .ok_or("JSON pointer must begin with /")?;
            for part in path.split('/') {
                let mut chars = part.chars();
                let mut token = String::with_capacity(part.len());
                while let Some(ch) = chars.next() {
                    token.push(if ch == '~' {
                        match chars.next() {
                            Some('0') => '~',
                            Some('1') => '/',
                            _ => return Err("JSON pointer escape must be ~0 or ~1".into()),
                        }
                    } else {
                        ch
                    });
                }
                tokens.push(token);
                if tokens.len() > MAX_DEPTH {
                    return Err("JSON pointer exceeds 128 segments".into());
                }
            }
        }
        Ok(Self { name, tokens })
    }

    pub(super) fn get<'b>(&self, mut value: &'b RawValue) -> Result<Option<&'b RawValue>, String> {
        for token in &self.tokens {
            let next = match value.get().as_bytes()[0] {
                b'{' => members(value)?.get(token).copied(),
                b'[' => match array_index(token) {
                    Some(index) => elements(value)?.get(index).copied(),
                    None => None,
                },
                _ => None,
            };
            let Some(next) = next else {
                return Ok(None);
            };
            value = next;
        }
        Ok(Some(value))
    }
}

fn array_index(token: &str) -> Option<usize> {
    if token == "0"
        || (token.starts_with(|c| ('1'..='9').contains(&c))
            && token.bytes().all(|byte| byte.is_ascii_digit()))
    {
        token.parse().ok()
    } else {
        None
    }
}

pub(crate) fn elements(value: &RawValue) -> Result<Vec<&RawValue>, String> {
    serde_json::from_str(value.get()).map_err(|err| err.to_string())
}

pub(crate) fn members(value: &RawValue) -> Result<BTreeMap<String, &RawValue>, String> {
    struct Members<'a>(BTreeMap<String, &'a RawValue>);

    impl<'de> Deserialize<'de> for Members<'de> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct Object;
            impl<'de> Visitor<'de> for Object {
                type Value = Members<'de>;

                fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str("a JSON object")
                }

                fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                    let mut entries = BTreeMap::new();
                    while let Some((key, value)) = map.next_entry()? {
                        if entries.insert(key, value).is_some() {
                            return Err(de::Error::custom("duplicate member in JSON object"));
                        }
                    }
                    Ok(Members(entries))
                }
            }
            deserializer.deserialize_map(Object)
        }
    }

    serde_json::from_str::<Members<'_>>(value.get())
        .map(|members| members.0)
        .map_err(|err| err.to_string())
}

pub(super) fn each_element(
    value: &RawValue,
    visit: impl FnMut(usize, &RawValue) -> Result<(), String>,
) -> Result<usize, String> {
    struct Array<F>(F);

    impl<'de, F> Visitor<'de> for Array<F>
    where
        F: FnMut(usize, &RawValue) -> Result<(), String>,
    {
        type Value = usize;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON array")
        }

        fn visit_seq<S: SeqAccess<'de>>(mut self, mut seq: S) -> Result<usize, S::Error> {
            let mut index = 0;
            while let Some(raw) = seq.next_element::<&RawValue>()? {
                (self.0)(index, raw).map_err(de::Error::custom)?;
                index += 1;
            }
            Ok(index)
        }
    }

    serde_json::Deserializer::from_str(value.get())
        .deserialize_seq(Array(visit))
        .map_err(|err| err.to_string())
}

pub(super) fn whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

pub(crate) fn validate(text: &str) -> Result<&RawValue, String> {
    let raw: &RawValue = serde_json::from_str(text).map_err(|err| err.to_string())?;
    // RawValue validates JSON grammar without converting numbers. Require valid
    // Unicode strings as well, so a result can be read by a normal JSON parser.
    let mut depth = 0;
    let mut quote = None;
    let mut escaped = false;
    let mut unicode_escape = false;
    for (index, byte) in raw.get().bytes().enumerate() {
        if let Some(start) = quote {
            if escaped {
                unicode_escape |= byte == b'u';
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                if unicode_escape {
                    serde_json::from_str::<String>(&raw.get()[start..=index])
                        .map_err(|err| err.to_string())?;
                }
                quote = None;
                unicode_escape = false;
            }
            continue;
        }
        match byte {
            b'"' => quote = Some(index),
            b'[' | b'{' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err("JSON input exceeds 128 levels of nesting".into());
                }
            }
            b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    Ok(raw)
}

pub(super) fn write_compact(writer: &mut dyn Write, raw: &RawValue) -> io::Result<()> {
    let text = raw.get().as_bytes();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, &byte) in text.iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else if byte == b'"' {
            quoted = true;
        } else if whitespace(byte) {
            if start < index {
                writer.write_all(&text[start..index])?;
            }
            start = index + 1;
        }
    }
    writer.write_all(&text[start..])
}

pub(super) fn equal(left: &RawValue, right: &RawValue) -> Result<bool, String> {
    let a = left.get();
    let b = right.get();
    if a == b && !matches!(a.as_bytes()[0], b'{' | b'[') {
        return Ok(true);
    }
    let number = |byte: u8| byte == b'-' || byte.is_ascii_digit();
    Ok(match (a.as_bytes()[0], b.as_bytes()[0]) {
        (b'"', b'"') => {
            let parse = |s| serde_json::from_str::<String>(s).map_err(|err| err.to_string());
            parse(a)? == parse(b)?
        }
        (b'[', b'[') => {
            let a = elements(left)?;
            let b = elements(right)?;
            if a.len() != b.len() {
                return Ok(false);
            }
            for (left, right) in a.into_iter().zip(b) {
                if !equal(left, right)? {
                    return Ok(false);
                }
            }
            true
        }
        (b'{', b'{') => {
            let a = members(left)?;
            let b = members(right)?;
            if a.len() != b.len() {
                return Ok(false);
            }
            for (left, value) in a {
                let Some(right) = b.get(&left) else {
                    return Ok(false);
                };
                if !equal(value, right)? {
                    return Ok(false);
                }
            }
            true
        }
        (a_kind, b_kind) if number(a_kind) && number(b_kind) => number_key(a)? == number_key(b)?,
        _ => false,
    })
}

// Decimal normalization compares numbers without converting through a float.
fn number_key(text: &str) -> Result<(bool, String, i64), String> {
    let (negative, unsigned) = text.strip_prefix('-').map_or((false, text), |s| (true, s));
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits = String::with_capacity(whole.len() + fraction.len());
    digits.push_str(whole);
    digits.push_str(fraction);
    let significant = digits.trim_matches('0');
    if significant.is_empty() {
        return Ok((false, String::new(), 0));
    }

    let trailing_zeroes = digits.len() - digits.trim_end_matches('0').len();
    let adjustment = trailing_zeroes as i64 - fraction.len() as i64;
    let exponent = exponent
        .parse::<i64>()
        .ok()
        .and_then(|exp| exp.checked_add(adjustment))
        .ok_or("number exponent exceeds the range supported by --where")?;
    Ok((negative, significant.to_owned(), exponent))
}
