use carryover_types::*;
use clap::{Parser, Subcommand};
use engine::{Engine, MockEngine};

#[derive(Parser)]
#[command(
    name = "carryover",
    about = "Carryover mock engine (no filesystem changes)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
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
    },
}
fn parse_category(s: &str) -> Result<Category, String> {
    serde_json::from_value(serde_json::Value::String(s.into())).map_err(|e| e.to_string())
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut demo = false;
    let mut cmd = match Cli::parse().command {
        Command::Instances => EngineCommand::Instances,
        Command::Mods { instance } => EngineCommand::Mods { instance },
        Command::Plan { from, to, include } => {
            EngineCommand::Plan(PlanRequest { from, to, include })
        }
        Command::Run { plan: Some(json) } => EngineCommand::Execute(serde_json::from_str(&json)?),
        Command::Run { plan: None } => {
            demo = true;
            EngineCommand::Plan(PlanRequest {
                from: "prism".into(),
                to: "vanilla".into(),
                include: vec![Category::Worlds, Category::Options],
            })
        }
    };
    loop {
        let mut stream = MockEngine.submit(cmd);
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
                Event::PlanReady(p) if demo => next = Some(EngineCommand::Execute(p)),
                Event::PlanReady(p) => println!("{}", serde_json::to_string_pretty(&p)?),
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
