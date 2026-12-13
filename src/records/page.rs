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
        self.push_rendered(|writer| {
            serde_json::to_writer(writer, &build_row()?).map_err(|err| err.to_string())
        })
    }

    pub(super) fn push_rendered(
        &mut self,
        render: impl FnOnce(&mut dyn Write) -> Result<(), String>,
    ) -> Result<(), String> {
        self.matched += 1;
        if self.matched <= self.offset || self.exhausted {
            return Ok(());
        }

        let start = self.bytes.len();
        let comma = !self.ends.is_empty();
        if comma && start == self.cap {
            self.exhausted = true;
            return Ok(());
        }
        if comma {
            self.bytes.push(b',');
        }
        let mut writer = RowWriter {
            remaining: self.cap - self.bytes.len(),
            bytes: &mut self.bytes,
            len: 0,
        };
        render(&mut writer)?;
        self.first_row_len.get_or_insert(writer.len);
        if writer.len > writer.remaining {
            self.bytes.truncate(start);
            self.exhausted = true;
        } else {
            self.ends.push(self.bytes.len());
        }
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
        let length = |meta: &[u8], payload: usize| (meta.len() + overhead).saturating_add(payload);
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

struct RowWriter<'a> {
    bytes: &'a mut Vec<u8>,
    len: usize,
    remaining: usize,
}

impl Write for RowWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.len = self
            .len
            .checked_add(bytes.len())
            .ok_or_else(|| io::Error::other("serialized row length overflowed"))?;
        if self.len <= self.remaining {
            self.bytes.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
