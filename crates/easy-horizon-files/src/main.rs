//! easy-horizon: `easy-horizon-files fetch --out DIR [--libraries] [--server]` downloads the
//! Minecraft version Horizon pins (`research-lock.json`, built in) from Mojang into DIR, laid out
//! as a launcher's game folder:
//!
//! - `versions/<v>/<v>.json` and `versions/<v>/<v>.jar` (the client jar)
//! - `assets/indexes/<id>.json` (the asset index; its objects are not downloaded)
//! - with `--libraries`, `libraries/<path>` for every library the version names
//! - with `--server`, `server.jar`
//!
//! Every file is checked against its SHA-1: the version file, client and server jars and asset
//! index against the pins, each library against the version file. A file already there and whole
//! is kept. `horizon-prepare assemble` (no Java) needs the client jar and the asset index;
//! `horizon-prepare --prepare --minecraft-dir DIR --server-jar DIR/server.jar` (CI, with Java)
//! needs the libraries and the server jar too.
#![forbid(unsafe_code)]

use serde_json::Value;
use sha1::{Digest, Sha1};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const LOCK: &str = include_str!("../../../research-lock.json");
const VERSION_MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
/// The most one download may be: the client jar is about 30 MB.
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const USAGE: &str = "usage: easy-horizon-files fetch --out DIR [--libraries] [--server]";

/// What `research-lock.json` pins for the game.
struct Pins {
    version: String,
    manifest_sha1: Vec<String>,
    asset_index_sha1: Vec<String>,
    client_sha1: String,
    server_sha1: String,
}

impl Pins {
    fn read() -> Result<Self, String> {
        let lock: Value =
            serde_json::from_str(LOCK).map_err(|e| format!("research-lock.json: {e}"))?;
        let mc = &lock["minecraft"];
        let text = |key: &str| {
            mc[key]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("research-lock.json has no minecraft.{key}"))
        };
        let list = |key: &str| -> Vec<String> {
            mc[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut manifest_sha1 = vec![text("manifest_sha1")?];
        manifest_sha1.extend(list("accepted_manifest_sha1"));
        Ok(Self {
            version: text("version")?,
            manifest_sha1,
            asset_index_sha1: list("accepted_asset_index_sha1"),
            client_sha1: text("client_sha1")?,
            server_sha1: text("server_sha1")?,
        })
    }
}

struct Fetcher {
    agent: ureq::Agent,
}

impl Fetcher {
    fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(60))
            .user_agent(concat!("easy-horizon-files/", env!("CARGO_PKG_VERSION")))
            .build();
        Self { agent }
    }

    /// `url`'s body, tried three times.
    fn bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        if !url.starts_with("https://") {
            return Err(format!("{url}: not an https address"));
        }
        let mut last = String::new();
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2 * attempt));
            }
            match self.agent.get(url).call() {
                Ok(response) => {
                    let mut body = Vec::new();
                    match response
                        .into_reader()
                        .take(MAX_BYTES + 1)
                        .read_to_end(&mut body)
                    {
                        Ok(_) if body.len() as u64 > MAX_BYTES => {
                            return Err(format!("{url}: larger than {MAX_BYTES} bytes"));
                        }
                        Ok(_) => return Ok(body),
                        Err(e) => last = e.to_string(),
                    }
                }
                Err(e) => last = e.to_string(),
            }
        }
        Err(format!("{url}: {last}"))
    }

    /// `url` into `path`, unless a file with SHA-1 `sha1` is there; the download must have it.
    fn file(&self, url: &str, sha1: &str, path: &Path) -> Result<(), String> {
        if std::fs::read(path).is_ok_and(|have| hex_sha1(&have) == sha1) {
            return Ok(());
        }
        let body = self.bytes(url)?;
        let have = hex_sha1(&body);
        if have != sha1 {
            return Err(format!(
                "{url} is not the file Mojang lists (sha1 {have}, expected {sha1}): nothing was kept"
            ));
        }
        write(path, &body)
    }
}

fn hex_sha1(data: &[u8]) -> String {
    Sha1::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `data` into `path` through a `.part` file beside it, so a cut download never looks whole.
fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    let error = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(error)?;
    }
    let part = path.with_extension("part");
    let mut file = std::fs::File::create(&part).map_err(error)?;
    file.write_all(data).map_err(error)?;
    file.sync_all().map_err(error)?;
    drop(file);
    std::fs::rename(&part, path).map_err(error)
}

fn field<'a>(value: &'a Value, path: &[&str]) -> Result<&'a str, String> {
    let mut v = value;
    for key in path {
        v = &v[*key];
    }
    v.as_str()
        .ok_or_else(|| format!("the version file has no {}", path.join(".")))
}

/// A library entry's path inside `libraries/`, refused when it could leave that folder.
fn library_path(path: &str) -> Option<PathBuf> {
    let safe = !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(':'));
    safe.then(|| path.split('/').collect())
}

