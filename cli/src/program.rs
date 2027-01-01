use crate::{
    emit,
    skill::{self, Skill},
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Arg, ArgAction, Command, FromArgMatches, builder::CommandExt, error::ErrorKind};
use schemars::{JsonSchema, generate::SchemaSettings};
use serde_json::{Value, json};
use std::{any::TypeId, ffi::OsString, path::PathBuf};

/// Metadata attached to the Clap subcommand. Schemas are built only on demand.
#[derive(Clone, Debug)]
pub struct Output {
    format: &'static str,
    schema: Option<fn() -> Value>,
    permissions: &'static [&'static str],
    stdin: Option<&'static str>,
}
impl CommandExt for Output {}

pub fn schema<T: JsonSchema>() -> Value {
    json!(
        SchemaSettings::default()
            .for_serialize()
            .into_generator()
            .into_root_schema_for::<T>()
    )
}
impl Output {
    pub fn json<T: JsonSchema>() -> Self {
        Self::custom(schema::<T>)
    }
    pub fn stream<T: JsonSchema>() -> Self {
        Self::custom(schema::<T>).lines()
    }
    pub fn custom(schema: fn() -> Value) -> Self {
        Self {
            schema: Some(schema),
            format: "json",
            ..Self::terminal()
        }
    }
    pub fn terminal() -> Self {
        Self {
            format: "terminal",
            schema: None,
            permissions: &[],
            stdin: None,
        }
    }
    pub fn lines(mut self) -> Self {
        assert!(self.schema.is_some());
        self.format = "ndjson";
        self
    }
    pub fn permissions(mut self, names: &'static [&'static str]) -> Self {
        self.permissions = names;
        self
    }
    pub fn stdin(mut self, from: &'static str) -> Self {
        self.stdin = Some(from);
        self
    }
}

pub struct Program {
    spec: Command,
    skill: Option<Skill>,
    labels: Vec<(TypeId, &'static str)>,
    errors: Option<fn() -> Value>,
}

/// Flags following the argument separator belong to the invoked program.
pub fn flag(argv: &[OsString], name: &str) -> bool {
    argv.iter()
        .skip(1)
        .take_while(|a| *a != "--")
        .any(|a| a == name)
}

fn optional(mut cmd: Command) -> Command {
    let groups: Vec<_> = cmd.get_groups().map(|g| g.get_id().clone()).collect();
    for group in groups {
        cmd = cmd.mut_group(group, |g| g.required(false));
    }
    cmd.subcommand_required(false)
        .arg_required_else_help(false)
        .mut_args(|a| a.required(false))
        .mut_subcommands(optional)
}

fn visible(cmd: &Command) -> impl Iterator<Item = &Command> {
    cmd.get_subcommands()
        .filter(|c| !c.is_hide_set() && c.get_name() != "help")
}
fn output(cmd: &Command) -> Result<Option<&Output>> {
    let out = cmd.get::<Output>();
    ensure!(
        out.is_some() || visible(cmd).next().is_some(),
        "{} lacks an output declaration",
        cmd.get_name()
    );
    Ok(out)
}

impl Program {
    /// Declare a global boolean --json in the derived parser. The library supplies --schema.
    pub fn new(command: Command) -> Self {
        let spec = command.arg(
            Arg::new("schema")
                .long("schema")
                .global(true)
                .help("Print JSON Schema for successful output without running the command")
                .action(ArgAction::SetTrue),
        );
        Self {
            spec,
            skill: None,
            labels: vec![],
            errors: None,
        }
    }
    pub fn skill(mut self, skill: Skill) -> Self {
        self.spec = self.spec.subcommand(skill::command());
        self.skill = Some(skill);
        self
    }
    pub fn errors<E: JsonSchema>(mut self) -> Self {
        self.errors = Some(schema::<E>);
        self
    }
    pub fn label<T: 'static>(mut self, name: &'static str) -> Self {
        self.labels.push((TypeId::of::<T>(), name));
        self
    }
    fn argument(&self, a: &Arg) -> Value {
        let ty = a.get_value_parser().type_id();
        let kind = if !a.get_action().takes_values() {
            "boolean"
        } else if let Some((_, name)) = self.labels.iter().find(|(t, _)| ty == *t) {
            *name
        } else if ty == TypeId::of::<PathBuf>() {
            "path"
        } else if ty == TypeId::of::<u64>() {
            "uint64"
        } else if ty == TypeId::of::<i64>() {
            "int64"
        } else if ty == TypeId::of::<u32>() {
            "uint32"
        } else if ty == TypeId::of::<u16>() {
            "uint16"
        } else if ty == TypeId::of::<u8>() {
            "uint8"
        } else if ty == TypeId::of::<usize>() {
            "usize"
        } else {
            "string"
        };
        let mut item = json!({"name":a.get_id().as_str(),"long":a.get_long(),"short":a.get_short(),
            "type":kind,"required":a.is_required_set(),"about":a.get_help().map(ToString::to_string),
            "default":a.get_default_values().first().and_then(|v|v.to_str())});
        if matches!(a.get_action(), ArgAction::Append) {
            item["items"] = item["type"].take();
            item["type"] = json!("array");
        }
        let choices = a.get_possible_values();
        if !choices.is_empty() {
            item["choices"] = json!(
                choices
                    .iter()
                    .filter(|v| !v.is_hide_set())
                    .map(|v| v.get_name())
                    .collect::<Vec<_>>()
            )
        }
        if let Some(d) = a.get_value_delimiter() {
            item["delimiter"] = json!(d);
        }
        item
    }
    fn describe(&self, cmd: &Command) -> Result<Value> {
        let out = output(cmd)?;
        let children = visible(cmd)
            .map(|child| self.describe(child))
            .collect::<Result<Vec<_>>>()?;
        let args = cmd
            .get_arguments()
            .filter(|a| !a.is_hide_set())
            .map(|a| self.argument(a))
            .collect::<Vec<_>>();
        let mut help = json!({"name":cmd.get_name(),"about":cmd.get_about().map(ToString::to_string),
            "commands":children,"arguments":args,"output":out.map(|o|o.format),
            "permissions":out.map_or(&[][..],|o|o.permissions)});
        if let Some(from) = out.and_then(|o| o.stdin) {
            help["stdin"] = json!({"type":"json","from":from});
        }
        if let Some(version) = cmd.get_version() {
            help["version"] = json!(version);
        }
        if std::ptr::eq(cmd, &self.spec)
            && let Some(errors) = self.errors
        {
            help["error_codes"] = errors()["enum"].take();
        }
        Ok(help)
    }
    /// Walk every visible command, including nested groups, before packaging a skill.
    pub fn help(&mut self) -> Result<Value> {
        self.spec.build();
        self.describe(&self.spec)
    }

