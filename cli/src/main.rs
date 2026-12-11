mod client;
mod files;
mod output;

use clap::{Parser, Subcommand};
use client::{Api, Error, Result};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about)]
struct Options {
    /// File holding the API key (otherwise TD_API_KEY). Never pass a key as an argument.
    #[arg(long, global = true, value_name = "PATH")]
    api_key_file: Option<PathBuf>,
    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Check the public server status (no credentials sent).
    Health,
    /// List Telegram Drive folders.
    Folders,
    /// List one page across folders or in --folder ID|home.
    Ls {
        #[arg(long, value_parser = filter, allow_negative_numbers = true)]
        folder: Option<String>,
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        page: Option<u32>,
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: Option<u32>,
    },
    /// Find files across folders or in --folder ID|home.
    Search {
        #[arg(value_parser = query)]
        query: String,
        #[arg(long, value_parser = filter, allow_negative_numbers = true)]
        folder: Option<String>,
    },
    /// Upload ordinary files without additional encryption. Defaults to Saved Messages.
    Upload {
        path: PathBuf,
        #[arg(long, value_parser = folder_id, allow_negative_numbers = true)]
        folder: Option<i64>,
        /// Flatten a directory into the destination folder. Skip symbolic links.
        #[arg(long)]
        recursive: bool,
    },
    /// Download to a new file. Defaults to Saved Messages.
    Download {
        #[arg(value_parser = clap::value_parser!(i32).range(1..))]
        message_id: i32,
        dest: PathBuf,
        /// Require this SHA-256 digest before publishing the destination.
        #[arg(long, value_parser = expected_digest)]
        sha256: Option<String>,
        #[arg(long, value_parser = folder_id, allow_negative_numbers = true)]
        folder: Option<i64>,
    },
    /// Immediately delete a Telegram message without a recovery period. Defaults to Saved Messages.
    Rm {
        #[arg(value_parser = clap::value_parser!(i32).range(1..))]
        message_id: i32,
        #[arg(long, value_parser = folder_id, allow_negative_numbers = true)]
        folder: Option<i64>,
    },
    /// Show storage totals.
    Stats,
    /// Inspect verified matches and possible duplicates.
    Dupes,
}

fn folder_id(value: &str) -> std::result::Result<i64, &'static str> {
    value
        .parse::<i64>()
        .ok()
        .filter(|id| *id != 0 && *id != i64::MIN)
        .ok_or("Invalid folder ID")
}

fn filter(value: &str) -> std::result::Result<String, &'static str> {
    if value == "home" {
        return Ok(value.into());
    }
    folder_id(value).map(|id| id.to_string())
}

fn expected_digest(value: &str) -> std::result::Result<String, &'static str> {
    if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err("Expected a 64-character hexadecimal SHA-256 digest")
    }
}

fn query(value: &str) -> std::result::Result<String, &'static str> {
    if value.trim().is_empty() {
        Err("Empty search query")
    } else {
        Ok(value.into())
    }
}

fn run(options: Options) -> Result<()> {
    let mut api = Api::open(
        options.api_key_file.as_deref(),
        matches!(options.command, Action::Health),
    )?;
    let data = match &options.command {
        Action::Upload {
            path,
            folder,
            recursive,
        } => {
            let sources = files::sources(path, *recursive)?;
            if !*recursive {
                api.upload(&sources[0], *folder)?
            } else {
                if sources.is_empty() {
                    return output::print(
                        &options.command,
                        Vec::<serde_json::Value>::new().into(),
                        options.json,
                    );
                }
                api.begin_upload_batch()?;
                let mut done = Vec::new();
                for file in sources {
                    match api.upload(&file, *folder) {
                        Ok(result) => done.push(result),
                        Err(error) => {
                            eprintln!("td: stopped after {} confirmed uploads", done.len());
                            output::print(&options.command, done.into(), options.json)?;
                            return Err(error);
                        }
                    }
                }
                done.into()
            }
        }
        Action::Download {
            message_id,
            dest,
            folder,
            sha256,
        } => api.download(*message_id, *folder, dest, sha256.as_deref())?,
        Action::Health => api.get("health")?,
        Action::Folders => api.get("folders")?,
        Action::Ls {
            folder,
            page,
            limit,
        } => api.list(folder.as_deref(), *page, *limit)?,
        Action::Search { query, folder } => api.search(query, folder.as_deref())?,
        Action::Rm { message_id, folder } => api.remove(*message_id, *folder)?,
        Action::Stats => api.get("storage/stats")?,
        Action::Dupes => api.get("storage/duplicates")?,
    };
    output::print(&options.command, data, options.json)
}

fn main() -> ExitCode {
    let options = match Options::try_parse() {
        Ok(options) => options,
        Err(help) if help.exit_code() == 0 => {
            let _ = help.print();
            return ExitCode::SUCCESS;
        }
        // Parser messages can include rejected values. Never echo argv.
        Err(_) => {
            eprintln!("td: invalid arguments. See td --help. Use TD_API_KEY or --api-key-file for authentication.");
            return ExitCode::from(2);
        }
    };
    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error(code, message)) => {
            eprintln!("td: {message}");
            ExitCode::from(code)
        }
    }
}
