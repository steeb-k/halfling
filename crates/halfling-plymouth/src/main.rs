//! Writes the boot splash theme, and pictures of it to look at.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use halfling_config::Accent;
use halfling_plymouth::preview;
use halfling_plymouth::theme::{Error, Look, Variant};

const USAGE: &str = "\
usage:
  halfling-plymouth-theme theme --accent ACCENT --variant dark|light
                                --name NAME --out DIR [--install-dir DIR]
  halfling-plymouth-theme sheet --accent ACCENT --variant dark|light --out FILE
  halfling-plymouth-theme animate --frames LIST --out FILE";

fn run(mut arguments: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let command = arguments.next().ok_or(USAGE)?;
    let mut options = std::collections::HashMap::new();
    while let Some(name) = arguments.next() {
        let value = arguments.next().ok_or(USAGE)?;
        options.insert(name.into_string().map_err(|_| USAGE)?, value);
    }
    let path = |name: &str| options.get(name).map(PathBuf::from).ok_or(USAGE);
    let text = |name: &str| {
        options
            .get(name)
            .and_then(|value| value.to_str())
            .ok_or(USAGE)
    };
    let look = || -> Result<Look, Error> {
        let accent = Accent::parse(text("--accent")?)?;
        Look::new(Variant::parse(text("--variant")?)?, accent)
    };
    match command.to_str() {
        Some("theme") => {
            let out = path("--out")?;
            let installed = match options.get("--install-dir") {
                Some(directory) => PathBuf::from(directory),
                None => std::path::absolute(&out)?,
            };
            let installed = installed.to_str().ok_or("the directory is not UTF-8")?;
            let bytes = look()?.write(text("--name")?, &out, installed)?;
            println!("{}: {bytes} bytes", out.display());
        }
        Some("sheet") => preview::write_sheet(&look()?, &path("--out")?)?,
        Some("animate") => {
            let bytes = preview::animate(&path("--frames")?, &path("--out")?)?;
            println!("{bytes} bytes");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(std::env::args_os().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("halfling-plymouth-theme: {error}");
            ExitCode::FAILURE
        }
    }
}