    /// None means an offline operation already produced its answer.
    pub fn parse_from<T: FromArgMatches>(mut self, argv: &[OsString]) -> Result<Option<T>> {
        let machine = flag(argv, "--json");
        let help = flag(argv, "--help") || flag(argv, "-h");
        let discovery = flag(argv, "--schema") || (help && machine);
        let parser = if discovery {
            optional(
                self.spec
                    .clone()
                    .disable_help_flag(true)
                    .disable_help_subcommand(true)
                    .arg(
                        Arg::new("help")
                            .short('h')
                            .long("help")
                            .global(true)
                            .action(ArgAction::SetTrue),
                    ),
            )
        } else {
            self.spec.clone()
        };
        let matches = match parser.try_get_matches_from(argv) {
            Ok(m) => m,
            Err(e) if machine && e.kind() == ErrorKind::DisplayVersion => {
                emit(&json!({"name":self.spec.get_name(),"version":self.spec.get_version()}))?;
                return Ok(None);
            }
            Err(e) if machine => bail!("invalid arguments ({})", e.kind()),
            Err(e) => e.exit(),
        };
        self.spec.build();
        let mut cmd = &self.spec;
        let mut nested = &matches;
        while let Some((name, child)) = nested.subcommand() {
            cmd = cmd.find_subcommand(name).context("invalid command path")?;
            nested = child;
        }
        if discovery {
            let value = if help && machine {
                self.describe(cmd)?
            } else {
                let render = output(cmd)?
                    .and_then(|o| o.schema)
                    .context("no structured output for this command")?;
                render()
            };
            if machine {
                emit(&value)?
            } else {
                println!("{}", serde_json::to_string_pretty(&value)?);
            }
            return Ok(None);
        }
        if machine && output(cmd)?.is_some_and(|o| o.schema.is_none()) {
            bail!("terminal-only command")
        }
        if let (Some(skill), Some(action)) = (self.skill, matches.subcommand_matches("skill")) {
            let text = skill.render(&self.describe(&self.spec)?)?;
            skill::run(
                self.spec.get_name(),
                &text,
                action.subcommand_name(),
                machine,
            )?;
            return Ok(None);
        }
        Ok(Some(T::from_arg_matches(&matches)?))
    }
}
