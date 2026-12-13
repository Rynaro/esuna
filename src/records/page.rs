use serde::Serialize;
use std::io::{self, Write};

#[derive(Serialize)]
pub(crate) struct PageMetadata {
    pub(crate) matched: usize,
    pub(crate) offset: usize,
    pub(crate) returned: usize,
    pub(crate) omitted: usize,
    pub(crate) next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) required_bytes: Option<usize>,
}

pub(crate) struct RowPage {
    cap: usize,
    offset: usize,
    matched: usize,
    bytes: Vec<u8>,
    ends: Vec<usize>,
    first_row_len: Option<usize>,
    exhausted: bool,
}

impl RowPage {
    pub(crate) fn new(cap: usize, offset: usize) -> Self {
        Self {
            cap,
            offset,
            matched: 0,
            bytes: Vec::new(),
            ends: Vec::new(),
            first_row_len: None,
            exhausted: false,
        }
    }

    pub(crate) fn push<T: Serialize>(
        &mut self,
        build_row: impl FnOnce() -> Result<T, String>,
    ) -> Result<(), String> {
        self.matched += 1;
        if self.matched <= self.offset || self.exhausted {
            return Ok(());
        }

        let row = serde_json::to_vec(&build_row()?).map_err(|err| err.to_string())?;
        self.first_row_len.get_or_insert(row.len());
        let needs_comma = !self.ends.is_empty();
        if row.len().saturating_add(usize::from(needs_comma)) > self.cap - self.bytes.len() {
            self.exhausted = true;
            return Ok(());
        }
        if needs_comma {
            self.bytes.push(b',');
        }
        self.bytes.extend(row);
        self.ends.push(self.bytes.len());
        Ok(())
    }

    pub(crate) fn finish(
        self,
        row_key: &str,
        render_metadata: impl Fn(PageMetadata) -> Result<Vec<u8>, String>,
    ) -> Result<i32, String> {
        let remaining = self.matched.saturating_sub(self.offset);
        let render = |returned, required_bytes| {
            render_metadata(PageMetadata {
                matched: self.matched,
                offset: self.offset,
                returned,
                omitted: remaining - returned,
                next_offset: (returned < remaining).then(|| self.offset + returned),
                required_bytes,
            })
        };
        // Only these fixed bytes are added to the caller's compact object.
        let row_prefix = format!(",\"{row_key}\":[");
        let end = b"]}\n";
        let overhead = row_prefix.len() + end.len() - 1;
        let length = |meta: &[u8], payload: usize| meta.len() + overhead + payload;
        for returned in (0..=self.ends.len()).rev() {
            let bytes = returned.checked_sub(1).map_or(0, |last| self.ends[last]);
            let mut metadata = render(returned, None)?;
            if length(&metadata, bytes) > self.cap {
                continue;
            }
            if returned == 0 {
                if let Some(first) = self.first_row_len {
                    let required = length(&render(1, None)?, first);
                    let hinted = render(0, Some(required))?;
                    if length(&hinted, 0) <= self.cap {
                        metadata = hinted;
                    }
                }
            }
            if metadata.pop() != Some(b'}') {
                return Err("page metadata must be a JSON object".into());
            }
            let mut stdout = io::stdout().lock();
            stdout
                .write_all(&metadata)
                .and_then(|()| stdout.write_all(row_prefix.as_bytes()))
                .and_then(|()| stdout.write_all(&self.bytes[..bytes]))
                .and_then(|()| stdout.write_all(end))
                .and_then(|()| stdout.flush())
                .map_err(|err| err.to_string())?;
            return Ok(if returned == remaining { 0 } else { 3 });
        }
        Ok(3)
    }
}
