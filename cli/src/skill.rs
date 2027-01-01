//! One generated skill per executable. Installation is always explicit.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub struct Skill {
    /// What an agent should reach for this program to do.
    pub when: &'static str,
    /// Decisions and constraints that cannot be inferred from argument types.
    pub guidance: &'static str,
}

#[cfg(feature = "commands")]
impl Skill {
    pub fn render(self, help: &serde_json::Value) -> Result<String> {
        use std::fmt::Write;
        let name = help["name"].as_str().context("missing program name")?;
        valid_name(name)?;
        let version = help["version"].as_str().unwrap_or("development");
        let description = serde_json::to_string(self.when)?;
        let origin = serde_json::to_string(&format!("{name} {version}"))?;
        let mut text = format!(
            "---\nname: {name}\ndescription: {description}\nmetadata:\n  generated-by: {origin}\n---\n\n# {name}\n\n{}\n\n",
            self.guidance.trim()
        );
        writeln!(
            text,
            "Use `{name} --help --json` for the command tree. Append `--help --json` to a command for arguments and permissions. Inspect `--schema` before consuming `--json`. A stream describes one record. Discovery works offline.\n"
        )?;
        for entry in help["commands"].as_array().context("missing commands")? {
            let command = entry["name"].as_str().context("missing command name")?;
            if command == "skill" {
                continue;
            }
            let about = entry["about"]
                .as_str()
                .context("public command needs help text")?;
            writeln!(text, "- `{name} {command}` {about}")?;
        }
        Ok(text)
    }
}

#[derive(Serialize)]
#[cfg_attr(feature = "commands", derive(schemars::JsonSchema))]
struct Installation {
    agent: String,
    state: &'static str,
}

#[cfg(feature = "commands")]
pub(crate) fn command() -> clap::Command {
    use crate::Output;
    use clap::Command;
    let status = Output::json::<Vec<Installation>>();
    let change = status.clone().permissions(&["local-write"]);
    Command::new("skill")
        .about("Check the installed agent skill")
        .add(status.clone())
        .subcommand(
            Command::new("status")
                .about("Report freshness for each agent")
                .add(status),
        )
        .subcommand(
            Command::new("show")
                .about("Render SKILL.md offline")
                .add(Output::json::<String>()),
        )
        .subcommand(
            Command::new("install")
                .about("Link this skill for installed agents")
                .add(change.clone()),
        )
        .subcommand(
            Command::new("remove")
                .about("Unlink only this program's managed skill")
                .add(change),
        )
}

fn valid_name(name: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&name.len())
            && !name.starts_with('-')
            && !name.ends_with('-')
            && !name.contains("--")
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "invalid skill name"
    );
    Ok(())
}

#[cfg(unix)]
fn link(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target.parent().context("missing parent")?)?;
    std::os::unix::fs::symlink(source, target)?;
    Ok(())
}
#[cfg(not(unix))]
fn link(_: &Path, _: &Path) -> Result<()> {
    bail!("skill links require Unix")
}

fn paths(name: &str) -> Result<(PathBuf, Vec<(String, PathBuf)>)> {
    let home = PathBuf::from(env::var_os("HOME").context("HOME is unset")?);
    ensure!(home.is_absolute(), "HOME must be absolute");
    let source = home.join(".local/share/adrian-cli").join(name);
    let targets = [".codex", ".claude"]
        .into_iter()
        .filter(|a| home.join(a).is_dir())
        .map(|agent| (agent.to_owned(), home.join(agent).join("skills").join(name)))
        .collect();
    Ok((source, targets))
}

fn state(target: &Path, source: &Path, text: &str) -> Result<&'static str> {
    match fs::symlink_metadata(target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("absent"),
        Err(e) => Err(e.into()),
        Ok(meta) if meta.is_symlink() && fs::read_link(target)? == source => {
            let current = fs::read_to_string(source.join("SKILL.md")).is_ok_and(|s| s == text);
            Ok(if current { "current" } else { "stale" })
        }
        Ok(_) => Ok("unmanaged"),
    }
}

/// A separately packaged binary can use the same installer with its own rendered Markdown.
pub fn run(name: &str, text: &str, action: Option<&str>, json: bool) -> Result<()> {
    valid_name(name)?;
    if action == Some("show") {
        if json {
            crate::emit(&text)?
        } else {
            print!("{text}")
        }
        return Ok(());
    }
    let (source, targets) = paths(name)?;
    let inspect = || {
        targets
            .iter()
            .map(|(agent, p)| {
                Ok(Installation {
                    agent: agent.clone(),
                    state: state(p, &source, text)?,
                })
            })
            .collect::<Result<Vec<_>>>()
    };
    match action {
        Some("install") => {
            ensure!(!targets.is_empty(), "no installed agent directories");
            ensure!(
                !inspect()?.iter().any(|i| i.state == "unmanaged"),
                "existing skill is unmanaged, left untouched"
            );
            fs::create_dir_all(&source)?;
            ensure!(!source.is_symlink(), "unexpected skill source link");
            let file = source.join("SKILL.md");
            let mut tmp = tempfile::NamedTempFile::new_in(&source)?;
            tmp.write_all(text.as_bytes())?;
            tmp.as_file().sync_all()?;
            tmp.persist(&file)?;
            for (_, p) in &targets {
                if state(p, &source, text)? == "absent" {
                    link(&source, p)?;
                }
            }
        }
        Some("remove") => {
            for (_, p) in &targets {
                if matches!(state(p, &source, text)?, "current" | "stale") {
                    fs::remove_file(p)?;
                }
            }
        }
        Some("status") | None => (),
        _ => bail!("unknown skill action"),
    }
    let report = inspect()?;
    if json {
        crate::emit(&report)?
    } else {
        for installation in report {
            println!("{}  {}", installation.agent, installation.state);
        }
    }
    Ok(())
}
