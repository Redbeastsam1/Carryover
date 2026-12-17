//! Only the allow-listed UI preferences below reach disk. Engine settings never do.
use super::{Instance, InstanceId, Launcher, Loader, McVersion, UiUpdate, WorkerState};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Choice {
    #[default]
    System,
    Light,
    Dark,
}

// Keep common paths readable and use Serde's native OsString representation
// for non-Unicode paths. Never replace invalid bytes with display characters.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum FolderPath {
    Text(String),
    Native(OsString),
}

impl FolderPath {
    fn path(&self) -> &Path {
        match self {
            Self::Text(p) => Path::new(p),
            Self::Native(p) => Path::new(p),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Folder {
    id: InstanceId,
    path: FolderPath,
    name: String,
    loader: Loader,
    version: McVersion,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Preferences {
    #[serde(default)]
    release_channel: carryover_types::ReleaseChannel,
    #[serde(default)]
    new_parent: Option<FolderPath>,
    theme: Choice,
    manual_folders: Vec<Folder>,
    confirmations: HashMap<InstanceId, (Loader, McVersion)>,
    accepted_modrinth_hash_notice: bool,
    #[serde(default)]
    dismissed_snapshot_notices: HashSet<String>,
    #[serde(default)]
    unclean_snapshot_id: Option<String>,
}

impl Preferences {
    fn valid(&self) -> bool {
        let valid_metadata = |loader: Loader, version: &McVersion| {
            !matches!(loader, Loader::Unknown | Loader::Vanilla)
                && !version.release.trim().is_empty()
                && !version.release.eq_ignore_ascii_case("unknown")
        };
        let mut seen = HashSet::new();
        self.new_parent
            .as_ref()
            .is_none_or(|p| p.path().is_absolute())
            && self.manual_folders.iter().all(|f| {
                !f.id.is_empty()
                    && seen.insert(&f.id)
                    && f.path.path().is_absolute()
                    && !f.name.trim().is_empty()
                    && valid_metadata(f.loader, &f.version)
            })
            && self
                .confirmations
                .iter()
                .all(|(id, (l, v))| !id.is_empty() && valid_metadata(*l, v))
    }

    fn capture(state: &WorkerState) -> Self {
        Self {
            new_parent: state.new_parent.as_ref().map(|p| match p.to_str() {
                Some(s) => FolderPath::Text(s.into()),
                None => FolderPath::Native(p.as_os_str().to_owned()),
            }),
            release_channel: state.release_channel,
            theme: state.theme,
            manual_folders: state
                .manual_instances
                .iter()
                .map(|inst| Folder {
                    id: inst.id.clone(),
                    path: match inst.root.to_str() {
                        Some(s) => FolderPath::Text(s.into()),
                        None => FolderPath::Native(inst.root.clone().into_os_string()),
                    },
                    name: inst.name.clone(),
                    loader: inst.loader,
                    version: inst.version.clone(),
                })
                .collect(),
            confirmations: state.confirmed_overrides.clone(),
            accepted_modrinth_hash_notice: state.modrinth_hash_notice_accepted,
            dismissed_snapshot_notices: state.dismissed_snapshot_notices.clone(),
            unclean_snapshot_id: state.unclean_snapshot_id.clone(),
        }
    }
}

pub(super) struct Store {
    path: PathBuf,
    saved: Preferences,
}

pub(super) fn config_file() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join("carryover").join("settings.json"))
}

impl Store {
    fn open(path: PathBuf) -> (Self, Option<&'static str>) {
        let (saved, notice) = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Preferences>(&bytes) {
                Ok(settings) if settings.valid() => (settings, None),
                _ => (
                    Preferences::default(),
                    Some("Saved settings are invalid. Using defaults."),
                ),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (
                Preferences::default(),
                Some("No saved settings found. Using defaults."),
            ),
            Err(_) => (
                Preferences::default(),
                Some("Couldn’t read settings. Using defaults."),
            ),
        };
        (Self { path, saved }, notice)
    }

    fn save(&mut self, next: Preferences) -> io::Result<bool> {
        if next == self.saved {
            return Ok(false);
        }
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("Missing config directory"))?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), &next)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path).map_err(|e| e.error)?;
        self.saved = next;
        Ok(true)
    }

    fn reset(&mut self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.saved = Preferences::default();
        Ok(())
    }
}

