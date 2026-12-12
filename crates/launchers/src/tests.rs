use super::*;
use serde_json::json;

fn make_pack(dir: &Path, game: &str, uid: &str) {
    fs::create_dir_all(dir.join(game)).unwrap();
    fs::write(dir.join("instance.cfg"), "[General]\nname=世界 = A\n").unwrap();
    fs::write(
        dir.join("mmc-pack.json"),
        json!({"components":[
            {"uid":uid,"version":"0.16"},
            {"uid":"net.minecraft","version":"1.21.1"}
        ]})
        .to_string(),
    )
    .unwrap();
}

#[test]
fn platform_roots() {
    for (os, prism_dir, vanilla_dir) in [
        ("linux", ".local/share/PrismLauncher", ".minecraft"),
        (
            "linux",
            ".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher",
            ".minecraft",
        ),
        (
            "macos",
            "Library/Application Support/PrismLauncher",
            "Library/Application Support/minecraft",
        ),
        ("windows", "PrismLauncher", ".minecraft"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join(prism_dir).join("instances/demo");
        make_pack(&pack, ".minecraft", "net.fabricmc.fabric-loader");
        let game = dir.path().join(vanilla_dir);
        fs::create_dir_all(&game).unwrap();
        let found = discover_at(os, dir.path());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].root, pack.join(".minecraft"));
        assert_eq!(found[0].name, "世界 = A");
        assert_eq!(found[0].loader, Loader::Fabric);
        assert_eq!(found[0].version.release, "1.21.1");
        assert_eq!(found[1].root, game);
        assert_eq!(found[1].loader, Loader::Unknown);
        assert_eq!(found[1].version.release, "unknown");
        assert_eq!(vanilla_metadata(&game), Detected::default());
        assert_eq!(found, discover_at(os, dir.path()));
    }
}

#[test]
fn custom_instance_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let custom = root.join("Custom Packs");
    for (uid, loader) in [
        ("org.quiltmc.quilt-loader", Loader::Quilt),
        ("net.minecraftforge", Loader::Forge),
        ("net.neoforged", Loader::NeoForge),
    ] {
        let dir = custom.join(uid);
        make_pack(&dir, "minecraft", uid);
        assert_eq!(prism_metadata(&dir).loader, Some(loader));
    }
    fs::write(root.join("prismlauncher.cfg"), "InstanceDir=Custom Packs").unwrap();
    let rows = prism(root);
    assert_eq!(rows.len(), 3);
    assert_ne!(rows[0].id, rows[1].id);
    assert!(rows.iter().all(|i| i.root.ends_with("minecraft")));
    fs::write(
        root.join("prismlauncher.cfg"),
        format!("InstanceDir={}", custom.to_str().unwrap()),
    )
    .unwrap();
    assert_eq!(rows, prism(root));
}

#[test]
fn vanilla_profile_and_versions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("versions/custom");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("custom.json"),
        r#"{"inheritsFrom":"1.20.4","libraries":[{"name":"net.fabricmc:fabric-loader:0.15"}]}"#,
    )
    .unwrap();
    assert_eq!(
        vanilla_metadata(root),
        Detected {
            loader: Some(Loader::Fabric),
            version: Some("1.20.4".into())
        }
    );
    fs::create_dir_all(root.join("versions/1.21")).unwrap();
    assert_eq!(vanilla_metadata(root), Detected::default());
    fs::write(root.join("launcher_profiles.json"),r#"{"selectedProfile":"a","profiles":{"a":{"lastVersionId":"1.21"},"b":{"lastVersionId":"custom"}}}"#).unwrap();
    assert_eq!(vanilla(root)[0].version.release, "1.21");
    fs::write(
        root.join("launcher_profiles.json"),
        r#"{"profiles":{"a":{"lastVersionId":"1.20.1-forge-47.0.0"}}}"#,
    )
    .unwrap();
    assert_eq!(
        vanilla_metadata(root),
        Detected {
            loader: Some(Loader::Forge),
            version: Some("1.20.1".into())
        }
    );
}

#[test]
fn chosen_folder_requires_a_marker() {
    for marker in ["mods", "saves", "options.txt"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(folder(root).is_empty());
        if marker == "options.txt" {
            fs::write(root.join(marker), "unchanged").unwrap()
        } else {
            fs::create_dir(root.join(marker)).unwrap()
        }
        let original = folder(root);
        assert_eq!(original[0].version.release, "unknown");
        assert_eq!(original[0].loader, Loader::Unknown);
        let supplied = folder_with(
            root,
            Detected {
                loader: Some(Loader::NeoForge),
                version: Some("1.21".into()),
            },
        )
        .unwrap();
        assert_eq!(supplied.loader, Loader::NeoForge);
        assert_eq!(supplied.id, original[0].id);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn vanilla_uses_recent_profile_and_ignores_malformed_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let profiles = root.join("launcher_profiles.json");
    fs::write(&profiles,r#"{"profiles":{"a":{"lastVersionId":"fabric-loader-0.16.0-1.21.1","lastUsed":"2026-01-02"},"b":{"lastVersionId":"1.18","lastUsed":"2026-01-01"}}}"#).unwrap();
    assert_eq!(
        vanilla_metadata(root),
        Detected {
            loader: Some(Loader::Fabric),
            version: Some("1.21.1".into())
        }
    );
    fs::write(profiles, "{").unwrap();
    assert_eq!(vanilla_metadata(root), Detected::default());
}

#[test]
fn an_unrecognized_prism_component_does_not_imply_vanilla() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("instances/custom");
    make_pack(&dir, "minecraft", "example.unknown-loader");
    let found = prism(tmp.path());
    assert_eq!(found[0].version.release, "1.21.1");
    assert_eq!(found[0].loader, Loader::Unknown);
}
