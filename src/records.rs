mod json;
mod page;

pub(crate) use json::{
    elements as json_elements, members as json_members, validate as validate_json,
};
pub(crate) use page::{PageMetadata, RowPage};

use flate2::read::MultiGzDecoder;
use json::{equal, validate, Pointer};
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

const MAX_INPUT: u64 = 32 * 1024 * 1024;
const DEFAULT_MAX_BYTES: usize = 4000;
const USAGE: &str = "\
usage: esuna records [FILE|- | --archive REF] [--format json|jsonl] [--at POINTER]
                     [--where POINTER JSON_VALUE]... [--select POINTER]...
                     [--max-bytes N] [--offset N]

Reads stdin by default. JSON arrays provide one record per element.
Other JSON roots provide one record. Use --at to select a nested JSON array.
JSONL takes one record per nonblank line. Input is limited to 32 MiB decoded.
Pointers use RFC 6901. Repeat --where to require all comparisons.
Selected fields use pointer keys. Missing fields are omitted and nulls retained.
Output is one esuna.records.v1 JSON object within the byte cap (default 4000).
Exit 0 is complete, 3 is incomplete, and 1 indicates invalid input or an error.
Use next_offset as --offset on the same input and query to continue.";

#[derive(Default)]
enum Format {
    #[default]
    Json,
    Jsonl,
}

struct Options<'a> {
    file: Option<&'a str>,
    archive: Option<&'a str>,
    format: Format,
    at: Option<Pointer<'a>>,
    conditions: Vec<(Pointer<'a>, &'a RawValue)>,
    fields: Vec<Pointer<'a>>,
    cap: usize,
    offset: usize,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self, String> {
        let mut options = Self {
            file: None,
            archive: None,
            format: Format::Json,
            at: None,
            conditions: Vec::new(),
            fields: Vec::new(),
            cap: DEFAULT_MAX_BYTES,
            offset: 0,
        };

        let mut args = args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            match arg {
                "--archive" => {
                    let reference = next_arg(&mut args, arg)?;
                    if options.archive.replace(reference).is_some() {
                        return Err("specify one archive".into());
                    }
                }
                "--format" => {
                    options.format = match next_arg(&mut args, arg)? {
                        "json" => Format::Json,
                        "jsonl" => Format::Jsonl,
                        _ => return Err("--format must be json or jsonl".into()),
                    };
                }
                "--at" => {
                    let pointer = Pointer::parse(next_arg(&mut args, arg)?)?;
                    if options.at.replace(pointer).is_some() {
                        return Err("specify --at at most once".into());
                    }
                }
                "--where" => {
                    let pointer = Pointer::parse(next_arg(&mut args, arg)?)?;
                    let expected = validate(next_arg(&mut args, arg)?)
                        .map_err(|err| format!("invalid JSON value for --where: {err}"))?;
                    options.conditions.push((pointer, expected));
                }
                "--select" => options
                    .fields
                    .push(Pointer::parse(next_arg(&mut args, arg)?)?),
                "--max-bytes" => options.cap = crate::parse_count(arg, next_arg(&mut args, arg)?)?,
                "--offset" => options.offset = crate::parse_count(arg, next_arg(&mut args, arg)?)?,
                "--" => {
                    if let Some(file) = args.next() {
                        set_file(&mut options.file, file)?;
                    }
                    if args.next().is_some() {
                        return Err("specify one input file".into());
                    }
                    break;
                }
                file if file == "-" || !file.starts_with('-') => set_file(&mut options.file, file)?,
                _ => return Err(format!("unknown records flag {arg}")),
            }
        }

        if options.file.is_some() && options.archive.is_some() {
            return Err("use either a file or --archive".into());
        }
        if options.at.is_some() && matches!(options.format, Format::Jsonl) {
            return Err("--at requires --format json".into());
        }
        Ok(options)
    }
}

fn next_arg<'a>(args: &mut impl Iterator<Item = &'a str>, flag: &str) -> Result<&'a str, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn set_file<'a>(slot: &mut Option<&'a str>, file: &'a str) -> Result<(), String> {
    if slot.replace(file).is_some() {
        return Err("specify one input file".into());
    }
    Ok(())
}

