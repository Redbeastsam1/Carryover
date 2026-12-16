use carryover_types::*;
use clap::{Args, Parser, Subcommand, ValueEnum};
use engine::{Engine, RealEngine};
use launchers::{folder_with, Detected};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "carryover",
    about = "Carryover Minecraft mod updater and migration CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List discovered Minecraft instances.
    Instances,
    /// List known Minecraft releases and snapshots.
    Versions,
    /// Inspect installed mods in a discovered instance or explicit game directory.
    Mods(ModsArgs),
    /// Plan a migration or mod update without modifying files.
    Plan {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long, value_delimiter = ',', required = true, value_parser = parse_category)]
        include: Vec<Category>,
        #[arg(long)]
        target: Option<String>,
        #[arg(long, value_enum, default_value_t = CliPolicy::Overwrite)]
        policy: CliPolicy,
    },
    /// Execute a reviewed JSON plan.
    Run {
        #[arg(long)]
        plan: String,
        #[arg(long)]
        continue_on_error: bool,
        #[arg(long)]
        new_instance_parent: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliPolicy {
    Overwrite,
    Skip,
    KeepBoth,
}

impl From<CliPolicy> for ConflictPolicy {
    fn from(value: CliPolicy) -> Self {
        match value {
            CliPolicy::Overwrite => Self::Overwrite,
            CliPolicy::Skip => Self::Skip,
            CliPolicy::KeepBoth => Self::KeepBoth,
        }
    }
}

#[derive(Args)]
struct ModsArgs {
    /// Discovered instance ID.
    #[arg(required_unless_present = "path", conflicts_with_all = ["path", "loader", "mc"])]
    instance: Option<String>,
    /// Game directory containing mods/.
    #[arg(long, requires_all = ["loader", "mc"])]
    path: Option<PathBuf>,
    #[arg(long, value_parser = ["fabric", "quilt", "forge", "neoforge"])]
    loader: Option<String>,
    #[arg(long)]
    mc: Option<String>,
    /// Target Minecraft release for Modrinth compatibility lookup.
    #[arg(long)]
    target: Option<String>,
}

fn parse_category(s: &str) -> Result<Category, String> {
    serde_json::from_value(serde_json::Value::String(s.into())).map_err(|e| e.to_string())
}

fn cell(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn parse_loader(s: &str) -> Result<Loader, Box<dyn std::error::Error>> {
    match s {
        "fabric" => Ok(Loader::Fabric),
        "quilt" => Ok(Loader::Quilt),
        "forge" => Ok(Loader::Forge),
        "neoforge" => Ok(Loader::NeoForge),
        _ => Err("unsupported loader".into()),
    }
}

fn print_mods(rows: &[ModInfo]) {
    println!("File\tMod name\tInstalled version\tStatus");
    for row in rows {
        let file = cell(&row.file_name);
        let status = match &row.status {
            UpdateStatus::Available { version, .. } => format!("Available ({})", cell(version)),
            UpdateStatus::Current => "Current".into(),
            UpdateStatus::NoBuildForTarget { .. } => "No build for target".into(),
            UpdateStatus::Unreadable { reason } => format!("Unreadable ({})", cell(reason)),
            UpdateStatus::Unknown => "Unknown".into(),
            UpdateStatus::Incompatible => "Incompatible".into(),
        };
        println!(
            "{file}\t{}\t{}\t{status}",
            cell(&row.name),
            cell(&row.installed)
        );
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let discovered = launchers::discover();
    let (engine, cmd) = match Cli::parse().command {
        Command::Instances => (RealEngine::new(discovered)?, EngineCommand::Instances),
        Command::Versions => (
            RealEngine::new(discovered)?,
            EngineCommand::ListMinecraftVersions,
        ),
        Command::Mods(args) => {
            if let Some(path) = args.path {
                let loader = parse_loader(args.loader.as_deref().ok_or("missing loader")?)?;
                let mc = args.mc.ok_or("missing --mc")?;
                let instance = folder_with(
                    &path,
                    Detected {
                        loader: Some(loader),
                        version: Some(mc),
                    },
                )
                .ok_or("expected a Minecraft game directory containing mods/")?;
                let target_version = args
                    .target
                    .map(|release| McVersion {
                        release,
                        data_version: None,
                    })
                    .unwrap_or_else(|| instance.version.clone());
                let cmd = EngineCommand::CheckModUpdates {
                    release_channel: Default::default(),
                    kind: Default::default(),
                    instance: instance.id.clone(),
                    target_version,
                };
                eprintln!("Modrinth receives file hashes only (plus loader and Minecraft version filters), never jar contents or filenames.");
                (RealEngine::new(vec![instance])?, cmd)
            } else {
                let instance = args.instance.ok_or("missing instance ID")?;
                let cmd = if let Some(release) = args.target {
                    eprintln!("Modrinth receives file hashes only (plus loader and Minecraft version filters), never jar contents or filenames.");
                    EngineCommand::CheckModUpdates {
                        release_channel: Default::default(),
                        kind: Default::default(),
                        instance,
                        target_version: McVersion {
                            release,
                            data_version: None,
                        },
                    }
                } else {
                    EngineCommand::Mods { instance }
                };
                (RealEngine::new(discovered)?, cmd)
            }
        }
        Command::Plan {
            from,
            to,
            include,
            target,
            policy,
        } => (
            RealEngine::new(discovered)?,
            EngineCommand::Plan(PlanRequest {
                release_channel: Default::default(),
                mod_selection: None,
                server_remap: Default::default(),
                from,
                to: Destination::Existing(to),
                include,
                target_version: target.map(|release| McVersion {
                    release,
                    data_version: None,
                }),
                conflict_policy: policy.into(),
            }),
        ),
        Command::Run {
            plan,
            continue_on_error,
            new_instance_parent,
        } => {
            let mut engine = RealEngine::new(discovered)?;
            if let Some(parent) = new_instance_parent {
                engine = engine.with_new_instance_parent(parent);
            }
            (
                engine,
                EngineCommand::Execute {
                    plan: serde_json::from_str(&plan)?,
                    continue_on_error,
                },
            )
        }
    };

    let mut stream = engine.submit(cmd);
    while let Some(event) = stream.recv().await {
        match event {
            Event::Error(e) => return Err(e.into()),
            Event::Instances(rows) => {
                for i in rows {
                    println!(
                        "{}\t{}\t{}\t{:?}",
                        i.id, i.name, i.version.release, i.loader
                    );
                }
            }
            Event::MinecraftVersions(rows) => {
                for v in rows {
                    let kind = match v.kind {
                        VersionKind::Release => "release",
                        VersionKind::Snapshot => "snapshot",
                    };
                    let dv = v
                        .version
                        .data_version
                        .map_or_else(|| "-".into(), |n| n.to_string());
                    println!("{}\t{kind}\t{dv}", cell(&v.version.release));
                }
            }
            Event::Mods(rows) => print_mods(&rows),
            Event::PlanReady(plan) => println!("{}", serde_json::to_string_pretty(&plan)?),
            Event::Warning(w) => eprintln!("Warning: {w:?}"),
            Event::Completed => return Ok(()),
            other => println!("{}", serde_json::to_string(&other)?),
        }
    }
    Err("engine stream ended without completion".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_accepts_only_real_commands_and_folds_real_mods_into_mods() {
        assert!(Cli::try_parse_from(["carryover", "instances"]).is_ok());
        assert!(Cli::try_parse_from(["carryover", "versions"]).is_ok());
        assert!(Cli::try_parse_from(["carryover", "mods", "inst-1"]).is_ok());
        assert!(Cli::try_parse_from([
            "carryover",
            "mods",
            "--path",
            "/tmp/game",
            "--loader",
            "fabric",
            "--mc",
            "1.21.4",
            "--target",
            "26.4",
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "carryover",
            "plan",
            "--from",
            "a",
            "--to",
            "b",
            "--include",
            "worlds,options",
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["carryover", "run", "--plan", "{}"]).is_ok());
        assert!(Cli::try_parse_from(["carryover", "run"]).is_err());
        assert!(Cli::try_parse_from([
            "carryover",
            "real-mods",
            "--path",
            "/tmp/game",
            "--loader",
            "fabric",
            "--mc",
            "1.21.4",
        ])
        .is_err());
    }
}
