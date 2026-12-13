use crate::records::{read_input, validate_json, PageMetadata, RowPage};
use serde::de::{value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;

const USAGE: &str = "\
usage: esuna diagnostics --format cargo|ruff|eslint [FILE|- | --archive REF]
                         [--max-bytes N] [--offset N]

Reads stdin by default, up to 32 MiB decoded. Capture Cargo --message-format=json,
Ruff --output-format=json, or ESLint --format json output before calling this command.
Returns an esuna.diagnostics.v1 JSON object with whole findings and repeat counts.
The byte cap defaults to 4000. Use next_offset on the same input to continue.
Exit 0 is complete, 3 is incomplete, and 1 indicates invalid input or an error.
Check the producing tool's own exit status separately.";

#[derive(Clone, Copy)]
enum Format {
    Cargo,
    Ruff,
    Eslint,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Ruff => "ruff",
            Self::Eslint => "eslint",
        }
    }
}

struct Options<'a> {
    format: Format,
    file: Option<&'a str>,
    archive: Option<&'a str>,
    cap: usize,
    offset: usize,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self, String> {
        let mut args = args.iter().map(String::as_str);
        let (mut format, mut file, mut archive) = (None, None, None);
        let (mut cap, mut offset) = (4000, 0);
        while let Some(arg) = args.next() {
            match arg {
                "--format" => {
                    let value = match next_arg(&mut args, arg)? {
                        "cargo" => Format::Cargo,
                        "ruff" => Format::Ruff,
                        "eslint" => Format::Eslint,
                        _ => return Err("--format must be cargo, ruff, or eslint".into()),
                    };
                    if format.replace(value).is_some() {
                        return Err("specify --format once".into());
                    }
                }
                "--archive" if archive.is_none() => archive = Some(next_arg(&mut args, arg)?),
                "--max-bytes" => cap = crate::parse_count(arg, next_arg(&mut args, arg)?)?,
                "--offset" => offset = crate::parse_count(arg, next_arg(&mut args, arg)?)?,
                "--" => {
                    if file.is_some() || archive.is_some() {
                        return Err("specify one diagnostics input".into());
                    }
                    file = Some(next_arg(&mut args, arg)?);
                    if args.next().is_some() {
                        return Err("specify one diagnostics input".into());
                    }
                    break;
                }
                name if name == "-" || !name.starts_with('-') => {
                    if file.replace(name).is_some() {
                        return Err("specify one diagnostics input".into());
                    }
                }
                _ => {
                    return Err(
                        "unknown or repeated diagnostics flag; see diagnostics --help".into(),
                    )
                }
            }
        }
        if file.is_some() && archive.is_some() {
            return Err("use either a file or --archive".into());
        }
        Ok(Self {
            format: format.ok_or("diagnostics requires --format cargo, ruff, or eslint")?,
            file,
            archive,
            cap,
            offset,
        })
    }
}

fn next_arg<'a>(args: &mut impl Iterator<Item = &'a str>, flag: &str) -> Result<&'a str, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Severity {
    Error,
    Warning,
    Finding,
}

#[derive(Serialize, PartialEq, Eq, Hash)]
struct Finding {
    severity: Severity,
    code: Option<String>,
    message: String,
    #[serde(skip)]
    path: Option<usize>,
    line: Option<u64>,
    column: Option<u64>,
}

#[derive(Serialize)]
struct CountedFinding<'a> {
    #[serde(flatten)]
    finding: &'a Finding,
    path: Option<&'a str>,
    count: usize,
}

#[derive(Default)]
struct Findings {
    total: usize,
    counts: HashMap<Finding, (usize, usize)>,
    paths: HashMap<String, usize>,
}

impl Findings {
    fn record(&mut self, finding: Finding) {
        let (_, count) = self.counts.entry(finding).or_insert((self.total, 0));
        *count += 1;
        self.total += 1;
    }

    fn path(&mut self, name: String) -> usize {
        // One path can appear on every message in an ESLint file report.
        let next = self.paths.len();
        *self.paths.entry(name).or_insert(next)
    }
}

#[derive(Serialize)]
struct Report {
    schema: &'static str,
    format: &'static str,
    total: usize,
    unique: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    build_success: Option<bool>,
    offset: usize,
    returned: usize,
    omitted: usize,
    next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    required_bytes: Option<usize>,
}

pub(crate) fn run(args: &[String]) -> Result<i32, String> {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        return Ok(0);
    }
    let opts = Options::parse(args)?;
    let data = read_input(opts.file, opts.archive)?;
    let text = std::str::from_utf8(&data).map_err(|_| "diagnostics input must be valid UTF-8")?;
    let mut findings = Findings::default();
    let build_success = match opts.format {
        Format::Cargo => read_cargo(text, &mut findings)?,
        Format::Ruff => {
            read_ruff(text, &mut findings)?;
            None
        }
        Format::Eslint => {
            read_eslint(text, &mut findings)?;
            None
        }
    };
    drop(data);
    let Findings {
        total,
        counts,
        paths,
    } = findings;
    let mut path_names = vec![String::new(); paths.len()];
    for (name, id) in paths {
        path_names[id] = name;
    }
    let unique = counts.len();
    let mut findings: Vec<_> = counts.into_iter().collect();
    findings.sort_unstable_by_key(|(finding, (first, _))| (finding.severity, *first));
    let mut page = RowPage::new(opts.cap, opts.offset);
    for (finding, (_, count)) in &findings {
        page.push(|| {
            Ok(CountedFinding {
                finding,
                path: finding.path.map(|id| path_names[id].as_str()),
                count: *count,
            })
        })?;
    }
    page.finish("diagnostics", |page: PageMetadata| {
        serde_json::to_vec(&Report {
            schema: "esuna.diagnostics.v1",
            format: opts.format.name(),
            total,
            unique,
            build_success,
            offset: page.offset,
            returned: page.returned,
            omitted: page.omitted,
            next_offset: page.next_offset,
            required_bytes: page.required_bytes,
        })
        .map_err(|err| err.to_string())
    })
}

