use carryover_types::Loader;
use scanner::{read_jar, scan_mods, Environment};
use sha1::{Digest, Sha1};
use sha2::Sha512;
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};
use zip::{write::SimpleFileOptions, ZipWriter};

fn jar(path: &Path, files: &[(&str, &str)]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, content) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}
const FABRIC: &str = r#"{"id":"a","version":"1.2","name":"地図","environment":"client","depends":{"minecraft":[">=1.20","1.19"],"fabricloader":">=0.14"}}"#;

#[test]
fn mixed_scan_is_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let good = root.join("世界.JAR");
    jar(
        &good,
        &[("fabric.mod.json", FABRIC), ("../never-extract", "data")],
    );
    let original = fs::read(&good).unwrap();
    fs::write(root.join("broken.jar"), "bad zip").unwrap();
    fs::write(root.join("ignored.jar.disabled"), "ignore").unwrap();
    jar(&root.join("invalid.jar"), &[("fabric.mod.json", "{")]);
    jar(
        &root.join("huge.jar"),
        &[("fabric.mod.json", &" ".repeat(1_048_577))],
    );
    fs::create_dir(root.join("directory.jar")).unwrap();
    let entries = scan_mods(root).unwrap();
    assert_eq!(entries.len(), 5);
    assert_eq!(entries.iter().filter(|e| e.result.is_err()).count(), 4);
    let file = entries
        .iter()
        .find(|e| e.path == good)
        .unwrap()
        .result
        .as_ref()
        .unwrap();
    assert_eq!(file.sha1, format!("{:x}", Sha1::digest(&original)));
    assert_eq!(file.sha512, format!("{:x}", Sha512::digest(&original)));
    assert_eq!(fs::read(good).unwrap(), original);
    assert_eq!(fs::read_dir(root).unwrap().count(), 6);
    let m = &file.mods[0];
    assert_eq!(m.name, "地図");
    assert_eq!(m.loader, Loader::Fabric);
    assert_eq!(m.environment, Some(Environment::Client));
    assert_eq!(m.minecraft_versions, [">=1.20", "1.19"]);
    assert_eq!(m.dependencies.len(), 2);
}

#[test]
fn quilt_and_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("q.jar");
    jar(
        &path,
        &[(
            "quilt.mod.json",
            r#"{"quilt_loader":{"id":"abc","version":"2","metadata":{"name":"Quilt fixture"},"depends":["qsl",{"id":"minecraft","versions":">1.19"}]},"minecraft":{"environment":"dedicated_server"}}"#,
        )],
    );
    let m = &read_jar(&path).unwrap().mods[0];
    assert_eq!(m.loader, Loader::Quilt);
    assert_eq!(m.name, "Quilt fixture");
    assert_eq!(m.environment, Some(Environment::Server));
    assert_eq!(m.dependencies[0].id, "qsl");
    assert_eq!(m.minecraft_versions, [">1.19"]);
    jar(
        &path,
        &[(
            "mcmod.info",
            r#"{"modList":[{"modid":"legacy","version":"3","mcversion":"1.7.10","dependencies":["required-after:core@[1,2)"]}]}"#,
        )],
    );
    let m = &read_jar(&path).unwrap().mods[0];
    assert_eq!(m.id, "legacy");
    assert_eq!(m.loader, Loader::Forge);
    assert_eq!(m.minecraft_versions, ["1.7.10"]);
    assert_eq!(m.dependencies[0].versions, ["[1,2)"]);
}

#[test]
fn forge_variants_keep_dependencies_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.jar");
    for (file, loader) in [
        ("META-INF/mods.toml", Loader::Forge),
        ("META-INF/neoforge.mods.toml", Loader::NeoForge),
    ] {
        jar(
            &path,
            &[
                (
                    file,
                    r#"
[[mods]]
modId="first"
displayName="First"
version="${file.jarVersion}"
[[mods]]
modId="second"
version="2"
[[dependencies.first]]
modId="minecraft"
versionRange="[1.21,1.22)"
side="BOTH"
[[dependencies.second]]
modId="library"
type="optional"
side="CLIENT"
"#,
                ),
                ("META-INF/MANIFEST.MF", "Implementation-Version: 1.3\r\n"),
            ],
        );
        let mods = read_jar(&path).unwrap().mods;
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0].loader, loader);
        assert_eq!(mods[0].version, "1.3");
        assert_eq!(mods[0].minecraft_versions, ["[1.21,1.22)"]);
        assert_eq!(mods[1].dependencies[0].side, Some(Environment::Client));
        assert_eq!(mods[1].environment, None);
        assert_eq!(mods[1].dependencies[0].relation, "optional");
    }
}

#[cfg(unix)]
#[test]
fn does_not_follow_links() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    jar(&target, &[("fabric.mod.json", FABRIC)]);
    std::os::unix::fs::symlink(target, dir.path().join("linked.jar")).unwrap();
    assert!(scan_mods(dir.path()).unwrap()[0].result.is_err());
}

#[test]
fn fabric_multiline_description() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("synthetic.jar");
    let description = r#"{
        "schemaVersion":1,
        "id":"synthetic",
        "name":"Line Test",
        "description":"First \"quoted\" line
Second line with an escaped backslash \\
Last line",
        "version":"1.2.3",
        "depends":{"minecraft":"26.4"}
    }"#;
    for json in [description.to_owned(), description.replace('\n', "\r\n")] {
        assert!(serde_json::from_str::<serde_json::Value>(&json).is_err());
        jar(&path, &[("fabric.mod.json", &json)]);
        let meta = &read_jar(&path).unwrap().mods[0];
        assert_eq!(meta.id, "synthetic");
        assert_eq!(meta.name, "Line Test");
        assert_eq!(meta.version, "1.2.3");
        assert_eq!(meta.minecraft_versions, ["26.4"]);
    }
    jar(&path, &[("fabric.mod.json", r#"{"id":"broken",}"#)]);
    assert!(read_jar(&path).is_err());
}