fn fetch(out: &Path, libraries: bool, server: bool) -> Result<(), String> {
    let pins = Pins::read()?;
    let fetcher = Fetcher::new();
    let v = &pins.version;

    eprintln!("Reading Mojang's version list...");
    let list: Value = serde_json::from_slice(&fetcher.bytes(VERSION_MANIFEST)?)
        .map_err(|e| format!("Mojang's version list: {e}"))?;
    let entry = list["versions"]
        .as_array()
        .and_then(|all| all.iter().find(|e| e["id"].as_str() == Some(v)))
        .ok_or_else(|| format!("Mojang's version list has no {v}"))?;
    let sha1 = field(entry, &["sha1"])?;
    if !pins.manifest_sha1.iter().any(|p| p == sha1) {
        return Err(format!(
            "Mojang lists a {v} version file Horizon doesn't pin (sha1 {sha1})"
        ));
    }
    let version_path = out.join("versions").join(v).join(format!("{v}.json"));
    fetcher.file(field(entry, &["url"])?, sha1, &version_path)?;
    let version: Value = serde_json::from_slice(
        &std::fs::read(&version_path).map_err(|e| format!("{}: {e}", version_path.display()))?,
    )
    .map_err(|e| format!("{}: {e}", version_path.display()))?;

    eprintln!("Downloading the {v} client jar...");
    let client_sha1 = field(&version, &["downloads", "client", "sha1"])?;
    if client_sha1 != pins.client_sha1 {
        return Err(format!(
            "the version file names another client jar ({client_sha1})"
        ));
    }
    fetcher.file(
        field(&version, &["downloads", "client", "url"])?,
        client_sha1,
        &out.join("versions").join(v).join(format!("{v}.jar")),
    )?;

    let index_id = field(&version, &["assetIndex", "id"])?;
    let index_sha1 = field(&version, &["assetIndex", "sha1"])?;
    if !pins.asset_index_sha1.is_empty() && !pins.asset_index_sha1.iter().any(|p| p == index_sha1) {
        return Err(format!(
            "the version file names another asset index ({index_sha1})"
        ));
    }
    let safe_id = !index_id.is_empty()
        && index_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !safe_id {
        return Err(format!("the asset index id {index_id:?} isn't a file name"));
    }
    fetcher.file(
        field(&version, &["assetIndex", "url"])?,
        index_sha1,
        &out.join("assets")
            .join("indexes")
            .join(format!("{index_id}.json")),
    )?;

    if server {
        eprintln!("Downloading the {v} server jar...");
        let server_sha1 = field(&version, &["downloads", "server", "sha1"])?;
        if server_sha1 != pins.server_sha1 {
            return Err(format!(
                "the version file names another server jar ({server_sha1})"
            ));
        }
        fetcher.file(
            field(&version, &["downloads", "server", "url"])?,
            server_sha1,
            &out.join("server.jar"),
        )?;
    }

    if libraries {
        let all = version["libraries"].as_array().cloned().unwrap_or_default();
        eprintln!("Downloading up to {} libraries...", all.len());
        for library in &all {
            let artifact = &library["downloads"]["artifact"];
            let (Some(path), Some(url), Some(sha1)) = (
                artifact["path"].as_str(),
                artifact["url"].as_str(),
                artifact["sha1"].as_str(),
            ) else {
                continue;
            };
            let relative = library_path(path)
                .ok_or_else(|| format!("the library path {path:?} isn't safe"))?;
            fetcher.file(url, sha1, &out.join("libraries").join(relative))?;
        }
    }
    eprintln!("Minecraft {v}'s files are in {}", out.display());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = None;
    let (mut libraries, mut server) = (false, false);
    let mut rest = args.iter();
    match rest.next().map(String::as_str) {
        Some("fetch") => {}
        Some("-V" | "--version") => {
            println!("easy-horizon-files {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--out" => match rest.next() {
                Some(dir) => out = Some(PathBuf::from(dir)),
                None => {
                    eprintln!("--out needs a folder\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--libraries" => libraries = true,
            "--server" => server = true,
            other => {
                eprintln!("unknown argument {other}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(out) = out else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match fetch(&out, libraries, server) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("easy-horizon-files: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_paths_stay_inside_the_libraries_folder() {
        assert_eq!(
            library_path("com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar"),
            Some(PathBuf::from_iter([
                "com",
                "mojang",
                "brigadier",
                "1.3.10",
                "brigadier-1.3.10.jar"
            ]))
        );
        for bad in [
            "",
            "/etc/passwd",
            "a/../../b.jar",
            "a//b.jar",
            "a\\b.jar",
            "C:/x.jar",
            "./a.jar",
        ] {
            assert_eq!(library_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_built_in_pins_name_the_game() {
        let pins = Pins::read().unwrap();
        assert!(!pins.version.is_empty());
        assert_eq!(pins.client_sha1.len(), 40);
        assert_eq!(pins.server_sha1.len(), 40);
    }
}