pub(crate) fn read_input(file: Option<&str>, archive: Option<&str>) -> Result<Vec<u8>, String> {
    if let Some(reference) = archive {
        let path = crate::recall::resolve(&crate::recall::recall_dir(), reference)?;
        let file = File::open(&path).map_err(|err| err.to_string())?;
        if path.extension().is_some_and(|ext| ext == "gz") {
            return read_bounded(MultiGzDecoder::new(file));
        }
        return read_bounded(file);
    }
    match file {
        None | Some("-") => read_bounded(io::stdin().lock()),
        Some(path) => read_bounded(File::open(Path::new(path)).map_err(|err| err.to_string())?),
    }
}

fn read_bounded(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    reader
        .take(MAX_INPUT + 1)
        .read_to_end(&mut data)
        .map_err(|err| err.to_string())?;
    if data.len() as u64 > MAX_INPUT {
        return Err("structured input exceeds the 32 MiB limit".into());
    }
    Ok(data)
}

#[derive(Serialize)]
struct Report {
    schema: &'static str,
    total: usize,
    #[serde(flatten)]
    page: PageMetadata,
}

fn add_row<'a>(
    options: &Options<'a>,
    page: &mut RowPage,
    index: usize,
    raw: &RawValue,
) -> Result<(), String> {
    for (pointer, expected) in &options.conditions {
        let Some(actual) = pointer.get(raw)? else {
            return Ok(());
        };
        if !equal(actual, expected)? {
            return Ok(());
        }
    }

    // Validate each matched row's projection, including rows after this page.
    // Borrow the selected values so overlapping pointers do not duplicate input.
    let fields = if options.fields.is_empty() {
        None
    } else {
        let mut fields = BTreeMap::new();
        for pointer in &options.fields {
            if let Some(value) = pointer.get(raw)? {
                fields.insert(pointer.name(), value);
            }
        }
        Some(fields)
    };
    page.push_rendered(|writer| {
        write_record(writer, index, raw, fields.as_ref()).map_err(|err| err.to_string())
    })
}

fn write_record(
    writer: &mut dyn Write,
    index: usize,
    raw: &RawValue,
    fields: Option<&BTreeMap<&str, &RawValue>>,
) -> io::Result<()> {
    write!(writer, r#"{{"index":{index}"#)?;
    if let Some(fields) = fields {
        writer.write_all(br#","fields":{"#)?;
        for (index, (pointer, value)) in fields.iter().enumerate() {
            if index > 0 {
                writer.write_all(b",")?;
            }
            serde_json::to_writer(&mut *writer, pointer)?;
            writer.write_all(b":")?;
            json::write_compact(writer, value)?;
        }
        writer.write_all(b"}")?;
    } else {
        writer.write_all(br#","value":"#)?;
        json::write_compact(writer, raw)?;
    }
    writer.write_all(b"}")
}

pub(crate) fn run(args: &[String]) -> Result<i32, String> {
    if matches!(args, [arg] if arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return Ok(0);
    }
    let options = Options::parse(args)?;
    let data = read_input(options.file, options.archive)?;
    let text = std::str::from_utf8(&data).map_err(|_| "records input must be UTF-8")?;
    let mut page = RowPage::new(options.cap, options.offset);
    let mut total = 0;
    match options.format {
        Format::Json => {
            let root = validate(text).map_err(|err| format!("invalid JSON input: {err}"))?;
            let collection = if let Some(pointer) = &options.at {
                pointer
                    .get(root)?
                    .filter(|value| value.get().starts_with('['))
                    .ok_or("--at must resolve to a JSON array")?
            } else {
                root
            };
            if collection.get().starts_with('[') {
                total = json::each_element(collection, |index, raw| {
                    add_row(&options, &mut page, index, raw)
                })?;
            } else {
                add_row(&options, &mut page, 0, root)?;
                total = 1;
            }
        }
        Format::Jsonl => {
            for (line, text) in text.lines().enumerate() {
                if text.bytes().all(json::whitespace) {
                    continue;
                }
                let raw = validate(text)
                    .map_err(|err| format!("invalid JSONL input at line {}: {err}", line + 1))?;
                add_row(&options, &mut page, total, raw)?;
                total += 1;
            }
        }
    }
    page.finish("rows", |page| {
        serde_json::to_vec(&Report {
            schema: "esuna.records.v1",
            total,
            page,
        })
        .map_err(|err| err.to_string())
    })
}
