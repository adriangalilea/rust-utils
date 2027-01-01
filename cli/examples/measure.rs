use adrian_cli::{Output, Program, emit, skill::Skill};
use clap::{CommandFactory, Parser, Subcommand};
use schemars::JsonSchema;
use serde::Serialize;

#[derive(Parser)]
#[command(name = "measure", version, about = "Measure a piece of text")]
struct Args {
    /// Emit machine-readable data
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Count characters and UTF-8 bytes
    #[command(add = Output::json::<Size>())]
    Size { text: String },
    /// Count each line separately
    #[command(add = Output::stream::<Size>())]
    Lines { text: String },
}

#[derive(Serialize, JsonSchema)]
struct Size {
    characters: usize,
    bytes: usize,
}
impl Size {
    fn of(text: &str) -> Self {
        Self {
            characters: text.chars().count(),
            bytes: text.len(),
        }
    }
}
fn main() -> anyhow::Result<()> {
    let program = Program::new(Args::command()).skill(Skill {
        when: "Measure text by Unicode scalar count and UTF-8 byte length.",
        guidance: "Combining marks count separately. Use the byte count for storage limits.",
    });
    let Some(args) = program.parse_from::<Args>(&std::env::args_os().collect::<Vec<_>>())? else {
        return Ok(());
    };
    match args.command {
        Action::Size { text } => {
            let size = Size::of(&text);
            if args.json {
                emit(&size)?
            } else {
                println!("{} characters, {} bytes", size.characters, size.bytes)
            }
        }
        Action::Lines { text } => {
            for line in text.lines() {
                emit(&Size::of(line))?
            }
        }
    }
    Ok(())
}