impl WorkerState {
    pub(super) fn initialize(&mut self, path: Option<PathBuf>) {
        if let Some(path) = path {
            let (store, notice) = Store::open(path);
            let saved = &store.saved;
            self.new_parent = saved.new_parent.as_ref().map(|p| p.path().to_owned());
            self.emit_parent();
            self.release_channel = saved.release_channel;
            self.theme = saved.theme;
            self.confirmed_overrides = saved.confirmations.clone();
            self.modrinth_hash_notice_accepted = saved.accepted_modrinth_hash_notice;
            self.dismissed_snapshot_notices = saved.dismissed_snapshot_notices.clone();
            self.unclean_snapshot_id = saved.unclean_snapshot_id.clone();
            self.manual_instances = saved
                .manual_folders
                .iter()
                .map(|f| Instance {
                    id: f.id.clone(),
                    root: f.path.path().to_owned(),
                    name: f.name.clone(),
                    loader: f.loader,
                    version: f.version.clone(),
                    launcher: Launcher::Folder,
                })
                .collect();
            self.store = Some(store);
            self.sink.dispatch(UiUpdate::Theme(self.theme as i32));
            if let Some(msg) = notice {
                self.sink.dispatch(UiUpdate::Notice(msg));
            }
        } else {
            self.sink.dispatch(UiUpdate::Notice(
                "Config directory unavailable. Settings will only apply to this session.",
            ));
        }
        self.handle_command(super::ControllerCommand::LoadInstances);
        self.handle_command(super::ControllerCommand::RefreshSnapshots);
    }

    pub(super) fn save_preferences(&mut self) {
        let next = Preferences::capture(self);
        if let Some(store) = &mut self.store {
            match store.save(next) {
                Ok(true) => self.sink.dispatch(UiUpdate::Notice("")),
                Ok(false) => {}
                Err(_) => self.sink.dispatch(UiUpdate::Notice(
                    "Couldn’t save settings. Your changes still apply to this session.",
                )),
            }
        }
    }

    pub(super) fn reset_preferences(&mut self) {
        if let Some(store) = &mut self.store {
            if store.reset().is_err() {
                self.sink.dispatch(UiUpdate::Notice(
                    "Couldn’t remove the settings file. Settings are unchanged.",
                ));
                return;
            }
        }
        self.new_parent = None;
        self.emit_parent();
        self.release_channel = carryover_types::ReleaseChannel::default();
        self.theme = Choice::System;
        self.manual_instances.clear();
        self.missing_manual.clear();
        self.discovered_instances.clear();
        self.confirmed_overrides.clear();
        self.removed_instance_ids.clear();
        self.modrinth_hash_notice_accepted = false;
        self.dismissed_snapshot_notices.clear();
        self.unclean_snapshot_id = None;
        self.startup_notice_snapshot_id = None;
        self.emit_startup_notice();
        self.include_snapshots = false;
        self.migrate_source_id = None;
        self.migrate_prefill_mods_only = false;
        self.detected_categories.clear();
        self.detect_loaded_for = None;
        self.detect_loading = false;
        self.detect_error = None;
        self.latest_detect_op = None;
        self.emit_migrate_detect();
        self.sink.dispatch(UiUpdate::Theme(0));
        self.sink.dispatch(UiUpdate::Notice(
            "Settings reset. Your Minecraft files and backups are unchanged.",
        ));
        self.handle_command(super::ControllerCommand::LoadInstances);
        self.handle_command(super::ControllerCommand::RefreshSnapshots);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_corrupt_and_unreadable_use_defaults_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (mut empty, notice) = Store::open(path.clone());
        assert!(notice.is_some() && empty.saved == Preferences::default());
        assert!(!empty.save(Preferences::default()).unwrap());
        assert!(!path.exists());
        for contents in ["{", "{}", r#"{"theme":"Unexpected"}"#] {
            fs::write(&path, contents).unwrap();
            let (store, notice) = Store::open(path.clone());
            assert!(notice.is_some() && store.saved == Preferences::default());
            assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        }
        let (store, notice) = Store::open(dir.path().to_owned());
        assert!(notice.is_some() && store.saved == Preferences::default());
    }

