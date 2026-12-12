use carryover_types::{EngineCommand, Event, Loader, McVersion, UpdateStatus};
use engine::RealEngine;
use launchers::{folder_with, Detected};
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct Args {
    /// Game directory containing mods/.
    #[arg(long)]
    path: PathBuf,
    #[arg(long,value_parser=["fabric","quilt","forge","neoforge"])]
    loader: String,
    #[arg(long)]
    mc: String,
    #[arg(long)]
    target: Option<String>,
}

fn cell(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

pub async fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let loader = match args.loader.as_str() {
        "fabric" => Loader::Fabric,
        "quilt" => Loader::Quilt,
        "forge" => Loader::Forge,
        "neoforge" => Loader::NeoForge,
        _ => return Err("unsupported loader".into()),
    };
    let instance = folder_with(
        &args.path,
        Detected {
            loader: Some(loader),
            version: Some(args.mc),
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
    let command = EngineCommand::CheckModUpdates {
        instance: instance.id.clone(),
        target_version,
    };
    let engine = RealEngine::new(vec![instance])?;
    eprintln!("Modrinth receives file hashes only (plus loader and Minecraft version filters), never jar contents or filenames.");
    let (Event::Mods(rows), files) = engine.query_with_files(command).await? else {
        return Err("missing mod results".into());
    };
    println!("File\tMod name\tInstalled version\tStatus");
    for (path, row) in files.iter().zip(rows) {
        let file = path.file_name().unwrap_or_default();
        let file = file
            .to_str()
            .map(cell)
            .unwrap_or_else(|| format!("{file:?}"));
        let status = match row.status {
            UpdateStatus::Available { version } => format!("Available ({})", cell(&version)),
            UpdateStatus::Current => "Current".into(),
            UpdateStatus::NoBuildForTarget { .. } => "No build for target".into(),
            UpdateStatus::Unknown => "Unknown".into(),
            UpdateStatus::Incompatible => "Incompatible".into(),
        };
        println!(
            "{file}\t{}\t{}\t{status}",
            cell(&row.name),
            cell(&row.installed)
        );
    }
    Ok(())
}