// Serde's default struct deserializer also accepts positional arrays.
// The supported producer formats use named object fields.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a diagnostic object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
struct CargoEvent<'a> {
    reason: String,
    #[serde(borrow)]
    message: Option<&'a RawValue>,
    success: Option<bool>,
}

#[derive(Deserialize)]
struct CompilerMessage {
    level: String,
    code: Option<Object<CompilerCode>>,
    message: String,
    spans: Vec<Object<CompilerSpan>>,
}

#[derive(Deserialize)]
struct CompilerCode {
    code: String,
}

#[derive(Deserialize)]
struct CompilerSpan {
    file_name: String,
    line_start: u64,
    column_start: u64,
    is_primary: bool,
}

fn read_cargo(text: &str, findings: &mut Findings) -> Result<Option<bool>, String> {
    let mut success = None;
    for (line, payload) in text.lines().enumerate() {
        if payload.trim_matches([' ', '\t', '\r']).is_empty() {
            continue;
        }
        let invalid = || format!("invalid Cargo diagnostic input on line {}", line + 1);
        let raw = validate_json(payload).map_err(|_| invalid())?;
        let Object(event): Object<CargoEvent<'_>> =
            serde_json::from_str(raw.get()).map_err(|_| invalid())?;
        match event.reason.as_str() {
            "build-finished" if success.is_none() => {
                success = Some(event.success.ok_or_else(invalid)?);
                continue;
            }
            "compiler-artifact" | "build-script-executed" => continue,
            "compiler-message" => {}
            _ => return Err(invalid()),
        }
        let raw = event.message.ok_or_else(invalid)?;
        let Object(message): Object<CompilerMessage> =
            serde_json::from_str(raw.get()).map_err(|_| invalid())?;
        let severity = match message.level.as_str() {
            "error" | "error: internal compiler error" => Severity::Error,
            "warning" => Severity::Warning,
            "note" | "help" | "failure-note" => continue,
            _ => return Err(invalid()),
        };
        let primary_span = message
            .spans
            .into_iter()
            .find(|Object(span)| span.is_primary);
        let (path, line, column) = match primary_span {
            Some(Object(span)) => (
                Some(findings.path(span.file_name)),
                Some(span.line_start),
                Some(span.column_start),
            ),
            None => (None, None, None),
        };
        findings.record(Finding {
            severity,
            code: message.code.map(|Object(code)| code.code),
            message: message.message,
            path,
            line,
            column,
        });
    }
    Ok(success)
}

#[derive(Deserialize)]
struct RuffFinding {
    filename: String,
    location: Object<RuffLocation>,
    code: Option<String>,
    message: String,
}

#[derive(Deserialize)]
struct RuffLocation {
    row: u64,
    column: u64,
}

fn read_ruff(text: &str, findings: &mut Findings) -> Result<(), String> {
    let raw = validate_json(text).map_err(|_| "invalid Ruff diagnostic JSON")?;
    let input: Vec<Object<RuffFinding>> = serde_json::from_str(raw.get()).map_err(|err| {
        format!(
            "invalid Ruff diagnostic input at line {}, column {}",
            err.line(),
            err.column()
        )
    })?;
    for Object(finding) in input {
        let Object(location) = finding.location;
        let path = findings.path(finding.filename);
        findings.record(Finding {
            severity: Severity::Finding,
            code: finding.code,
            message: finding.message,
            path: Some(path),
            line: Some(location.row),
            column: Some(location.column),
        });
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EslintFile {
    file_path: String,
    messages: Vec<Object<EslintMessage>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EslintMessage {
    severity: u8,
    rule_id: Option<String>,
    message: String,
    line: Option<u64>,
    column: Option<u64>,
}

fn read_eslint(text: &str, findings: &mut Findings) -> Result<(), String> {
    let raw = validate_json(text).map_err(|_| "invalid ESLint diagnostic JSON")?;
    let files: Vec<Object<EslintFile>> = serde_json::from_str(raw.get()).map_err(|err| {
        format!(
            "invalid ESLint diagnostic input at line {}, column {}",
            err.line(),
            err.column()
        )
    })?;
    for (file_index, Object(file)) in files.into_iter().enumerate() {
        let path = findings.path(file.file_path);
        for (index, Object(message)) in file.messages.into_iter().enumerate() {
            let severity = match message.severity {
                1 => Severity::Warning,
                2 => Severity::Error,
                _ => {
                    return Err(format!(
                        "invalid ESLint severity in file record {}, message {}",
                        file_index + 1,
                        index + 1
                    ));
                }
            };
            findings.record(Finding {
                severity,
                code: message.rule_id,
                message: message.message,
                path: Some(path),
                line: message.line,
                column: message.column,
            });
        }
    }
    Ok(())
}
