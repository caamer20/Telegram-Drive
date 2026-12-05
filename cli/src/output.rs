use crate::{
    client::{failed, Result},
    Action,
};
use serde_json::Value;
use std::io::{self, Write};

// Telegram names are untrusted terminal input. Keep each table row on one
// line without terminal escapes or direction overrides. JSON keeps the data.
fn cell(value: &Value) -> String {
    match value {
        Value::Null => "-".into(),
        Value::String(text) => text.chars().map(|c| {
            if c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {' '} else {c}
        }).collect(),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        _ => "-".into(),
    }
}

fn table(out: &mut impl Write, columns: &[(&str, &str)], rows: &[Value]) -> io::Result<()> {
    writeln!(
        out,
        "{}",
        columns
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join("\t")
    )?;
    for row in rows {
        let cells = columns
            .iter()
            .map(|(_, key)| cell(&row[*key]))
            .collect::<Vec<_>>();
        writeln!(out, "{}", cells.join("\t"))?;
    }
    Ok(())
}

const FILES: &[(&str, &str)] = &[
    ("ID", "id"),
    ("FOLDER", "folder_id"),
    ("BYTES", "size"),
    ("ENCRYPTED", "encrypted"),
    ("NAME", "name"),
];

fn rows(value: &Value) -> &[Value] {
    value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(value))
}

fn human(out: &mut impl Write, action: &Action, data: &Value) -> io::Result<()> {
    match action {
        Action::Health => table(
            out,
            &[("STATUS", "status"), ("VERSION", "version")],
            rows(data),
        ),
        Action::Folders => table(out, &[("ID", "id"), ("NAME", "name")], rows(data)),
        Action::Ls { .. } => {
            let page = data.get("data").unwrap_or(&data["files"]);
            table(out, FILES, rows(page))?;
            if data["pagination"]["has_next"] == true {
                eprintln!("td: more results available. Use --page to request the next page.");
            }
            Ok(())
        }
        Action::Search { .. } | Action::Upload { .. } => table(out, FILES, rows(data)),
        Action::Download { .. } => table(
            out,
            &[
                ("ID", "message_id"),
                ("BYTES", "bytes"),
                ("SHA-256", "sha256"),
            ],
            rows(data),
        ),
        Action::Rm { message_id, .. } => writeln!(out, "Deleted message {message_id}"),
        Action::Stats => {
            table(
                out,
                &[
                    ("FILES", "total_file_count"),
                    ("BYTES", "total_storage_used_bytes"),
                ],
                rows(data),
            )?;
            if let Some(folders) = data["folders"].as_array() {
                table(
                    out,
                    &[
                        ("ID", "id"),
                        ("FILES", "file_count"),
                        ("BYTES", "size_bytes"),
                        ("FOLDER", "name"),
                    ],
                    folders,
                )?;
            }
            Ok(())
        }
        Action::Dupes => {
            for (i, group) in rows(data).iter().enumerate() {
                let kind = if group["match_kind"] == "exact_hash" {
                    "Verified content match"
                } else {
                    "Possible duplicates"
                };
                writeln!(out, "{}  {}", i + 1, kind)?;
                table(out, FILES, rows(&group["files"]))?;
            }
            Ok(())
        }
    }
}

pub(crate) fn print(action: &Action, data: Value, json: bool) -> Result<()> {
    let valid = match action {
        Action::Health => data["status"].is_string(),
        Action::Ls { .. } => data["data"].is_array() || data["files"].is_array(),
        Action::Stats => data["total_storage_used_bytes"].is_number(),
        Action::Search { .. } | Action::Folders | Action::Dupes => data.is_array(),
        _ => true,
    };
    if !valid {
        return Err(failed("Unexpected API response"));
    }
    let mut output = io::stdout().lock();
    if json {
        writeln!(output, "{data}")
    } else {
        human(&mut output, action, &data)
    }
    .map_err(|_| failed("Cannot write output"))
}
