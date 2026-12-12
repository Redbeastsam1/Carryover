mod real_mods;
use carryover_types::*;
use clap::{Parser, Subcommand};
use engine::{Engine, MockEngine};

#[derive(Parser)]
#[command(
    name = "carryover",
    about = "Carryover read-only checks and mock migration previews"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Check a real mods folder against Modrinth without installing anything.
    RealMods(real_mods::Args),
    Instances,
    Mods {
        instance: String,
    },
    Plan {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long,value_delimiter=',',required=true,value_parser=parse_category)]
        include: Vec<Category>,
    },
    /// Simulate a reviewed JSON plan, or use the built-in demo.
    Run {
        #[arg(long)]
        plan: Option<String>,
        #[arg(long)]
        continue_on_error: bool,
    },
}
fn parse_category(s: &str) -> Result<Category, String> {
    serde_json::from_value(serde_json::Value::String(s.into())).map_err(|e| e.to_string())
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = MockEngine::default();
    let mut demo = None;
    let mut cmd = match Cli::parse().command {
        Command::RealMods(args) => return real_mods::run(args).await,
        Command::Instances => EngineCommand::Instances,
        Command::Mods { instance } => EngineCommand::Mods { instance },
        Command::Plan { from, to, include } => EngineCommand::Plan(PlanRequest {
            mod_selection: None,
            from,
            to: Destination::Existing(to),
            include,
            target_version: None,
            conflict_policy: ConflictPolicy::Overwrite,
        }),
        Command::Run {
            plan: Some(json),
            continue_on_error,
        } => EngineCommand::Execute {
            plan: serde_json::from_str(&json)?,
            continue_on_error,
        },
        Command::Run {
            plan: None,
            continue_on_error,
        } => {
            demo = Some(continue_on_error);
            EngineCommand::Plan(PlanRequest {
                mod_selection: None,
                from: "prism".into(),
                to: Destination::Existing("vanilla".into()),
                target_version: None,
                conflict_policy: ConflictPolicy::Overwrite,
                include: vec![Category::Worlds, Category::Options],
            })
        }
    };
    loop {
        let mut stream = engine.submit(cmd);
        let mut next = None;
        while let Some(event) = stream.recv().await {
            match event {
                Event::Error(e) => return Err(e.into()),
                Event::Instances(rows) => {
                    for i in rows {
                        println!(
                            "{}\t{}\t{}\t{:?}",
                            i.id, i.name, i.version.release, i.loader
                        )
                    }
                }
                Event::Mods(rows) => println!("{}", serde_json::to_string_pretty(&rows)?),
                Event::PlanReady(plan) => match demo.take() {
                    Some(continue_on_error) => {
                        next = Some(EngineCommand::Execute {
                            plan,
                            continue_on_error,
                        })
                    }
                    None => println!("{}", serde_json::to_string_pretty(&plan)?),
                },
                Event::Warning(w) => eprintln!("Warning: {w:?}"),
                Event::Completed => break,
                other => println!("{}", serde_json::to_string(&other)?),
            }
        }
        match next {
            Some(c) => cmd = c,
            None => return Ok(()),
        }
    }
}