    #[test]
    fn atomic_round_trip_skips_unchanged_and_reset_preserves_neighbors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("carryover/settings.json");
        let (mut store, _) = Store::open(path.clone());
        let mut prefs = Preferences {
            new_parent: Some(FolderPath::Text(dir.path().to_str().unwrap().into())),
            theme: Choice::Dark,
            release_channel: carryover_types::ReleaseChannel::Alpha,
            accepted_modrinth_hash_notice: true,
            ..Default::default()
        };
        let version = McVersion {
            release: "1.21.1".into(),
            data_version: Some(3955),
        };
        prefs
            .confirmations
            .insert("game-1".into(), (Loader::Fabric, version.clone()));
        prefs.manual_folders.push(Folder {
            id: "game-2".into(),
            name: "建築".into(),
            path: FolderPath::Text(dir.path().to_str().unwrap().into()),
            loader: Loader::Quilt,
            version,
        });
        assert!(store.save(prefs.clone()).unwrap());
        assert!(!store.save(prefs.clone()).unwrap());
        let (mut reopened, notice) = Store::open(path.clone());
        assert!(notice.is_none() && reopened.saved == prefs);
        prefs.theme = Choice::Light;
        assert!(reopened.save(prefs.clone()).unwrap());
        assert!(Store::open(path.clone()).0.saved == prefs);
        let json = fs::read_to_string(&path).unwrap();
        assert!(!json.contains("api_key") && !json.contains("token"));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        let neighbor = path.with_file_name("keep");
        fs::write(&neighbor, b"keep").unwrap();
        reopened.reset().unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(neighbor).unwrap(), b"keep");
        assert!(!reopened.save(Preferences::default()).unwrap());
    }

    #[test]
    fn loads_legacy_settings_files_with_data_source_and_drops_field_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let legacy = serde_json::json!({
            "theme": "Dark",
            "data_source": "My folders",
            "manual_folders": [],
            "confirmations": {},
            "accepted_modrinth_hash_notice": true,
        });
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let (mut store, notice) = Store::open(path.clone());
        assert!(notice.is_none());
        assert_eq!(store.saved.theme, Choice::Dark);
        assert!(store.saved.accepted_modrinth_hash_notice);

        let mut updated = store.saved.clone();
        updated.theme = Choice::Light;
        assert!(store.save(updated).unwrap());
        let saved_json = fs::read_to_string(&path).unwrap();
        assert!(!saved_json.contains("data_source"));
    }

    #[test]
    fn unknown_fields_from_newer_settings_files_load_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let newer = serde_json::json!({
            "theme": "Dark",
            "future_flag": true,
            "migration_presets": [{ "name": "default" }],
            "manual_folders": [{
                "id": "game-1",
                "path": dir.path().to_str().unwrap(),
                "name": "Pack",
                "loader": "fabric",
                "version": { "release": "1.21.1", "data_version": 3955 },
                "extra_folder_meta": "v2"
            }],
            "confirmations": {},
            "accepted_modrinth_hash_notice": true,
        });
        fs::write(&path, serde_json::to_vec(&newer).unwrap()).unwrap();
        let (store, notice) = Store::open(path);
        assert!(notice.is_none());
        assert_eq!(store.saved.theme, Choice::Dark);
        assert!(store.saved.accepted_modrinth_hash_notice);
        assert_eq!(store.saved.manual_folders.len(), 1);
        assert_eq!(store.saved.manual_folders[0].name, "Pack");
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_path_round_trip() {
        use std::os::unix::ffi::OsStringExt;
        let path = FolderPath::Native(OsString::from_vec(b"/pack-\xff".to_vec()));
        let encoded = serde_json::to_vec(&path).unwrap();
        let decoded: FolderPath = serde_json::from_slice(&encoded).unwrap();
        assert!(decoded == path);
    }
}
