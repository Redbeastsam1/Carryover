mod preferences;

use std::collections::{HashMap, HashSet};
use std::future::poll_fn;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::task::Poll;
use std::thread::JoinHandle;

use carryover_types::{
    ActionKind, Category, DetectedCategory, EngineCommand, EngineError, Event, Instance,
    InstanceId, Launcher, Loader, McVersion, MinecraftVersionInfo, ModInfo, Plan, Report,
    SnapshotInfo, UpdateStatus, VersionKind, Warning,
};
use engine::{Engine, RealEngine};
use tokio::sync::mpsc;

use crate::{
    migration, result, review, run::Run, MigrationDraft, ModStatusKind, ReportView, RunView, Screen,
};

pub const BACKUP_DESTINATION_CHANGED: &str =
    "The destination changed while the dialog was open. Refresh Backups and review the path again.";
pub const BACKUP_DESTINATION_UNAVAILABLE: &str = "This backup’s destination is no longer registered. Add the original Minecraft folder or rescan on Home.";

pub type OpId = u64;
pub type EngineHandle = Arc<RwLock<Arc<dyn Engine>>>;
pub type DiscoverFn = Arc<dyn Fn() -> Vec<Instance> + Send + Sync>;
type DiscoveryDone = (OpId, Result<Vec<Instance>, String>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceView {
    pub id: InstanceId,
    pub name: String,
    pub version: String,
    pub loader: String,
    pub launcher: String,
    pub selected: bool,
    pub removable: bool,
    pub unresolved_metadata: bool,
    pub missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddFolderDialogView {
    pub open: bool,
    pub folder_label: String,
    pub default_name: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmMetadataDialogView {
    pub open: bool,
    pub instance_name: String,
    pub default_loader: String,
    pub default_version: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancesView {
    pub items: Vec<InstanceView>,
    pub loading: bool,
    pub error: Option<String>,
    pub error_details: Option<String>,
    pub has_current: bool,
    pub current_name: String,
    pub current_meta: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModRowView {
    pub id: String,
    pub info: ModInfo,
    pub status_text: String,
    pub status_kind: ModStatusKind,
    pub status_tooltip: String,
    pub alternatives: String,
    pub checked: bool,
    pub unreadable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModsView {
    pub has_current_instance: bool,
    pub current_instance_unresolved: bool,
    pub current_instance_id: String,
    pub current_instance_name: String,
    pub current_instance_meta: String,
    pub target_versions: Vec<String>,
    pub target_version: String,
    pub include_snapshots: bool,
    pub release_channel: i32,
    pub versions_offline_note: String,
    pub rows: Vec<ModRowView>,
    pub has_alternatives: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub error_details: Option<String>,
    pub file_errors_summary: String,
    pub summary_line: String,
    pub hash_notice_open: bool,
    pub selected_count: i32,
    pub can_update: bool,
    pub target_differs: bool,
    pub updatable_count: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MigrateDetectView {
    pub source_index: Option<i32>,
    pub loading: bool,
    pub error: Option<String>,
    pub error_details: Option<String>,
    pub categories: Vec<DetectedCategory>,
    pub mods_only_default: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiUpdate {
    Theme(i32),
    Notice(&'static str),
    Listing(OpId),
    Parent(String, bool),
    Protected(String),
    Snapshots(OpId, Vec<crate::SnapshotRow>),
    Planning(bool),
    Review(Option<Box<review::Review>>),
    Executing(bool),
    Progress(RunView),
    Result(Box<ReportView>),
    ScreenChanged(Screen),
    StartupNotice(bool),
    Error(Option<String>),
    ErrorDetails(Option<String>),
    Instances(InstancesView),
    Mods(ModsView),
    MigratePrefill {
        source_index: i32,
        target_version: String,
    },
    MigrateDetect(MigrateDetectView),
    AddFolderDialog(AddFolderDialogView),
    ConfirmMetadataDialog(ConfirmMetadataDialogView),
}

pub trait UiSink: Send + Sync + 'static {
    fn dispatch(&self, update: UiUpdate);
}

#[derive(Debug)]
pub enum ControllerCommand {
    SetTheme(i32),
    ResetSettings,
    Plan(MigrationDraft, Vec<Category>, Vec<crate::RemapRow>),
    EditMigration,
    ToggleAction(String),
    Execute(bool, bool, i32),
    RefreshSnapshots,
    CancelRun,
    Undo(String, String, bool),
    DeleteBackup(String, String, bool, bool),
    Navigate(Screen),
    DismissError,
    DismissStartupNotice,
    SaveErrorDetails(String),
    LoadInstances,
    CancelInstancesLoad,
    SelectInstance(InstanceId),
    ChooseParent,
    BeginAddFolder,
    #[allow(dead_code)]
    PickedFolder(Option<PathBuf>),
    ConfirmAddFolder {
        name: String,
        loader: String,
        version: String,
    },
    CancelAddFolder,
    RemoveInstance(InstanceId),
    OpenMetadataConfirm(InstanceId),
    ConfirmMetadata {
        loader: String,
        version: String,
    },
    CancelMetadataConfirm,
    SelectTargetVersion(String),
    SetReleaseChannel(i32),
    SetIncludeSnapshots(bool),
    RefreshMods,
    CancelModsCheck,
    DismissFileErrors,
    AcceptModrinthHashNotice,
    CancelModrinthHashNotice,
    SelectAllUpdatableMods,
    SelectNoMods,
    UpdateSelected,
    MigrateModsToNewInstance,
    SelectMigrateSource(i32),
    RetryDetect,
    ToggleMod(String),
}

#[derive(Debug, Clone)]
enum OpKind {
    Delete(String, bool),
    Cancel,
    Snapshots,
    Execute,
    Plan,
    Instances,
    Versions,
    Detect(InstanceId),
    CheckModUpdates {
        instance_id: InstanceId,
        target_version: McVersion,
    },
}

struct ActiveOperation {
    kind: OpKind,
    rx: mpsc::Receiver<Event>,
}

struct WorkerState {
    engine: EngineHandle,
    #[cfg(test)]
    preserve_test_engine: bool,
    #[cfg(test)]
    auto_fetch_versions: bool,
    discover_fn: DiscoverFn,
    discovery_tx: mpsc::UnboundedSender<DiscoveryDone>,
    folder_pick_tx: mpsc::UnboundedSender<Option<PathBuf>>,
    sink: Arc<dyn UiSink>,
    active_receivers: HashMap<OpId, ActiveOperation>,
    planning: Option<OpId>,
    requested: Option<carryover_types::PlanRequest>,
    plan: Option<Plan>,
    review_revision: i32,
    review_mods: Vec<ModInfo>,
    plan_warnings: Vec<Warning>,
    executing: Option<OpId>,
    run_engine: Option<Arc<dyn Engine>>,
    run: Run,
    report: Option<Report>,
    listing: Option<OpId>,
    snapshot_refresh_pending: bool,
    protected: Option<String>,
    snapshots: Vec<SnapshotInfo>,
    dismissed_snapshot_notices: HashSet<String>,
    unclean_snapshot_id: Option<String>,
    startup_notice_snapshot_id: Option<String>,
    next_op_id: OpId,
    round_robin: usize,
    current_screen: Screen,
    errors: Vec<crate::errors::FriendlyError>,
    theme: preferences::Choice,
    store: Option<preferences::Store>,

    discovered_instances: Vec<Instance>,
    manual_instances: Vec<Instance>,
    missing_manual: HashSet<InstanceId>,
    confirmed_overrides: HashMap<InstanceId, (Loader, McVersion)>,
    removed_instance_ids: HashSet<InstanceId>,
    pending_add_folder: Option<PathBuf>,
    pending_confirm_instance: Option<InstanceId>,
    new_parent: Option<PathBuf>,
    picking_parent: bool,
    folder_picker_open: bool,
    latest_discovery_op: Option<OpId>,
    instances: Vec<Instance>,
    instances_loading: bool,
    instances_error: Option<crate::errors::FriendlyError>,
    latest_instances_op: Option<OpId>,
    current_instance_id: Option<InstanceId>,

    all_versions: Vec<MinecraftVersionInfo>,
    include_snapshots: bool,
    versions_offline_note: String,
    latest_versions_op: Option<OpId>,
    known_versions: Vec<McVersion>,
    release_channel: carryover_types::ReleaseChannel,
    selected_target_version: Option<McVersion>,
    mods: Vec<ModInfo>,
    checked_mods: HashSet<String>,
    mods_loading: bool,
    mods_error: Option<crate::errors::FriendlyError>,
    file_errors_dismissed: bool,
    latest_mods_op: Option<OpId>,
    mods_loaded_for: Option<(InstanceId, McVersion)>,
    modrinth_hash_notice_accepted: bool,
    hash_notice_open: bool,

    migrate_source_id: Option<InstanceId>,
    migrate_prefill_mods_only: bool,
    detected_categories: Vec<DetectedCategory>,
    detect_loading: bool,
    detect_error: Option<crate::errors::FriendlyError>,
    latest_detect_op: Option<OpId>,
    detect_loaded_for: Option<InstanceId>,
}

impl WorkerState {
    fn new(
        engine: EngineHandle,
        sink: Arc<dyn UiSink>,
        discover_fn: DiscoverFn,
        discovery_tx: mpsc::UnboundedSender<DiscoveryDone>,
        folder_pick_tx: mpsc::UnboundedSender<Option<PathBuf>>,
    ) -> Self {
        Self {
            engine,
            #[cfg(test)]
            preserve_test_engine: false,
            #[cfg(test)]
            auto_fetch_versions: false,
            discover_fn,
            discovery_tx,
            folder_pick_tx,
            sink,
            active_receivers: HashMap::new(),
            planning: None,
            requested: None,
            plan: None,
            review_revision: 0,
            review_mods: vec![],
            plan_warnings: Vec::new(),
            executing: None,
            run_engine: None,
            run: Run::default(),
            report: None,
            listing: None,
            snapshot_refresh_pending: false,
            protected: None,
            snapshots: Vec::new(),
            dismissed_snapshot_notices: HashSet::new(),
            unclean_snapshot_id: None,
            startup_notice_snapshot_id: None,
            next_op_id: 1,
            round_robin: 0,
            current_screen: Screen::Home,
            errors: Vec::new(),
            theme: preferences::Choice::System,
            store: None,
            discovered_instances: Vec::new(),
            manual_instances: Vec::new(),
            missing_manual: HashSet::new(),
            confirmed_overrides: HashMap::new(),
            removed_instance_ids: HashSet::new(),
            pending_add_folder: None,
            pending_confirm_instance: None,
            new_parent: None,
            picking_parent: false,
            folder_picker_open: false,
            latest_discovery_op: None,
            instances: Vec::new(),
            instances_loading: false,
            instances_error: None,
            latest_instances_op: None,
            current_instance_id: None,
            all_versions: Vec::new(),
            include_snapshots: false,
            versions_offline_note: String::new(),
            latest_versions_op: None,
            known_versions: Vec::new(),
            release_channel: Default::default(),
            selected_target_version: None,
            mods: Vec::new(),
            checked_mods: HashSet::new(),
            mods_loading: false,
            mods_error: None,
            file_errors_dismissed: false,
            latest_mods_op: None,
            mods_loaded_for: None,
            modrinth_hash_notice_accepted: false,
            hash_notice_open: false,
            migrate_source_id: None,
            migrate_prefill_mods_only: false,
            detected_categories: Vec::new(),
            detect_loading: false,
            detect_error: None,
            latest_detect_op: None,
            detect_loaded_for: None,
        }
    }

    fn submit(&mut self, kind: OpKind, command: EngineCommand) -> OpId {
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        let engine = Arc::clone(&*self.engine.read().unwrap());
        if matches!(kind, OpKind::Execute) {
            self.run_engine = Some(engine.clone());
        }
        let rx = engine.submit(command);
        self.active_receivers
            .insert(op_id, ActiveOperation { kind, rx });
        op_id
    }

    fn swap_engine(&mut self, new_engine: Arc<dyn Engine>) {
        if self.requested.is_some() {
            self.clear_review();
        }
        *self.engine.write().unwrap() = new_engine;
    }

    fn merge_real_instances(&self) -> Vec<Instance> {
        let mut merged = Vec::new();
        let mut seen = HashSet::new();
        for inst in self
            .manual_instances
            .iter()
            .filter(|inst| !self.missing_manual.contains(&inst.id))
            .chain(self.discovered_instances.iter())
        {
            if self.removed_instance_ids.contains(&inst.id) {
                continue;
            }
            if seen.insert(inst.id.clone()) {
                let mut adjusted = inst.clone();
                if let Some((loader, version)) = self.confirmed_overrides.get(&adjusted.id) {
                    adjusted.loader = *loader;
                    adjusted.version = version.clone();
                }
                merged.push(adjusted);
            }
        }
        merged
    }

    fn is_instance_unresolved(&self, inst: &Instance) -> bool {
        #[cfg(test)]
        if self.preserve_test_engine {
            return false;
        }
        inst.loader != Loader::Vanilla
            && (inst.loader == Loader::Unknown || inst.version.release == "unknown")
    }

    fn rebuild_real_engine(&mut self) -> Result<(), EngineError> {
        // Keep unavailable manual links for Home, outside the engine's registered roots.
        self.missing_manual = self
            .manual_instances
            .iter()
            .filter(|inst| !inst.root.is_dir())
            .map(|inst| inst.id.clone())
            .collect();
        let combined = self.merge_real_instances();
        let mut real = RealEngine::new(combined)?;
        if let Some(parent) = self.new_parent.as_ref().filter(|p| p.is_dir()) {
            real = real.with_new_instance_parent(parent.clone())
        }
        self.swap_engine(Arc::new(real));
        Ok(())
    }

    fn start_discovery(&mut self) {
        self.instances_loading = true;
        self.instances_error = None;
        self.latest_instances_op = None;
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        self.latest_discovery_op = Some(op_id);
        self.emit_instances();

        let discover = Arc::clone(&self.discover_fn);
        let tx = self.discovery_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || (discover)())
                .await
                .map_err(|e| format!("discovery task failed: {e}"));
            let _ = tx.send((op_id, result));
        });
    }

    fn handle_discovery_result(&mut self, op_id: OpId, result: Result<Vec<Instance>, String>) {
        if self.latest_discovery_op != Some(op_id) {
            return;
        }
        self.latest_discovery_op = None;
        match result {
            Ok(discovered) => {
                self.discovered_instances = discovered;
                match self.rebuild_real_engine() {
                    Ok(()) => {
                        let engine_op = self.submit(OpKind::Instances, EngineCommand::Instances);
                        self.latest_instances_op = Some(engine_op);
                    }
                    Err(err) => {
                        self.instances_loading = false;
                        self.instances_error = Some(crate::errors::map_engine_error(&err));
                        self.report_error(err);
                        self.emit_instances();
                    }
                }
            }
            Err(message) => {
                let err = EngineError::Failed(message);
                self.instances_loading = false;
                self.instances_error = Some(crate::errors::map_engine_error(&err));
                self.report_error(err);
                self.emit_instances();
            }
        }
        self.refresh_snapshots_if_ready();
    }

    fn refresh_snapshots_if_ready(&mut self) {
        if self.instances_loading || !std::mem::take(&mut self.snapshot_refresh_pending) {
            return;
        }
        let id = self.submit(OpKind::Snapshots, EngineCommand::ListSnapshots);
        self.listing = Some(id);
        self.snapshots.clear();
        self.sink.dispatch(UiUpdate::Listing(id));
    }

    fn clear_protection(&mut self) {
        self.protected = None;
        self.sink.dispatch(UiUpdate::Protected(String::new()));
    }

    fn current_instance(&self) -> Option<&Instance> {
        let current_id = self.current_instance_id.as_deref()?;
        self.instances.iter().find(|i| i.id == current_id)
    }

    fn current_instance_summary(&self) -> (bool, String, String) {
        match self.current_instance() {
            Some(inst) => (
                true,
                inst.name.clone(),
                format!(
                    "{} {} · {}",
                    format_loader(inst.loader),
                    inst.version.release,
                    format_launcher(inst.launcher)
                ),
            ),
            None => (false, String::new(), String::new()),
        }
    }

    fn build_instances_view(&self) -> InstancesView {
        let missing = self.manual_instances.iter().filter(|inst| {
            self.missing_manual.contains(&inst.id)
                && !self.instances.iter().any(|i| i.id == inst.id)
        });
        let items = self
            .instances
            .iter()
            .map(|i| (i, false))
            .chain(missing.map(|i| (i, true)))
            .map(|(inst, missing)| InstanceView {
                missing,
                id: inst.id.clone(),
                name: inst.name.clone(),
                version: inst.version.release.clone(),
                loader: format_loader(inst.loader).to_owned(),
                launcher: format_launcher(inst.launcher).to_owned(),
                selected: self.current_instance_id.as_deref() == Some(inst.id.as_str()),
                removable: true,
                unresolved_metadata: !missing && self.is_instance_unresolved(inst),
            })
            .collect();

        let (has_current, current_name, current_meta) = self.current_instance_summary();

        InstancesView {
            items,
            loading: self.instances_loading,
            error: self.instances_error.as_ref().map(|e| e.summary.clone()),
            error_details: self.instances_error.as_ref().map(|e| e.details.clone()),
            has_current,
            current_name,
            current_meta,
        }
    }

    fn update_request(&self) -> Option<carryover_types::PlanRequest> {
        use carryover_types::{ConflictPolicy, Destination, ModSelection, PlanRequest};
        if self.mods_loading || self.mods_error.is_some() || !self.modrinth_hash_notice_accepted {
            return None;
        }
        let inst = self.current_instance()?;
        let target = self.selected_target_version.clone()?;
        if target.release != inst.version.release
            || self.mods_loaded_for.as_ref() != Some(&(inst.id.clone(), target.clone()))
            || self.is_instance_unresolved(inst)
            || matches!(inst.loader, Loader::Vanilla | Loader::Unknown)
        {
            return None;
        }
        let selected: Vec<_> = self
            .mods
            .iter()
            .filter(|m| {
                self.checked_mods.contains(&mod_key(m))
                    && matches!(m.status, UpdateStatus::Available { .. })
            })
            .filter_map(|m| {
                Some(ModSelection {
                    file_name: m.file_name.clone(),
                    project_id: m.project_id.clone().filter(|s| !s.is_empty())?,
                })
            })
            .collect();
        (!selected.is_empty()).then(|| PlanRequest {
            release_channel: self.release_channel,
            server_remap: Default::default(),
            from: inst.id.clone(),
            to: Destination::Existing(inst.id.clone()),
            include: vec![Category::Mods],
            target_version: Some(target),
            mod_selection: Some(selected),
            conflict_policy: ConflictPolicy::Overwrite,
        })
    }
    fn build_mods_view(&self) -> ModsView {
        let (has_current_instance, current_instance_name, current_instance_meta) =
            self.current_instance_summary();
        let (current_instance_id, current_instance_unresolved) = match self.current_instance() {
            Some(inst) => (inst.id.clone(), self.is_instance_unresolved(inst)),
            None => (String::new(), false),
        };

        let target_versions = self
            .known_versions
            .iter()
            .map(|v| v.release.clone())
            .collect();
        let target_version = self
            .selected_target_version
            .as_ref()
            .map(|v| v.release.clone())
            .unwrap_or_default();

        let instance_loader = self.current_instance().map(|inst| inst.loader);
        let rows: Vec<ModRowView> = self
            .mods
            .iter()
            .map(|m| {
                let unreadable = matches!(m.status, UpdateStatus::Unreadable { .. });
                let (status_text, status_kind, status_tooltip, alternatives) =
                    format_mod_status_view(m, instance_loader);
                ModRowView {
                    id: mod_key(m),
                    info: m.clone(),
                    status_text,
                    status_kind,
                    status_tooltip,
                    alternatives,
                    checked: self.checked_mods.contains(&mod_key(m)),
                    unreadable,
                }
            })
            .collect();

        let file_errors_summary = if !self.file_errors_dismissed {
            let bad_files: Vec<&str> = self
                .mods
                .iter()
                .filter(|m| matches!(m.status, UpdateStatus::Unreadable { .. }))
                .map(|m| m.file_name.as_str())
                .collect();
            if bad_files.is_empty() {
                String::new()
            } else {
                format!(
                    "Could not read {} mod file(s): {}",
                    bad_files.len(),
                    bad_files.join(", ")
                )
            }
        } else {
            String::new()
        };

        let summary_line = format_mods_summary(&self.mods);
        let selected_count = rows.iter().filter(|r| r.checked).count() as i32;
        let updatable_count = self
            .mods
            .iter()
            .filter(|m| matches!(m.status, UpdateStatus::Available { .. }))
            .count() as i32;

        let target_differs = self
            .current_instance()
            .zip(self.selected_target_version.as_ref())
            .is_some_and(|(inst, target)| target.release != inst.version.release);

        ModsView {
            release_channel: self.release_channel as i32,
            has_current_instance,
            current_instance_unresolved,
            current_instance_id,
            current_instance_name,
            current_instance_meta,
            target_versions,
            target_version,
            include_snapshots: self.include_snapshots,
            versions_offline_note: self.versions_offline_note.clone(),
            has_alternatives: rows.iter().any(|row| !row.alternatives.trim().is_empty()),
            rows,
            loading: self.mods_loading,
            error: self.mods_error.as_ref().map(|e| e.summary.clone()),
            error_details: self.mods_error.as_ref().map(|e| e.details.clone()),
            file_errors_summary,
            summary_line,
            hash_notice_open: self.hash_notice_open,
            selected_count,
            can_update: self.update_request().is_some(),
            target_differs,
            updatable_count,
        }
    }

    fn emit_instances(&self) {
        self.sink
            .dispatch(UiUpdate::Instances(self.build_instances_view()));
    }

    fn emit_mods(&self) {
        self.sink.dispatch(UiUpdate::Mods(self.build_mods_view()));
    }

    fn current_migrate_source_index(&self) -> Option<i32> {
        let id = self.migrate_source_id.as_deref()?;
        self.instances
            .iter()
            .position(|i| i.id == id)
            .map(|idx| idx as i32)
    }

    pub(super) fn emit_migrate_detect(&self) {
        self.sink
            .dispatch(UiUpdate::MigrateDetect(MigrateDetectView {
                source_index: self.current_migrate_source_index(),
                loading: self.detect_loading,
                error: self.detect_error.as_ref().map(|e| e.summary.clone()),
                error_details: self.detect_error.as_ref().map(|e| e.details.clone()),
                categories: self.detected_categories.clone(),
                mods_only_default: self.migrate_prefill_mods_only,
            }));
    }

    fn start_detect(&mut self, instance_id: &str) {
        self.migrate_source_id = Some(instance_id.to_owned());
        self.detect_loading = true;
        self.detect_error = None;
        self.detected_categories.clear();
        self.detect_loaded_for = None;
        let op_id = self.submit(
            OpKind::Detect(instance_id.to_owned()),
            EngineCommand::Detect {
                instance: instance_id.to_owned(),
            },
        );
        self.latest_detect_op = Some(op_id);
        self.emit_migrate_detect();
    }

    fn ensure_migrate_source_and_detect(&mut self) {
        if let Some(existing) = self.migrate_source_id.as_deref() {
            if !self.instances.iter().any(|i| i.id == existing) {
                self.migrate_source_id = None;
            }
        }
        if self.migrate_source_id.is_none() {
            self.migrate_source_id = self
                .current_instance_id
                .clone()
                .filter(|id| self.instances.iter().any(|i| &i.id == id))
                .or_else(|| self.instances.first().map(|i| i.id.clone()));
        }
        if let Some(id) = self.migrate_source_id.clone() {
            if self.detect_loaded_for.as_deref() != Some(id.as_str())
                && self.latest_detect_op.is_none()
            {
                self.start_detect(&id);
            }
        } else {
            self.detected_categories.clear();
            self.detect_loaded_for = None;
            self.detect_loading = false;
            self.detect_error = None;
            self.emit_migrate_detect();
        }
    }

    fn start_versions_load(&mut self) {
        #[cfg(test)]
        if !self.auto_fetch_versions {
            return;
        }
        let op_id = self.submit(OpKind::Versions, EngineCommand::ListMinecraftVersions);
        self.latest_versions_op = Some(op_id);
    }

    fn refresh_visible_versions(&mut self) {
        let source = if !self.all_versions.is_empty() {
            self.all_versions.clone()
        } else {
            instance_versions(&self.instances)
        };
        let mut versions: Vec<McVersion> = source
            .into_iter()
            .filter(|v| self.include_snapshots || v.kind == VersionKind::Release)
            .map(|v| v.version)
            .collect();
        if let Some(inst) = self.current_instance() {
            if !inst.version.release.is_empty()
                && !inst.version.release.eq_ignore_ascii_case("unknown")
                && !versions.iter().any(|v| v.release == inst.version.release)
            {
                versions.insert(0, inst.version.clone());
            }
        }
        self.known_versions = versions;
        if let Some(selected) = &self.selected_target_version {
            if !self
                .known_versions
                .iter()
                .any(|v| v.release == selected.release)
            {
                self.selected_target_version = self
                    .current_instance()
                    .and_then(|i| {
                        (!i.version.release.eq_ignore_ascii_case("unknown"))
                            .then(|| i.version.clone())
                    })
                    .or_else(|| self.known_versions.first().cloned());
            }
        }
    }

    fn resolve_target_version(&self, release: &str) -> McVersion {
        self.known_versions
            .iter()
            .find(|v| v.release == release)
            .cloned()
            .unwrap_or_else(|| McVersion {
                release: release.to_owned(),
                data_version: None,
            })
    }

    fn start_mod_check(&mut self) {
        let Some(inst) = self.current_instance().cloned() else {
            return;
        };
        if inst.loader == Loader::Vanilla || self.is_instance_unresolved(&inst) {
            self.mods_loading = false;
            self.mods_error = None;
            self.hash_notice_open = false;
            self.emit_mods();
            return;
        }
        if !self.modrinth_hash_notice_accepted {
            self.hash_notice_open = true;
            self.mods_loading = false;
            self.emit_mods();
            return;
        }
        let target = self
            .selected_target_version
            .clone()
            .unwrap_or_else(|| inst.version.clone());
        self.selected_target_version = Some(target.clone());
        self.hash_notice_open = false;
        self.mods_loading = true;
        self.mods_error = None;
        self.file_errors_dismissed = false;

        let op_id = self.submit(
            OpKind::CheckModUpdates {
                instance_id: inst.id.clone(),
                target_version: target.clone(),
            },
            EngineCommand::CheckModUpdates {
                release_channel: self.release_channel,
                kind: Default::default(),
                instance: inst.id,
                target_version: target,
            },
        );
        self.latest_mods_op = Some(op_id);
        self.emit_mods();
    }

    fn emit_add_folder_dialog(
        &self,
        open: bool,
        folder_label: String,
        default_name: String,
        error: Option<String>,
    ) {
        self.sink
            .dispatch(UiUpdate::AddFolderDialog(AddFolderDialogView {
                open,
                folder_label,
                default_name,
                error,
            }));
    }

    fn close_add_folder_dialog(&mut self) {
        self.pending_add_folder = None;
        self.emit_add_folder_dialog(false, String::new(), String::new(), None);
    }

    fn emit_parent(&self) {
        self.sink.dispatch(UiUpdate::Parent(
            self.new_parent
                .as_deref()
                .map(review::path)
                .unwrap_or_default(),
            self.new_parent.as_ref().is_some_and(|p| p.is_dir()),
        ));
    }
    fn handle_picked_folder(&mut self, picked: Option<PathBuf>) {
        self.folder_picker_open = false;
        if std::mem::take(&mut self.picking_parent) {
            if let Some(path) = picked {
                if !path.is_dir()
                    || self.executing.is_some()
                    || self.planning.is_some()
                    || self.plan.is_some()
                {
                    self.report_error(EngineError::Failed(
                        "Choose an existing dedicated directory after closing any active plan."
                            .into(),
                    ));
                    return;
                }
                let previous = self.new_parent.replace(path);
                #[cfg(test)]
                let rebuild = !self.preserve_test_engine;
                #[cfg(not(test))]
                let rebuild = true;
                if rebuild {
                    if let Err(err) = self.rebuild_real_engine() {
                        self.new_parent = previous;
                        self.report_error(err);
                        return;
                    }
                    self.handle_command(ControllerCommand::RefreshSnapshots);
                }
                self.emit_parent();
                self.save_preferences();
            }
            return;
        }
        let Some(path) = picked else {
            return;
        };
        if !path.join("mods").is_dir() {
            self.report_error(EngineError::Failed(
                "Selected folder has no 'mods' subfolder. Choose the folder that CONTAINS the mods folder (for a Prism instance, its .minecraft folder).".into(),
            ));
            return;
        }
        let default_name = folder_display_label(&path);
        self.pending_add_folder = Some(path);
        self.emit_add_folder_dialog(true, default_name.clone(), default_name, None);
    }

    fn confirm_add_folder(&mut self, name: String, loader: String, version: String) {
        let Some(path) = self.pending_add_folder.clone() else {
            return;
        };
        let folder_label = folder_display_label(&path);
        let trimmed_name = name.trim();
        let trimmed_version = version.trim();
        if trimmed_name.is_empty()
            || trimmed_version.is_empty()
            || trimmed_version.eq_ignore_ascii_case("unknown")
        {
            self.emit_add_folder_dialog(
                true,
                folder_label,
                name,
                Some("Display name and Minecraft version are required.".into()),
            );
            return;
        }
        if !path.join("mods").is_dir() {
            let msg = "Selected folder does not contain a 'mods' subfolder.".to_owned();
            self.report_error(EngineError::Failed(msg.clone()));
            self.emit_add_folder_dialog(true, folder_label, name, Some(msg));
            return;
        }
        let Some(parsed_loader) = parse_mod_loader(&loader) else {
            self.emit_add_folder_dialog(
                true,
                folder_label,
                name,
                Some("Choose Fabric, Quilt, Forge, or NeoForge.".into()),
            );
            return;
        };
        let Some(mut inst) = launchers::folder_with(
            &path,
            launchers::Detected {
                loader: Some(parsed_loader),
                version: Some(trimmed_version.to_owned()),
            },
        ) else {
            let msg = "Selected folder does not contain a 'mods' subfolder.".to_owned();
            self.report_error(EngineError::Failed(msg.clone()));
            self.emit_add_folder_dialog(true, folder_label, name, Some(msg));
            return;
        };
        inst.name = trimmed_name.to_owned();
        let inst_id = inst.id.clone();
        self.confirmed_overrides
            .insert(inst_id.clone(), (parsed_loader, inst.version.clone()));
        self.removed_instance_ids.remove(&inst_id);
        self.manual_instances.retain(|i| i.id != inst_id);
        self.manual_instances.push(inst);
        self.save_preferences();
        self.close_add_folder_dialog();

        #[cfg(test)]
        let rebuild = !self.preserve_test_engine;
        #[cfg(not(test))]
        let rebuild = true;
        if rebuild {
            match self.rebuild_real_engine() {
                Ok(()) => {
                    self.instances_loading = true;
                    self.instances_error = None;
                    let op_id = self.submit(OpKind::Instances, EngineCommand::Instances);
                    self.latest_instances_op = Some(op_id);
                    self.emit_instances();
                }
                Err(err) => self.report_error(err),
            }
        }
    }

    fn remove_instance(&mut self, id: &str) {
        self.manual_instances.retain(|i| i.id != id);
        self.discovered_instances.retain(|i| i.id != id);
        self.removed_instance_ids.insert(id.to_owned());
        self.confirmed_overrides.remove(id);
        self.save_preferences();

        if self.current_instance_id.as_deref() == Some(id) {
            self.current_instance_id = None;
            self.selected_target_version = None;
            self.mods.clear();
            self.checked_mods.clear();
            self.mods_loading = false;
            self.mods_error = None;
            self.latest_mods_op = None;
            self.mods_loaded_for = None;
            self.emit_mods();
        }

        match self.rebuild_real_engine() {
            Ok(()) => {
                self.instances_loading = true;
                self.instances_error = None;
                let op_id = self.submit(OpKind::Instances, EngineCommand::Instances);
                self.latest_instances_op = Some(op_id);
                self.emit_instances();
            }
            Err(err) => self.report_error(err),
        }
    }

    fn emit_confirm_metadata_dialog(
        &self,
        open: bool,
        instance_name: String,
        default_loader: String,
        default_version: String,
        error: Option<String>,
    ) {
        self.sink
            .dispatch(UiUpdate::ConfirmMetadataDialog(ConfirmMetadataDialogView {
                open,
                instance_name,
                default_loader,
                default_version,
                error,
            }));
    }

    fn open_metadata_confirm(&mut self, id: &str) {
        let Some(inst) = self.instances.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        self.pending_confirm_instance = Some(inst.id);
        let default_loader = if inst.loader == Loader::Unknown {
            "Fabric".to_owned()
        } else {
            format_loader(inst.loader).to_owned()
        };
        let default_version = if inst.version.release == "unknown" {
            String::new()
        } else {
            inst.version.release
        };
        self.emit_confirm_metadata_dialog(true, inst.name, default_loader, default_version, None);
    }

    fn close_metadata_confirm(&mut self) {
        self.pending_confirm_instance = None;
        self.emit_confirm_metadata_dialog(
            false,
            String::new(),
            "Fabric".into(),
            String::new(),
            None,
        );
    }

    fn confirm_metadata(&mut self, loader: String, version: String) {
        let Some(id) = self.pending_confirm_instance.clone() else {
            return;
        };
        let instance_name = self
            .instances
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.name.clone())
            .unwrap_or_default();
        let trimmed_version = version.trim();
        if trimmed_version.is_empty() || trimmed_version.eq_ignore_ascii_case("unknown") {
            self.emit_confirm_metadata_dialog(
                true,
                instance_name,
                loader,
                version,
                Some("Enter a valid Minecraft version (e.g. 1.20.1).".into()),
            );
            return;
        }
        let Some(parsed_loader) = parse_mod_loader(&loader) else {
            self.emit_confirm_metadata_dialog(
                true,
                instance_name,
                loader,
                version,
                Some("Choose Fabric, Quilt, Forge, or NeoForge.".into()),
            );
            return;
        };
        let confirmed_version = McVersion {
            release: trimmed_version.to_owned(),
            data_version: None,
        };
        self.confirmed_overrides
            .insert(id.clone(), (parsed_loader, confirmed_version.clone()));
        for list in [&mut self.manual_instances, &mut self.discovered_instances] {
            if let Some(inst) = list.iter_mut().find(|i| i.id == id) {
                inst.loader = parsed_loader;
                inst.version = confirmed_version.clone();
            }
        }
        if let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) {
            inst.loader = parsed_loader;
            inst.version = confirmed_version.clone();
        }
        if self.current_instance_id.as_deref() == Some(id.as_str()) {
            self.selected_target_version = Some(confirmed_version);
            self.mods_loaded_for = None;
        }
        self.save_preferences();
        self.close_metadata_confirm();

        match self.rebuild_real_engine() {
            Ok(()) => {
                self.instances_loading = true;
                self.instances_error = None;
                let op_id = self.submit(OpKind::Instances, EngineCommand::Instances);
                self.latest_instances_op = Some(op_id);
                self.emit_instances();
                if self.current_screen == Screen::Mods
                    && self.current_instance_id.as_deref() == Some(id.as_str())
                {
                    self.start_mod_check();
                } else {
                    self.emit_mods();
                }
            }
            Err(err) => self.report_error(err),
        }
    }

    fn real_path(&self, p: &Plan) -> Option<PathBuf> {
        if p.request.include.is_empty() || self.requested.as_ref() != Some(&p.request) {
            return None;
        }
        if matches!(&p.request.to, carryover_types::Destination::Existing(id) if id == &p.request.from)
            && p.request.include != [Category::Mods]
        {
            return None;
        }
        if let carryover_types::Destination::Existing(id) = &p.request.to {
            return self
                .instances
                .iter()
                .find(|i| i.id == *id && i.root.is_absolute())
                .map(|i| i.root.clone());
        }
        if let carryover_types::Destination::NewInstance { name, launcher, .. } = &p.request.to {
            let parent = self
                .new_parent
                .as_ref()
                .filter(|p| p.is_absolute() && p.is_dir())?;
            let mut path = parent.join(name);
            if *launcher == Launcher::Prism {
                path.push(".minecraft")
            }
            return Some(path);
        }
        None
    }
    fn emit_review(&self) {
        let view = self.plan.as_ref().map(|p| {
            let mut view =
                review::build(p, &self.plan_warnings, &self.instances, &self.review_mods);
            view.revision = self.review_revision;
            if let Some(path) = self.real_path(p) {
                view.root = review::path(&path)
            }
            Box::new(view)
        });
        self.sink.dispatch(UiUpdate::Review(view));
    }

    fn clear_review(&mut self) {
        self.requested = None;
        self.plan = None;
        self.review_mods.clear();
        self.plan_warnings.clear();
        self.emit_review();
    }

    fn show_progress(&mut self) {
        self.sink.dispatch(UiUpdate::Progress(self.run.view()));
        self.current_screen = Screen::Progress;
        self.sink
            .dispatch(UiUpdate::ScreenChanged(Screen::Progress));
    }

    fn send_cancel(&mut self) {
        if let Some(engine) = &self.run_engine {
            // Wait for Started if the user cancelled immediately after submission.
            if let Some(operation_id) = self.run.operation.clone() {
                let rx = engine.submit(EngineCommand::Cancel { operation_id });
                self.active_receivers.insert(
                    self.next_op_id,
                    ActiveOperation {
                        kind: OpKind::Cancel,
                        rx,
                    },
                );
                self.next_op_id += 1;
            }
        } else if let Some(op) = self
            .executing
            .and_then(|id| self.active_receivers.get_mut(&id))
        {
            op.rx.close();
        }
    }
    fn finish_run(&mut self, message: &str) {
        self.executing = None;
        self.run_engine = None;
        let view = result::build(&self.run, self.report.as_ref(), message);
        self.sink.dispatch(UiUpdate::Result(Box::new(view)));
        self.sink.dispatch(UiUpdate::Executing(false));
        if self.report.is_some() {
            self.handle_command(ControllerCommand::RefreshSnapshots);
        }
        self.run.finish(message);
        self.show_progress();
    }

    fn handle_command(&mut self, cmd: ControllerCommand) {
        if self
            .active_receivers
            .values()
            .any(|op| matches!(op.kind, OpKind::Delete(..)))
            && matches!(
                cmd,
                ControllerCommand::DeleteBackup(..)
                    | ControllerCommand::Undo(..)
                    | ControllerCommand::Execute(..)
                    | ControllerCommand::ResetSettings
            )
        {
            self.report_error(EngineError::Failed(
                "Wait for backup removal to finish.".into(),
            ));
            return;
        }
        if matches!(
            cmd,
            ControllerCommand::Navigate(_) | ControllerCommand::RefreshSnapshots
        ) {
            self.clear_protection()
        }

        if self.executing.is_some() && matches!(cmd, ControllerCommand::ResetSettings) {
            self.report_error(EngineError::Failed(
                "Wait for this run to finish before resetting settings.".into(),
            ));
            return;
        }
        match cmd {
            ControllerCommand::EditMigration => {
                if self.planning.is_none() {
                    self.clear_review();
                }
            }
            ControllerCommand::ToggleAction(id) => {
                if let Some(plan) = self.plan.as_mut() {
                    review::toggle(plan, &id);
                    self.review_revision += 1;
                    self.emit_review();
                }
            }
            ControllerCommand::RefreshSnapshots => {
                self.snapshot_refresh_pending = true;
                if self.instances_loading {
                    // Ignore results from the old registry while discovery is in progress.
                    self.listing = None;
                }
                self.refresh_snapshots_if_ready();
            }
            ControllerCommand::DeleteBackup(id, confirmed_path, force, closed) => {
                if !closed
                    || self.instances_loading
                    || self.executing.is_some()
                    || self.planning.is_some()
                    || id.is_empty()
                {
                    return;
                }
                let Some(snap) = self.snapshots.iter().find(|s| s.id == id) else {
                    return;
                };
                let Some(resolved_path) =
                    crate::backups::snapshot_path(snap, &self.instances).map(review::path)
                else {
                    self.report_error(EngineError::Failed(BACKUP_DESTINATION_UNAVAILABLE.into()));
                    return;
                };
                if resolved_path != confirmed_path {
                    self.report_error(EngineError::Failed(BACKUP_DESTINATION_CHANGED.into()));
                    return;
                }
                if force && self.protected.as_ref() != Some(&id) {
                    return;
                }
                self.clear_protection();
                self.submit(
                    OpKind::Delete(id.clone(), force),
                    EngineCommand::DeleteSnapshot {
                        snapshot_id: id,
                        force,
                    },
                );
            }
            ControllerCommand::Undo(id, confirmed_path, closed) => {
                if !closed
                    || self.instances_loading
                    || self.executing.is_some()
                    || self.planning.is_some()
                    || id.is_empty()
                {
                    return;
                }
                let Some(snap) = self.snapshots.iter().find(|s| s.id == id && s.can_undo) else {
                    return;
                };
                let Some(dest_path) =
                    crate::backups::snapshot_path(snap, &self.instances).map(review::path)
                else {
                    self.report_error(EngineError::Failed(BACKUP_DESTINATION_UNAVAILABLE.into()));
                    return;
                };
                if dest_path != confirmed_path {
                    self.report_error(EngineError::Failed(BACKUP_DESTINATION_CHANGED.into()));
                    return;
                }
                self.report = None;
                self.run = Run::restore(&id);
                self.executing =
                    Some(self.submit(OpKind::Execute, EngineCommand::Undo { snapshot_id: id }));
                self.sink.dispatch(UiUpdate::Executing(true));
                self.show_progress();
            }
            ControllerCommand::CancelRun => {
                if self.executing.is_some() && !self.run.cancelled {
                    self.run.cancelled = true;
                    self.send_cancel();
                    self.show_progress();
                }
            }
            ControllerCommand::Execute(continue_on_error, closed, gate_revision) => {
                #[cfg(test)]
                let require_real_path = !self.preserve_test_engine;
                #[cfg(not(test))]
                let require_real_path = true;
                if !closed
                    || gate_revision != self.review_revision
                    || (require_real_path
                        && !self
                            .plan
                            .as_ref()
                            .is_some_and(|p| self.real_path(p).is_some()))
                {
                    return;
                }
                if self.planning.is_some() || self.executing.is_some() {
                    return;
                }
                if self.plan.as_ref().is_some_and(|p| !review::valid(p)) {
                    self.report_error(EngineError::Failed(review::UNSAFE.into()));
                    return;
                }
                if !self.plan.as_ref().is_some_and(|p| {
                    p.actions
                        .iter()
                        .any(|a| a.selected && a.kind != ActionKind::Skip)
                }) {
                    return;
                }
                if let Some(plan) = self.plan.take() {
                    self.run = Run::migration(&plan);
                    self.report = None;
                    self.executing = Some(self.submit(
                        OpKind::Execute,
                        EngineCommand::Execute {
                            plan,
                            continue_on_error,
                        },
                    ));
                    self.sink.dispatch(UiUpdate::Executing(true));
                    self.show_progress();
                    self.clear_review();
                }
            }
            ControllerCommand::Plan(draft, include, remap_rows) => {
                #[cfg(test)]
                let enforce_real_checks = !self.preserve_test_engine;
                #[cfg(not(test))]
                let enforce_real_checks = true;
                if self.planning.is_some() || self.executing.is_some() || self.plan.is_some() {
                    return;
                }
                match migration::request(
                    draft,
                    include,
                    &self.instances,
                    &self.known_versions,
                    &remap_rows,
                ) {
                    Ok(mut request) => {
                        request.release_channel = self.release_channel;
                        if enforce_real_checks {
                            if matches!(
                                request.to,
                                carryover_types::Destination::NewInstance { .. }
                            ) && !self.new_parent.as_ref().is_some_and(|p| p.is_dir())
                            {
                                self.emit_parent();
                                self.report_error(EngineError::Failed(
                                    "Choose an existing folder for new instances in Settings."
                                        .into(),
                                ));
                                return;
                            }
                            if request.include.contains(&Category::Mods) {
                                if !self.modrinth_hash_notice_accepted {
                                    self.report_error(EngineError::Failed("First check for updates on Mods to review the Modrinth hash notice.".into()));
                                    return;
                                }
                                if !self.instances.iter().any(|i| {
                                    i.id == request.from
                                        && !self.is_instance_unresolved(i)
                                        && !matches!(i.loader, Loader::Unknown | Loader::Vanilla)
                                }) {
                                    self.report_error(EngineError::Failed("Choose a source with a confirmed mod loader and Minecraft version.".into()));
                                    return;
                                }
                            }
                            self.requested = Some(request.clone());
                        }
                        self.review_mods.clear();
                        self.plan_warnings.clear();
                        self.planning =
                            Some(self.submit(OpKind::Plan, EngineCommand::Plan(request)));
                        self.sink.dispatch(UiUpdate::Planning(true));
                    }
                    Err(err) => self.report_error(err),
                }
            }
            ControllerCommand::Navigate(screen) => {
                self.current_screen = screen;
                self.sink.dispatch(UiUpdate::ScreenChanged(screen));
                if screen == Screen::Backups {
                    self.handle_command(ControllerCommand::RefreshSnapshots);
                }
                if screen == Screen::Migrate && self.plan.is_none() {
                    self.ensure_migrate_source_and_detect();
                }
                if screen == Screen::Mods {
                    if let (Some(inst), Some(target)) = (
                        self.current_instance(),
                        self.selected_target_version.as_ref(),
                    ) {
                        let expected = (inst.id.clone(), target.clone());
                        if self.mods_loaded_for.as_ref() != Some(&expected)
                            && self.latest_mods_op.is_none()
                        {
                            self.start_mod_check();
                        }
                    }
                }
            }
            ControllerCommand::SetTheme(index) => {
                self.theme = match index {
                    0 => preferences::Choice::System,
                    1 => preferences::Choice::Light,
                    2 => preferences::Choice::Dark,
                    _ => return,
                };
                self.save_preferences();
            }
            ControllerCommand::ResetSettings => self.reset_preferences(),
            ControllerCommand::DismissError => {
                self.errors.pop();
                self.dispatch_current_error();
            }
            ControllerCommand::DismissStartupNotice => {
                if let Some(id) = self.startup_notice_snapshot_id.take() {
                    self.dismissed_snapshot_notices.insert(id);
                    self.emit_startup_notice();
                    self.save_preferences();
                }
            }
            ControllerCommand::SaveErrorDetails(details) => {
                let redacted = crate::errors::redact_home(&details);
                let sink = Arc::clone(&self.sink);
                tokio::spawn(async move {
                    let Some(handle) = rfd::AsyncFileDialog::new()
                        .set_title("Save error details")
                        .set_file_name("carryover-error-details.txt")
                        .save_file()
                        .await
                    else {
                        return;
                    };
                    let path = handle.path().to_path_buf();
                    match tokio::task::spawn_blocking(move || std::fs::write(&path, redacted)).await
                    {
                        Ok(Ok(())) => sink.dispatch(UiUpdate::Notice("Error details saved.")),
                        Ok(Err(err)) => {
                            let details = crate::errors::redact_home(&err.to_string());
                            sink.dispatch(UiUpdate::Error(Some(
                                "Could not save error details.".into(),
                            )));
                            sink.dispatch(UiUpdate::ErrorDetails(Some(details)));
                        }
                        Err(err) => {
                            let details = crate::errors::redact_home(&err.to_string());
                            sink.dispatch(UiUpdate::Error(Some(
                                "Could not save error details.".into(),
                            )));
                            sink.dispatch(UiUpdate::ErrorDetails(Some(details)));
                        }
                    }
                });
            }
            ControllerCommand::LoadInstances => {
                #[cfg(test)]
                if self.preserve_test_engine {
                    self.instances_loading = true;
                    self.instances_error = None;
                    let op_id = self.submit(OpKind::Instances, EngineCommand::Instances);
                    self.latest_instances_op = Some(op_id);
                    self.emit_instances();
                    return;
                }
                self.removed_instance_ids.clear();
                self.start_discovery();
            }
            ControllerCommand::CancelInstancesLoad => {
                let cancelled_discovery = self.latest_discovery_op.take().is_some();
                // Dismiss the current read from the screen. Its stream still drains.
                let cancelled_engine = self.latest_instances_op.take().is_some();
                if cancelled_discovery || cancelled_engine {
                    self.instances_loading = false;
                    self.emit_instances();
                    self.refresh_snapshots_if_ready();
                }
            }
            ControllerCommand::SelectInstance(id) => {
                let Some(inst) = self.instances.iter().find(|i| i.id == id).cloned() else {
                    return;
                };
                self.current_instance_id = Some(inst.id.clone());
                self.selected_target_version = if inst.version.release == "unknown" {
                    None
                } else {
                    Some(inst.version.clone())
                };
                self.mods.clear();
                self.checked_mods.clear();
                self.mods_error = None;
                self.mods_loaded_for = None;
                self.latest_mods_op = None;
                self.hash_notice_open = false;
                self.refresh_visible_versions();
                self.emit_instances();
                if self.is_instance_unresolved(&inst) {
                    self.emit_mods();
                    self.open_metadata_confirm(&inst.id);
                } else if self.modrinth_hash_notice_accepted || self.current_screen == Screen::Mods
                {
                    self.start_mod_check();
                } else {
                    self.emit_mods();
                }
            }
            ControllerCommand::ChooseParent | ControllerCommand::BeginAddFolder => {
                let parent = matches!(cmd, ControllerCommand::ChooseParent);
                if self.folder_picker_open {
                    return;
                }
                self.picking_parent = parent;
                self.folder_picker_open = true;
                let tx = self.folder_pick_tx.clone();
                tokio::spawn(async move {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title(if parent {
                            "Choose a dedicated folder for new instances"
                        } else {
                            "Choose Minecraft game folder"
                        })
                        .pick_folder()
                        .await
                        .map(|handle| handle.path().to_path_buf());
                    let _ = tx.send(picked);
                });
            }
            ControllerCommand::PickedFolder(picked) => {
                self.handle_picked_folder(picked);
            }
            ControllerCommand::ConfirmAddFolder {
                name,
                loader,
                version,
            } => {
                self.confirm_add_folder(name, loader, version);
            }
            ControllerCommand::CancelAddFolder => {
                self.close_add_folder_dialog();
            }
            ControllerCommand::RemoveInstance(id) => {
                self.remove_instance(&id);
            }
            ControllerCommand::OpenMetadataConfirm(id) => {
                self.open_metadata_confirm(&id);
            }
            ControllerCommand::ConfirmMetadata { loader, version } => {
                self.confirm_metadata(loader, version);
            }
            ControllerCommand::CancelMetadataConfirm => {
                self.close_metadata_confirm();
            }
            ControllerCommand::SelectTargetVersion(release) => {
                if self.current_instance_id.is_none() {
                    return;
                }
                let version = self.resolve_target_version(&release);
                self.selected_target_version = Some(version);
                self.start_mod_check();
            }
            ControllerCommand::SetReleaseChannel(index) => {
                let channel = match index {
                    0 => carryover_types::ReleaseChannel::Release,
                    1 => carryover_types::ReleaseChannel::Beta,
                    2 => carryover_types::ReleaseChannel::Alpha,
                    _ => return,
                };
                if channel != self.release_channel {
                    self.release_channel = channel;
                    self.mods_loaded_for = None;
                    self.mods.clear();
                    self.checked_mods.clear();
                    self.save_preferences();
                    self.start_mod_check();
                    self.emit_mods();
                }
            }
            ControllerCommand::SetIncludeSnapshots(include) => {
                if self.include_snapshots == include {
                    return;
                }
                let prev = self.selected_target_version.clone();
                self.include_snapshots = include;
                self.refresh_visible_versions();
                if self.selected_target_version != prev && self.current_instance().is_some() {
                    self.start_mod_check();
                } else {
                    self.emit_mods();
                }
            }
            ControllerCommand::RefreshMods => {
                self.start_mod_check();
            }
            ControllerCommand::CancelModsCheck => {
                if self.latest_mods_op.take().is_some() {
                    self.mods_loading = false;
                    self.emit_mods();
                }
            }
            ControllerCommand::DismissFileErrors => {
                self.file_errors_dismissed = true;
                self.emit_mods();
            }
            ControllerCommand::AcceptModrinthHashNotice => {
                self.modrinth_hash_notice_accepted = true;
                self.save_preferences();
                self.hash_notice_open = false;
                self.start_mod_check();
            }
            ControllerCommand::CancelModrinthHashNotice => {
                self.hash_notice_open = false;
                self.emit_mods();
            }
            ControllerCommand::SelectAllUpdatableMods => {
                self.checked_mods = self
                    .mods
                    .iter()
                    .filter(|m| matches!(m.status, UpdateStatus::Available { .. }))
                    .map(mod_key)
                    .collect();
                self.emit_mods();
            }
            ControllerCommand::SelectNoMods => {
                self.checked_mods.clear();
                self.emit_mods();
            }
            ControllerCommand::UpdateSelected => {
                if self.planning.is_none() && self.executing.is_none() && self.plan.is_none() {
                    if let Some(request) = self.update_request() {
                        self.requested = Some(request.clone());
                        self.review_mods = self.mods.clone();
                        self.plan_warnings.clear();
                        self.planning =
                            Some(self.submit(OpKind::Plan, EngineCommand::Plan(request)));
                        self.sink.dispatch(UiUpdate::Planning(true));
                    }
                }
            }
            ControllerCommand::MigrateModsToNewInstance => {
                let Some(inst) = self.current_instance().cloned() else {
                    return;
                };
                let target_release = self
                    .selected_target_version
                    .as_ref()
                    .map_or_else(|| inst.version.release.clone(), |v| v.release.clone());
                let source_index = self
                    .instances
                    .iter()
                    .position(|i| i.id == inst.id)
                    .unwrap_or(0) as i32;
                if self.planning.is_none() && self.executing.is_none() && self.plan.is_some() {
                    self.clear_review();
                }
                self.migrate_source_id = Some(inst.id.clone());
                self.sink.dispatch(UiUpdate::MigratePrefill {
                    source_index,
                    target_version: target_release,
                });
                self.current_screen = Screen::Migrate;
                self.sink.dispatch(UiUpdate::ScreenChanged(Screen::Migrate));
                if self.detect_loaded_for.as_deref() != Some(inst.id.as_str()) {
                    self.migrate_prefill_mods_only = true;
                    self.start_detect(&inst.id);
                } else {
                    self.migrate_prefill_mods_only = false;
                }
            }
            ControllerCommand::SelectMigrateSource(index) => {
                let Some(inst) = usize::try_from(index)
                    .ok()
                    .and_then(|idx| self.instances.get(idx))
                    .cloned()
                else {
                    return;
                };
                if self.migrate_source_id.as_deref() == Some(inst.id.as_str())
                    && (self.detect_loaded_for.as_deref() == Some(inst.id.as_str())
                        || self.detect_loading)
                {
                    return;
                }
                self.migrate_prefill_mods_only = false;
                self.start_detect(&inst.id);
            }
            ControllerCommand::RetryDetect => {
                let id = self
                    .migrate_source_id
                    .clone()
                    .or_else(|| self.instances.first().map(|i| i.id.clone()));
                if let Some(id) = id {
                    self.start_detect(&id);
                }
            }
            ControllerCommand::ToggleMod(id) => {
                if !self.mods.iter().any(|m| mod_key(m) == id) {
                    return;
                }
                if !self.checked_mods.remove(&id) {
                    self.checked_mods.insert(id);
                }
                self.emit_mods();
            }
        }
    }

    fn handle_event(&mut self, op_id: OpId, event: Event) {
        let kind = match self.active_receivers.get(&op_id) {
            Some(op) => op.kind.clone(),
            None => return,
        };

        if let OpKind::Delete(id, force) = &kind {
            match &event {
                Event::Completed => self.handle_command(ControllerCommand::RefreshSnapshots),
                Event::Error(e)
                    if !force
                        && (e.to_string().contains("outstanding changes")
                            || e.to_string().contains("snapshot still active")) =>
                {
                    self.protected = Some(id.clone());
                    self.sink.dispatch(UiUpdate::Protected(id.clone()));
                }
                _ => {}
            }
        }
        if self.listing == Some(op_id) && matches!(event, Event::Completed | Event::Error(_)) {
            self.listing = None;
            if matches!(event, Event::Completed) {
                self.update_startup_notice();
            }
            let snapshots = self.snapshots.clone();
            let instances = self.instances.clone();
            let sink = Arc::clone(&self.sink);
            tokio::task::spawn_blocking(move || {
                let rows = crate::backups::rows(snapshots, &instances);
                sink.dispatch(UiUpdate::Snapshots(op_id, rows));
            });
        }
        if self.executing == Some(op_id) {
            if matches!(event, Event::Warning(Warning::GameRunning)) {
                self.run.game_running = true;
            }
            if self.run.event(&event) {
                if matches!(event, Event::Started { .. }) && self.run.cancelled {
                    self.send_cancel();
                }
                self.sink.dispatch(UiUpdate::Progress(self.run.view()));
            }
            match &event {
                Event::Completed => {
                    let has_failures = self.report.as_ref().is_some_and(|r| !r.failed.is_empty());
                    self.unclean_snapshot_id = if has_failures {
                        self.report.as_ref().and_then(|r| r.snapshot_id.clone())
                    } else {
                        None
                    };
                    self.save_preferences();
                    let message = match &self.report {
                        Some(r) if !r.failed.is_empty() => {
                            "Finished with issues. Review the details below."
                        }
                        Some(_) => "Operation finished",
                        None => "The operation ended without a report.",
                    };
                    self.finish_run(message);
                }
                Event::Error(err) => {
                    if err.to_string().contains("cancelled") {
                        self.run.cancelled = true;
                    }
                    if let Some(snapshot_id) =
                        self.report.as_ref().and_then(|r| r.snapshot_id.clone())
                    {
                        self.unclean_snapshot_id = Some(snapshot_id);
                        self.save_preferences();
                    }
                    let friendly = if self.run.game_running {
                        crate::errors::FriendlyError {
                            summary: "Minecraft looks like it's running. Close it and try again."
                                .into(),
                            details: crate::errors::redact_home(&err.to_string()),
                        }
                    } else {
                        crate::errors::map_engine_error(err)
                    };
                    self.run.outcome_details = Some(friendly.details);
                    self.finish_run(&friendly.summary);
                }
                _ => {}
            }
        }
        if self.planning == Some(op_id) && matches!(event, Event::Completed | Event::Error(_)) {
            self.planning = None;
            self.sink.dispatch(UiUpdate::Planning(false));
            if matches!(event, Event::Error(_)) {
                self.clear_review();
            }
        }
        let event = match event {
            Event::Updates(result) if result.kind == carryover_types::UpdateKind::Mod => {
                Event::Mods(result.entries)
            }
            other => other,
        };
        match event {
            Event::Snapshots(rows) if self.listing == Some(op_id) => self.snapshots = rows,
            Event::Report(report) if self.executing == Some(op_id) => {
                // A report is not terminal. Both Completed and Error may follow it.
                self.report = Some(report);
            }
            Event::Warning(w) if self.planning == Some(op_id) => {
                self.plan_warnings.push(w);
                if self.plan.is_some() {
                    self.emit_review();
                }
            }
            Event::PlanReady(plan) if self.planning == Some(op_id) => {
                if self.current_screen == Screen::Mods {
                    self.handle_command(ControllerCommand::Navigate(Screen::Migrate));
                }
                #[cfg(test)]
                let require_real_path = !self.preserve_test_engine;
                #[cfg(not(test))]
                let require_real_path = true;
                if (require_real_path && self.requested.as_ref() != Some(&plan.request))
                    || !review::valid(&plan)
                {
                    self.clear_review();
                    self.report_error(EngineError::Failed(review::UNSAFE.into()));
                    return;
                }
                self.plan = Some(plan);
                self.review_revision += 1;
                self.emit_review();
            }
            Event::Instances(rows) => {
                if self.latest_instances_op == Some(op_id) {
                    self.instances = rows;
                    if self.listing.take().is_some() || !self.snapshots.is_empty() {
                        self.snapshot_refresh_pending = true;
                    }
                    self.detect_loaded_for = None;
                    self.detected_categories.clear();
                    self.detect_error = None;
                    self.latest_detect_op = None;
                    if let Some(selected) = &self.current_instance_id {
                        if !self.instances.iter().any(|i| &i.id == selected) {
                            self.current_instance_id = None;
                            self.selected_target_version = None;
                            self.mods.clear();
                            self.checked_mods.clear();
                            self.mods_loaded_for = None;
                        }
                    }
                    self.refresh_visible_versions();
                    self.emit_instances();
                    self.emit_mods();
                    if self.current_screen == Screen::Migrate && self.plan.is_none() {
                        self.ensure_migrate_source_and_detect();
                    } else {
                        self.emit_migrate_detect();
                    }
                    self.start_versions_load();
                }
            }
            Event::Detected(rows) => {
                if self.latest_detect_op == Some(op_id) {
                    if let OpKind::Detect(id) = kind {
                        self.detected_categories = rows;
                        self.detect_loaded_for = Some(id);
                        self.detect_error = None;
                        self.emit_migrate_detect();
                        self.migrate_prefill_mods_only = false;
                    }
                }
            }
            Event::MinecraftVersions(rows) => {
                if self.latest_versions_op == Some(op_id) {
                    let only_instance_fallback = !rows.is_empty()
                        && !self.instances.is_empty()
                        && rows.iter().all(|v| {
                            v.kind == VersionKind::Release
                                && self
                                    .instances
                                    .iter()
                                    .any(|i| i.version.release == v.version.release)
                        });
                    if only_instance_fallback {
                        if !self.all_versions.is_empty() {
                            self.versions_offline_note =
                                "Offline: using cached Minecraft versions.".into();
                        } else {
                            self.all_versions = rows;
                            self.versions_offline_note =
                                "Offline: using versions from your instances.".into();
                        }
                    } else {
                        self.all_versions = rows;
                        self.versions_offline_note.clear();
                    }
                    self.refresh_visible_versions();
                    self.emit_mods();
                }
            }
            Event::Mods(mut rows) => {
                if self.latest_mods_op == Some(op_id) {
                    if let OpKind::CheckModUpdates {
                        instance_id,
                        target_version,
                    } = kind
                    {
                        rows.sort_by(|a, b| {
                            a.name
                                .to_lowercase()
                                .cmp(&b.name.to_lowercase())
                                .then_with(|| a.name.cmp(&b.name))
                                .then_with(|| a.id.cmp(&b.id))
                        });
                        self.checked_mods = rows
                            .iter()
                            .filter(|m| matches!(m.status, UpdateStatus::Available { .. }))
                            .map(mod_key)
                            .collect();
                        self.mods = rows;
                        self.mods_loaded_for = Some((instance_id, target_version));
                        self.emit_mods();
                    }
                }
            }
            Event::Completed => {
                self.active_receivers.remove(&op_id);
                if self.latest_instances_op == Some(op_id) {
                    self.latest_instances_op = None;
                    self.instances_loading = false;
                    self.instances_error = None;
                    self.emit_instances();
                }
                if self.latest_mods_op == Some(op_id) {
                    self.latest_mods_op = None;
                    self.mods_loading = false;
                    self.mods_error = None;
                    self.emit_mods();
                }
                if self.latest_versions_op == Some(op_id) {
                    self.latest_versions_op = None;
                }
                if self.latest_detect_op == Some(op_id) {
                    self.latest_detect_op = None;
                    self.detect_loading = false;
                    self.detect_error = None;
                    self.emit_migrate_detect();
                }
            }
            Event::Error(err) => {
                self.active_receivers.remove(&op_id);
                let friendly = crate::errors::map_engine_error(&err);
                self.report_error(err);
                if self.latest_instances_op == Some(op_id) {
                    self.latest_instances_op = None;
                    self.instances_loading = false;
                    self.instances_error = Some(friendly.clone());
                    self.emit_instances();
                }
                if self.latest_mods_op == Some(op_id) {
                    self.latest_mods_op = None;
                    self.mods_loading = false;
                    self.mods_error = Some(friendly.clone());
                    self.emit_mods();
                }
                if self.latest_detect_op == Some(op_id) {
                    self.latest_detect_op = None;
                    self.detect_loading = false;
                    self.detect_error = Some(friendly);
                    self.detected_categories.clear();
                    self.detect_loaded_for = None;
                    self.emit_migrate_detect();
                }
                if self.latest_versions_op == Some(op_id) {
                    self.latest_versions_op = None;
                    self.versions_offline_note = if !self.all_versions.is_empty() {
                        "Offline: using cached Minecraft versions.".into()
                    } else if !instance_versions(&self.instances).is_empty() {
                        "Offline: using versions from your instances.".into()
                    } else {
                        "Offline: could not load Minecraft versions.".into()
                    };
                    self.refresh_visible_versions();
                    self.emit_mods();
                }
            }
            _ => {}
        }
        self.refresh_snapshots_if_ready();
    }

    fn handle_stream_closed(&mut self, op_id: OpId) {
        if self.listing == Some(op_id) {
            self.listing = None;
            self.sink.dispatch(UiUpdate::Snapshots(op_id, Vec::new()));
            self.report_error(EngineError::Failed(
                "Snapshot listing stopped unexpectedly.".into(),
            ));
        }
        if self.executing == Some(op_id) {
            if let Some(snapshot_id) = self.report.as_ref().and_then(|r| r.snapshot_id.clone()) {
                self.unclean_snapshot_id = Some(snapshot_id);
                self.save_preferences();
            }
            if self.run.cancelled {
                self.finish_run(
                    "Cancellation requested. Check Backups for any files already copied.",
                );
            } else {
                self.finish_run("Migration stopped unexpectedly.");
                self.report_error(EngineError::Failed(
                    "Migration stopped unexpectedly.".into(),
                ));
            }
        }
        if self.planning == Some(op_id) {
            self.planning = None;
            self.clear_review();
            self.sink.dispatch(UiUpdate::Planning(false));
            self.report_error(EngineError::Failed("Planning stopped unexpectedly.".into()));
        }
        self.active_receivers.remove(&op_id);
        if self.latest_instances_op == Some(op_id) {
            self.latest_instances_op = None;
            self.instances_loading = false;
            self.emit_instances();
            self.refresh_snapshots_if_ready();
        }
        if self.latest_mods_op == Some(op_id) {
            self.latest_mods_op = None;
            self.mods_loading = false;
            self.emit_mods();
        }
        if self.latest_versions_op == Some(op_id) {
            self.latest_versions_op = None;
        }
        if self.latest_detect_op == Some(op_id) {
            self.latest_detect_op = None;
            self.detect_loading = false;
            self.detect_error = Some(crate::errors::FriendlyError {
                summary: "Instance inspection stopped unexpectedly.".into(),
                details: "The background inspection task closed before completing.".into(),
            });
            self.emit_migrate_detect();
        }
    }

    pub(super) fn emit_startup_notice(&self) {
        self.sink.dispatch(UiUpdate::StartupNotice(
            self.startup_notice_snapshot_id.is_some(),
        ));
    }

    fn update_startup_notice(&mut self) {
        let latest = self
            .snapshots
            .iter()
            .max_by_key(|s| (s.created_at_unix_secs, s.id.as_str()));
        self.startup_notice_snapshot_id = latest.and_then(|s| {
            let unclean = s.failed_count > 0
                || (s.can_undo && self.unclean_snapshot_id.as_deref() == Some(s.id.as_str()));
            (unclean && !self.dismissed_snapshot_notices.contains(&s.id)).then(|| s.id.clone())
        });
        self.emit_startup_notice();
    }

    fn dispatch_current_error(&self) {
        let last = self.errors.last();
        self.sink
            .dispatch(UiUpdate::Error(last.map(|e| e.summary.clone())));
        self.sink
            .dispatch(UiUpdate::ErrorDetails(last.and_then(|e| {
                (!e.details.is_empty() && e.details != e.summary).then(|| e.details.clone())
            })));
    }

    fn report_error(&mut self, err: EngineError) {
        // Dismissing a newer error reveals any earlier, still-unacknowledged error.
        let friendly = crate::errors::map_engine_error(&err);
        self.errors.push(friendly);
        self.dispatch_current_error();
    }
}

fn instance_versions(instances: &[Instance]) -> Vec<MinecraftVersionInfo> {
    let mut seen = HashSet::new();
    let mut versions = Vec::new();
    for inst in instances {
        let rel = inst.version.release.trim();
        if rel.is_empty() || rel.eq_ignore_ascii_case("unknown") {
            continue;
        }
        if seen.insert(rel.to_owned()) {
            versions.push(MinecraftVersionInfo {
                version: inst.version.clone(),
                kind: VersionKind::Release,
            });
        }
    }
    versions
}

fn folder_display_label(path: &std::path::Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "Minecraft folder".to_owned())
}

pub fn parse_mod_loader(label: &str) -> Option<Loader> {
    match label {
        "Fabric" => Some(Loader::Fabric),
        "Quilt" => Some(Loader::Quilt),
        "Forge" => Some(Loader::Forge),
        "NeoForge" => Some(Loader::NeoForge),
        _ => None,
    }
}

// Length-prefix the local filename so separators in either field are unambiguous.
fn mod_key(m: &ModInfo) -> String {
    format!(
        "{}:{}{}",
        m.file_name.len(),
        m.file_name,
        m.project_id.as_deref().unwrap_or_default()
    )
}

pub fn format_loader(loader: Loader) -> &'static str {
    match loader {
        Loader::Unknown => "Unknown",
        Loader::Vanilla => "Vanilla",
        Loader::Fabric => "Fabric",
        Loader::Quilt => "Quilt",
        Loader::Forge => "Forge",
        Loader::NeoForge => "NeoForge",
    }
}

pub fn format_launcher(launcher: Launcher) -> &'static str {
    match launcher {
        Launcher::Prism => "Prism",
        Launcher::Vanilla => "Vanilla",
        Launcher::Folder => "Folder",
    }
}

pub fn strip_loader_prefix(version: &str, loader: Option<Loader>) -> &str {
    let prefix = match loader {
        Some(Loader::Fabric) => "fabric-",
        Some(Loader::Quilt) => "quilt-",
        Some(Loader::Forge) => "forge-",
        Some(Loader::NeoForge) => "neoforge-",
        Some(Loader::Vanilla | Loader::Unknown) | None => return version,
    };
    if let Some(head) = version.get(..prefix.len()) {
        if head.eq_ignore_ascii_case(prefix) && version.len() > prefix.len() {
            return &version[prefix.len()..];
        }
    }
    version
}

pub fn format_mods_summary(mods: &[ModInfo]) -> String {
    let mut up_to_date = 0usize;
    let mut available = 0usize;
    let mut no_build = 0usize;
    let mut incompatible = 0usize;
    let mut not_found = 0usize;
    let mut unreadable = 0usize;

    for m in mods {
        match &m.status {
            UpdateStatus::Unreadable { .. } => unreadable += 1,
            UpdateStatus::Current => up_to_date += 1,
            UpdateStatus::Available { .. } => available += 1,
            UpdateStatus::NoBuildForTarget { .. } => no_build += 1,
            UpdateStatus::Incompatible => incompatible += 1,
            UpdateStatus::Unknown => not_found += 1,
        }
    }

    let mut parts = Vec::new();
    if up_to_date > 0 {
        parts.push(format!("{up_to_date} up to date"));
    }
    if available > 0 {
        let noun = if available == 1 { "update" } else { "updates" };
        parts.push(format!("{available} {noun} available"));
    }
    if no_build > 0 {
        parts.push(format!("{no_build} no build"));
    }
    if incompatible > 0 {
        parts.push(format!("{incompatible} incompatible"));
    }
    if not_found > 0 {
        parts.push(format!("{not_found} not found"));
    }
    if unreadable > 0 {
        parts.push(format!("{unreadable} could not be read"));
    }

    let total_noun = if mods.len() == 1 { "mod" } else { "mods" };
    if parts.is_empty() {
        format!("{} {total_noun}", mods.len())
    } else {
        format!("{} {total_noun}: {}", mods.len(), parts.join(", "))
    }
}

pub fn format_mod_status_view(
    mod_info: &ModInfo,
    instance_loader: Option<Loader>,
) -> (String, ModStatusKind, String, String) {
    if let UpdateStatus::Unreadable { reason } = &mod_info.status {
        return (
            "Could not read mod file".into(),
            ModStatusKind::Incompatible,
            reason.clone(),
            String::new(),
        );
    }
    if mod_info.status == UpdateStatus::Unknown {
        return (
            "Not found on Modrinth".into(),
            ModStatusKind::Unknown,
            "Some mods are only published on CurseForge, so they can't be checked yet.".into(),
            String::new(),
        );
    }
    if let UpdateStatus::Available { version, .. } = &mod_info.status {
        let display_ver = strip_loader_prefix(version, instance_loader);
        return (
            display_ver.into(),
            ModStatusKind::Available,
            String::new(),
            String::new(),
        );
    }
    let (text, kind, alternatives) = format_mod_status(&mod_info.status);
    (text, kind, String::new(), alternatives)
}

pub fn format_mod_status(status: &UpdateStatus) -> (String, ModStatusKind, String) {
    match status {
        UpdateStatus::Unreadable { .. } => (
            "Could not read mod file".into(),
            ModStatusKind::Incompatible,
            String::new(),
        ),
        UpdateStatus::Current => ("Up to date".into(), ModStatusKind::Current, String::new()),
        UpdateStatus::Available { version, .. } => {
            (version.clone(), ModStatusKind::Available, String::new())
        }
        UpdateStatus::NoBuildForTarget { alternatives } => (
            "No build for target version".into(),
            ModStatusKind::NoBuild,
            alternatives
                .iter()
                .map(|a| a.title.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        UpdateStatus::Incompatible => (
            "Incompatible".into(),
            ModStatusKind::Incompatible,
            String::new(),
        ),
        UpdateStatus::Unknown => ("Unknown".into(), ModStatusKind::Unknown, String::new()),
    }
}

/// App-level controller owning a swappable engine handle, tokio worker thread, and active event receivers.
pub struct AppController {
    #[allow(dead_code)]
    engine: EngineHandle,
    cmd_tx: Option<mpsc::UnboundedSender<ControllerCommand>>,
    worker: Option<JoinHandle<()>>,
}

impl AppController {
    pub fn new(
        initial_engine: Arc<dyn Engine>,
        sink: Arc<dyn UiSink>,
    ) -> Result<Self, std::io::Error> {
        let engine = Arc::new(RwLock::new(initial_engine));
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let worker_engine = Arc::clone(&engine);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();

        let worker = std::thread::Builder::new()
            .name("carryover-engine-worker".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => {
                        let _ = ready_tx.send(Ok(()));
                        rt
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };
                rt.block_on(run_worker(
                    worker_engine,
                    sink,
                    Arc::new(launchers::discover),
                    cmd_rx,
                ));
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                engine,
                cmd_tx: Some(cmd_tx),
                worker: Some(worker),
            }),
            Ok(Err(err)) => {
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                let _ = worker.join();
                Err(std::io::Error::other("engine worker failed to initialize"))
            }
        }
    }

    pub fn send(&self, cmd: ControllerCommand) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(cmd);
        }
    }
}

impl Drop for AppController {
    fn drop(&mut self) {
        drop(self.cmd_tx.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

async fn poll_next_event(state: &mut WorkerState) -> Option<(OpId, Option<Event>)> {
    if state.active_receivers.is_empty() {
        return None;
    }

    poll_fn(|cx| {
        let ids: Vec<OpId> = state.active_receivers.keys().copied().collect();
        let len = ids.len();
        if len == 0 {
            return Poll::Pending;
        }
        let start = state.round_robin % len;
        for offset in 0..len {
            let op_id = ids[(start + offset) % len];
            if let Some(op) = state.active_receivers.get_mut(&op_id) {
                if let Poll::Ready(event) = op.rx.poll_recv(cx) {
                    state.round_robin = state.round_robin.wrapping_add(1);
                    return Poll::Ready(Some((op_id, event)));
                }
            }
        }
        Poll::Pending
    })
    .await
}

async fn run_worker(
    engine: EngineHandle,
    sink: Arc<dyn UiSink>,
    discover_fn: DiscoverFn,
    mut cmd_rx: mpsc::UnboundedReceiver<ControllerCommand>,
) {
    let (discovery_tx, mut discovery_rx) = mpsc::unbounded_channel();
    let (folder_pick_tx, mut folder_pick_rx) = mpsc::unbounded_channel();
    let mut state = WorkerState::new(engine, sink, discover_fn, discovery_tx, folder_pick_tx);
    state.initialize(preferences::config_file());

    loop {
        if state.active_receivers.is_empty() {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(cmd) => state.handle_command(cmd),
                        None => break,
                    }
                }
                disc = discovery_rx.recv() => {
                    if let Some((op_id, result)) = disc {
                        state.handle_discovery_result(op_id, result);
                    }
                }
                picked = folder_pick_rx.recv() => {
                    if let Some(folder) = picked {
                        state.handle_picked_folder(folder);
                    }
                }
            }
        } else {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(cmd) => state.handle_command(cmd),
                        None => break,
                    }
                }
                disc = discovery_rx.recv() => {
                    if let Some((op_id, result)) = disc {
                        state.handle_discovery_result(op_id, result);
                    }
                }
                picked = folder_pick_rx.recv() => {
                    if let Some(folder) = picked {
                        state.handle_picked_folder(folder);
                    }
                }
                ev = poll_next_event(&mut state) => {
                    if let Some((op_id, maybe_event)) = ev {
                        match maybe_event {
                            Some(event) => state.handle_event(op_id, event),
                            None => state.handle_stream_closed(op_id),
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    mod screenshots;
    #[tokio::test]
    async fn settings_restart_keeps_missing_folder_out_of_discovery_until_it_returns() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config/settings.json");
        let manual = dir.path().join("manual");
        let moved = dir.path().join("moved");
        let found = dir.path().join("automatic");
        std::fs::create_dir_all(manual.join("mods")).unwrap();
        std::fs::create_dir_all(found.join("mods")).unwrap();
        let discovered = Instance {
            id: "found".into(),
            name: "Automatic".into(),
            root: found.clone(),
            launcher: Launcher::Folder,
            loader: Loader::Unknown,
            version: McVersion {
                release: "unknown".into(),
                data_version: None,
            },
        };
        let start = || {
            let sink = Arc::new(RecordingSink::new());
            let inst = discovered.clone();
            let (mut state, rx) = test_state(
                Arc::new(MockEngine::default()),
                sink.clone(),
                Arc::new(move || vec![inst.clone()]),
            );
            state.initialize(Some(file.clone()));
            (state, rx, sink)
        };
        let (mut state, mut rx, sink) = start();
        drain_all(&mut state, &mut rx).await;
        assert!(!file.exists());
        assert!(sink.take().iter().any(|u| matches!(u, UiUpdate::Notice(_))));
        state.handle_command(ControllerCommand::SetTheme(2));
        drain_all(&mut state, &mut rx).await;
        state.handle_command(ControllerCommand::OpenMetadataConfirm("found".into()));
        state.handle_command(ControllerCommand::ConfirmMetadata {
            loader: "Quilt".into(),
            version: "1.21".into(),
        });
        drain_all(&mut state, &mut rx).await;
        state.handle_command(ControllerCommand::PickedFolder(Some(manual.clone())));
        state.handle_command(ControllerCommand::ConfirmAddFolder {
            name: "Home pack".into(),
            loader: "Fabric".into(),
            version: "1.20.1".into(),
        });
        drain_all(&mut state, &mut rx).await;
        state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
        drop(state);
        std::fs::rename(&manual, &moved).unwrap();

        let (mut state, mut rx, sink) = start();
        drain_all(&mut state, &mut rx).await;
        assert!(sink.take().contains(&UiUpdate::Theme(2)));
        assert!(state.modrinth_hash_notice_accepted);
        assert_eq!(state.instances.len(), 1);
        assert_eq!(state.instances[0].loader, Loader::Quilt);
        assert_eq!(state.instances[0].version.release, "1.21");
        let view = state.build_instances_view();
        assert_eq!(view.items.len(), 2);
        let missing = view.items.iter().find(|i| i.missing).unwrap();
        assert_eq!(missing.name, "Home pack");
        assert!(missing.removable);
        state.handle_command(ControllerCommand::SelectInstance(missing.id.clone()));
        assert!(state.current_instance_id.is_none());
        std::fs::rename(&moved, &manual).unwrap();
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut rx).await;
        assert_eq!(state.instances.len(), 2);
        assert!(state
            .build_instances_view()
            .items
            .iter()
            .all(|i| !i.missing));
        std::fs::rename(&manual, &moved).unwrap();
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut rx).await;
        state.handle_command(ControllerCommand::RemoveInstance(missing.id.clone()));
        drain_all(&mut state, &mut rx).await;
        drop(state);
        let (mut state, mut rx, _) = start();
        drain_all(&mut state, &mut rx).await;
        assert!(state.manual_instances.is_empty());
        assert!(!state.confirmed_overrides.contains_key(&missing.id));
        state.handle_command(ControllerCommand::ResetSettings);
        drain_all(&mut state, &mut rx).await;
        assert!(!file.exists());
        assert!(!state.modrinth_hash_notice_accepted);
        assert!(state.confirmed_overrides.is_empty());
        assert!(found.join("mods").is_dir() && moved.join("mods").is_dir());
    }

    #[tokio::test]
    async fn report_survives_both_terminals_and_confirmed_cancel() {
        for terminal in [
            Some(Event::Completed),
            Some(Event::Error(EngineError::Failed("verify failed".into()))),
            None,
        ] {
            let sink = Arc::new(RecordingSink::new());
            let (mut state, mut rx) = test_state(
                Arc::new(MockEngine::default()),
                sink.clone(),
                Arc::new(Vec::new),
            );
            let (tx, events) = mpsc::channel(4);
            let id = 77;
            state.executing = Some(id);
            state.active_receivers.insert(
                id,
                ActiveOperation {
                    rx: events,
                    kind: OpKind::Execute,
                },
            );
            state.handle_command(ControllerCommand::Navigate(Screen::Settings));
            assert!(!tx.is_closed());
            tx.send(Event::Report(Report {
                completed: vec!["a".into()],
                failed: vec![carryover_types::FailedAction {
                    kind: Default::default(),
                    action_id: "b".into(),
                    reason: "permission denied".into(),
                }],
                snapshot_id: Some("snap".into()),
                resolved_destinations: Default::default(),
            }))
            .await
            .unwrap();
            let error = matches!(terminal, Some(Event::Error(_)));
            if let Some(event) = terminal {
                tx.send(event).await.unwrap();
            } else {
                state.handle_command(ControllerCommand::CancelRun);
                assert!(tx.is_closed());
            }
            drop(tx);
            drain_all(&mut state, &mut rx).await;
            assert_eq!(state.current_screen, Screen::Progress);
            assert!(state.executing.is_none());
            let updates = sink.take();
            let view = updates
                .iter()
                .find_map(|u| {
                    if let UiUpdate::Result(v) = u {
                        Some(v)
                    } else {
                        None
                    }
                })
                .unwrap();
            assert_eq!(view.snapshot, "snap");
            assert_eq!(view.failed, 1);
            assert!(view.failures.contains("didn't have permission"));
            assert!(view.details.contains("permission denied"));
            assert_eq!(
                updates
                    .iter()
                    .filter(|u| matches!(u, UiUpdate::Error(Some(_))))
                    .count(),
                usize::from(error)
            );
            assert_eq!(view.outcome.contains("Show details"), error);
            assert_eq!(view.details.contains("verify failed"), error);
        }
    }

    #[tokio::test]
    async fn backups_refresh_preserves_receivers_and_checks_undo_availability() {
        let (mut state, mut rx) = test_state_mock(
            Arc::new(MockEngine::default()),
            Arc::new(RecordingSink::new()),
            Arc::new(Vec::new),
        );
        state.handle_command(ControllerCommand::Navigate(Screen::Backups));
        let first = state.listing.unwrap();
        state.handle_command(ControllerCommand::RefreshSnapshots);
        assert_ne!(state.listing, Some(first));
        state.handle_command(ControllerCommand::Navigate(Screen::Home));
        assert_eq!(state.active_receivers.len(), 2);
        drain_all(&mut state, &mut rx).await;
        assert_eq!(state.snapshots.len(), 1);
        let id = state.snapshots[0].id.clone();
        let temp = tempfile::tempdir().unwrap();
        let mut instance = Instance {
            id: state.snapshots[0].name.clone(),
            name: "Fixture".into(),
            root: temp.path().to_path_buf(),
            launcher: Launcher::Folder,
            loader: Loader::Vanilla,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: None,
            },
        };
        state.instances.push(instance.clone());
        state.snapshots[0].destination_root = Some(instance.root.clone());
        let approved_path = review::path(&instance.root);
        state.handle_command(ControllerCommand::Undo(
            id.clone(),
            approved_path.clone(),
            false,
        ));
        assert!(state.executing.is_none());
        state.snapshots[0].can_undo = false;
        state.handle_command(ControllerCommand::Undo(
            id.clone(),
            approved_path.clone(),
            true,
        ));
        assert!(state.executing.is_none());
        state.snapshots[0].can_undo = true;
        let other = tempfile::tempdir().unwrap();
        instance.root = other.path().into();
        state.snapshots[0].destination_root = Some(instance.root.clone());
        state.instances[0] = instance;
        state.handle_command(ControllerCommand::Undo(
            id.clone(),
            approved_path.clone(),
            true,
        ));
        assert!(
            state.executing.is_none(),
            "the dialog showed the previous destination"
        );
        let approved_path = review::path(other.path());
        state.handle_command(ControllerCommand::Undo(
            id.clone(),
            approved_path.clone(),
            true,
        ));
        assert!(state.run.undo);
        drain_all(&mut state, &mut rx).await;
        assert_eq!(state.report.unwrap().snapshot_id, Some(id));
    }

    #[tokio::test]
    async fn review_preserves_plan_deduplicates_warnings_and_executes_once() {
        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut rx) = test_state_mock(
            Arc::new(MockEngine::default()),
            sink.clone(),
            Arc::new(Vec::new),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut rx).await;
        state.handle_command(ControllerCommand::Plan(
            MigrationDraft {
                source: "vanilla".into(),
                destination: "prism".into(),
                policy: 0,
                ..Default::default()
            },
            vec![
                Category::Worlds,
                Category::Servers,
                Category::Options,
                Category::ModConfigs,
            ],
            Vec::new(),
        ));
        drain_all(&mut state, &mut rx).await;
        let mut expected = state.plan.clone().unwrap();
        assert_eq!(expected.warnings.len(), 4);
        let mut streamed = state.plan_warnings.clone();
        streamed.extend([Warning::GameRunning, Warning::GameRunning]);
        let view = review::build(&expected, &streamed, &state.instances, &[]);
        assert_eq!(view.warnings.len(), 5);
        assert_eq!(view.warnings.iter().filter(|w| w.urgent).count(), 2);
        assert_eq!((view.count, view.replacements), (3, 2));
        assert!(view.actions[3].skip);
        state.handle_command(ControllerCommand::ToggleAction(
            expected.actions[3].id.clone(),
        ));
        state.handle_command(ControllerCommand::ToggleAction(
            expected.actions[1].id.clone(),
        ));
        expected.actions[1].selected = false;
        assert_eq!(state.plan.as_ref(), Some(&expected));
        let view = review::build(&expected, &[], &state.instances, &[]);
        assert_eq!((view.count, view.replacements), (2, 1));
        expected.actions[1].kind = ActionKind::Delete;
        expected.actions[1].selected = true;
        assert_eq!(
            review::build(&expected, &[], &state.instances, &[]).replacements,
            2
        );
        let rev = state.review_revision;
        state.handle_command(ControllerCommand::Execute(true, true, rev));
        state.handle_command(ControllerCommand::Execute(false, true, rev));
        state.handle_command(ControllerCommand::Navigate(Screen::Home));
        assert!(state.plan.is_none());
        assert_eq!(state.active_receivers.len(), 1);
        assert!(state
            .active_receivers
            .contains_key(&state.executing.unwrap()));
        drain_all(&mut state, &mut rx).await;
        assert!(state.executing.is_none());
        let report = state.report.as_ref().unwrap();
        assert!(report.failed.is_empty());
        assert_eq!(report.resolved_destinations.len(), 2);
        let link = Warning::SymlinkSkipped {
            action_id: "world".into(),
            relative_path: "saves/link".into(),
        };
        let view = review::build(&expected, &[link], &state.instances, &[]);
        let warning = view.warnings.last().unwrap();
        assert!(!warning.urgent);
        assert_eq!(
            warning.text,
            "A shortcut (symbolic link) at saves/link was not copied."
        );
        assert!(!sink
            .take()
            .iter()
            .any(|u| matches!(u, UiUpdate::Error(Some(_)))));
    }

    #[tokio::test]
    async fn planning_validates_input_and_survives_navigation() {
        use carryover_types::{ConflictPolicy, Destination};
        let (mut state, mut rx) = test_state_mock(
            Arc::new(MockEngine::default()),
            Arc::new(RecordingSink::new()),
            Arc::new(Vec::new),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut rx).await;
        let draft = MigrationDraft {
            source: "prism".into(),
            destination: "prism".into(),
            policy: 2,
            ..Default::default()
        };
        let make = |d, include| {
            migration::request(d, include, &state.instances, &state.known_versions, &[])
        };
        assert_eq!(
            make(draft.clone(), vec![Category::Worlds]),
            Err(EngineError::SameInstance)
        );
        assert!(make(draft.clone(), vec![]).is_err());
        let draft = MigrationDraft {
            destination: "".into(),
            name: "New world".into(),
            version: "1.21".into(),
            loader: "Fabric".into(),
            target: "1.21.1".into(),
            ..draft
        };
        state.handle_command(ControllerCommand::Plan(
            draft.clone(),
            vec![Category::Worlds],
            Vec::new(),
        ));
        state.handle_command(ControllerCommand::Navigate(Screen::Settings));
        assert!(state
            .active_receivers
            .contains_key(&state.planning.unwrap()));
        drain_all(&mut state, &mut rx).await;
        let request = &state.plan.as_ref().unwrap().request;
        assert!(matches!(
            request.to,
            Destination::NewInstance {
                loader: Loader::Fabric,
                launcher: Launcher::Prism,
                ..
            }
        ));
        assert_eq!(request.conflict_policy, ConflictPolicy::KeepBoth);
        assert_eq!(
            request.target_version.as_ref().unwrap().data_version,
            Some(3955)
        );
    }
    use super::*;
    use engine::MockEngine;
    use std::path::PathBuf;
    use std::sync::Mutex;

    struct FailingEngine;
    impl Engine for FailingEngine {
        fn submit(&self, _command: EngineCommand) -> mpsc::Receiver<Event> {
            let (tx, rx) = mpsc::channel(4);
            tokio::spawn(async move {
                let _ = tx
                    .send(Event::Error(EngineError::Failed(
                        "simulated scan error".into(),
                    )))
                    .await;
            });
            rx
        }
    }

    struct RecordingSink {
        updates: Mutex<Vec<UiUpdate>>,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                updates: Mutex::new(Vec::new()),
            }
        }

        fn take(&self) -> Vec<UiUpdate> {
            std::mem::take(&mut *self.updates.lock().unwrap())
        }
    }

    impl UiSink for RecordingSink {
        fn dispatch(&self, update: UiUpdate) {
            self.updates.lock().unwrap().push(update);
        }
    }

    async fn drain_all(
        state: &mut WorkerState,
        discovery_rx: &mut mpsc::UnboundedReceiver<DiscoveryDone>,
    ) {
        while !state.active_receivers.is_empty() || state.latest_discovery_op.is_some() {
            if state.latest_discovery_op.is_some() {
                if let Some((op_id, result)) = discovery_rx.recv().await {
                    state.handle_discovery_result(op_id, result);
                }
            } else {
                let (id, ev) = poll_next_event(state).await.unwrap();
                match ev {
                    Some(event) => state.handle_event(id, event),
                    None => state.handle_stream_closed(id),
                }
            }
        }
    }

    fn test_state(
        engine: Arc<dyn Engine>,
        sink: Arc<dyn UiSink>,
        discover: DiscoverFn,
    ) -> (WorkerState, mpsc::UnboundedReceiver<DiscoveryDone>) {
        let (discovery_tx, discovery_rx) = mpsc::unbounded_channel();
        let (folder_pick_tx, _folder_pick_rx) = mpsc::unbounded_channel();
        let state = WorkerState::new(
            Arc::new(RwLock::new(engine)),
            sink,
            discover,
            discovery_tx,
            folder_pick_tx,
        );
        (state, discovery_rx)
    }

    fn test_state_mock(
        engine: Arc<dyn Engine>,
        sink: Arc<dyn UiSink>,
        discover: DiscoverFn,
    ) -> (WorkerState, mpsc::UnboundedReceiver<DiscoveryDone>) {
        let (mut state, discovery_rx) = test_state(engine, sink, discover);
        state.preserve_test_engine = true;
        state.auto_fetch_versions = true;
        state.modrinth_hash_notice_accepted = true;
        (state, discovery_rx)
    }

    #[tokio::test]
    async fn selected_release_channel_is_sent_to_checks_and_plans() {
        struct ChannelEngine(std::sync::Mutex<Vec<EngineCommand>>);
        impl Engine for ChannelEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                self.0.lock().unwrap().push(command);
                let (tx, rx) = mpsc::channel(2);
                let _ = tx.try_send(Event::Completed);
                rx
            }
        }
        let engine = Arc::new(ChannelEngine(std::sync::Mutex::new(Vec::new())));
        let (mut state, mut rx) = test_state_mock(
            engine.clone(),
            Arc::new(RecordingSink::new()),
            Arc::new(Vec::new),
        );
        let temp = tempfile::tempdir().unwrap();
        state.instances = vec![Instance {
            id: "src".into(),
            name: "Source".into(),
            root: temp.path().into(),
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.20.1".into(),
                data_version: None,
            },
        }];
        state.current_instance_id = Some("src".into());
        state.selected_target_version = Some(state.instances[0].version.clone());
        state.handle_command(ControllerCommand::SetReleaseChannel(1));
        drain_all(&mut state, &mut rx).await;
        assert!(engine.0.lock().unwrap().iter().any(|command| matches!(
            command,
            EngineCommand::CheckModUpdates {
                release_channel: carryover_types::ReleaseChannel::Beta,
                ..
            }
        )));
        state.mods = vec![ModInfo {
            file_name: "mod.jar".into(),
            project_id: Some("project".into()),
            installed_version_id: None,
            id: "mod".into(),
            name: "Mod".into(),
            installed: "1".into(),
            status: UpdateStatus::Available {
                version: "2".into(),
                version_id: "v2".into(),
                file_name: "mod2.jar".into(),
                url: "https://example.invalid".into(),
                sha512: "a".repeat(128),
            },
        }];
        state.checked_mods.insert(mod_key(&state.mods[0]));
        state.mods_loaded_for = Some(("src".into(), state.instances[0].version.clone()));
        assert_eq!(
            state.update_request().unwrap().release_channel,
            carryover_types::ReleaseChannel::Beta
        );
    }

    #[tokio::test]
    async fn load_and_select_instances_tracks_current_instance() {
        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) = test_state_mock(
            Arc::new(MockEngine::default()),
            sink.clone(),
            Arc::new(Vec::new),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        assert_eq!(state.active_receivers.len(), 1);
        drain_all(&mut state, &mut disc_rx).await;
        assert!(state.active_receivers.is_empty());

        state.handle_command(ControllerCommand::SelectInstance("prism".into()));
        drain_all(&mut state, &mut disc_rx).await;
        let updates = sink.take();
        let last_inst = updates
            .iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Instances(view) => Some(view),
                _ => None,
            })
            .unwrap();
        assert!(!last_inst.loading);
        assert_eq!(last_inst.error, None);
        assert!(last_inst.has_current);
        assert_eq!(last_inst.current_name, "Survival");
        assert_eq!(last_inst.current_meta, "Fabric 1.20.1 · Prism");
        assert_eq!(last_inst.items.len(), 3);
        assert!(
            last_inst
                .items
                .iter()
                .find(|i| i.id == "prism")
                .unwrap()
                .selected
        );
        assert!(
            !last_inst
                .items
                .iter()
                .find(|i| i.id == "vanilla")
                .unwrap()
                .selected
        );
    }

    #[tokio::test]
    async fn mod_update_check_target_versions_and_checkbox_toggles() {
        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) = test_state_mock(
            Arc::new(MockEngine::default()),
            sink.clone(),
            Arc::new(Vec::new),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;
        state.handle_command(ControllerCommand::SelectInstance("prism".into()));
        drain_all(&mut state, &mut disc_rx).await;
        sink.take();

        // Initial check for 1.20.1: sodium available (checked), lithium current, oldmap no-build
        state.handle_command(ControllerCommand::SelectTargetVersion("1.21.4".into()));
        drain_all(&mut state, &mut disc_rx).await;

        let updates = sink.take();
        let mods_view = updates
            .iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Mods(view) => Some(view),
                _ => None,
            })
            .unwrap();

        assert!(!mods_view.loading);
        assert_eq!(mods_view.target_version, "1.21.4");
        assert_eq!(mods_view.rows.len(), 4);
        let names: Vec<&str> = mods_view
            .rows
            .iter()
            .map(|r| r.info.name.as_str())
            .collect();
        assert_eq!(mods_view.rows[0].status_tooltip, "Invalid ZIP archive");
        assert_eq!(names, ["broken.jar", "Lithium", "Old Map", "Sodium"]);
        assert_eq!(mods_view.selected_count, 0);

        let sodium = mods_view
            .rows
            .iter()
            .find(|r| r.info.id == "sodium")
            .unwrap();
        assert_eq!(sodium.status_kind, ModStatusKind::NoBuild);
        assert_eq!(sodium.alternatives, "Embeddium");
        assert!(!sodium.checked);

        // Toggle checkbox on sodium
        state.handle_command(ControllerCommand::ToggleMod(sodium.id.clone()));
        let updates = sink.take();
        let toggled_view = match updates.last().unwrap() {
            UiUpdate::Mods(view) => view,
            other => panic!("unexpected update: {other:?}"),
        };
        assert_eq!(toggled_view.selected_count, 1);
        assert!(
            toggled_view
                .rows
                .iter()
                .find(|r| r.info.id == "sodium")
                .unwrap()
                .checked
        );
    }

    #[tokio::test]
    async fn engine_error_surfaces_in_banner_and_home_error_state() {
        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) =
            test_state_mock(Arc::new(FailingEngine), sink.clone(), Arc::new(Vec::new));

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let updates = sink.take();
        assert!(updates.iter().any(|u| {
            matches!(
                u,
                UiUpdate::Error(Some(msg)) if msg.contains("Show details") && !msg.contains("simulated scan error")
            )
        }));
        assert!(updates.iter().any(|u| {
            matches!(
                u,
                UiUpdate::ErrorDetails(Some(details)) if details.contains("simulated scan error")
            )
        }));
        let last = match updates.last().unwrap() {
            UiUpdate::Instances(view) => view,
            other => panic!("unexpected update: {other:?}"),
        };
        assert!(!last.loading);
        assert!(last
            .error
            .as_deref()
            .is_some_and(|m| m.contains("Show details") && !m.contains("simulated scan error")));
        assert!(last
            .error_details
            .as_deref()
            .is_some_and(|d| d.contains("simulated scan error")));
    }

    #[tokio::test]
    async fn reset_settings_reloads_discovered_instances() {
        let sink = Arc::new(RecordingSink::new());
        let discovered = Instance {
            id: "game-discovered".into(),
            name: "Prism Fabric".into(),
            root: PathBuf::from("/tmp/fake-prism"),
            launcher: Launcher::Prism,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.20.1".into(),
                data_version: None,
            },
        };
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || vec![discovered.clone()]),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;
        state.handle_command(ControllerCommand::SelectInstance("game-discovered".into()));
        assert_eq!(
            state.current_instance_id.as_deref(),
            Some("game-discovered")
        );

        state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
        drain_all(&mut state, &mut disc_rx).await;
        assert!(state.modrinth_hash_notice_accepted);

        sink.take();
        state.handle_command(ControllerCommand::ResetSettings);
        drain_all(&mut state, &mut disc_rx).await;
        assert!(!state.modrinth_hash_notice_accepted);
        let real_instances = sink
            .take()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Instances(view) => Some(view),
                _ => None,
            })
            .unwrap();
        assert_eq!(real_instances.items.len(), 1);
        assert_eq!(real_instances.items[0].id, "game-discovered");
    }

    #[tokio::test]
    async fn add_folder_validates_mods_subfolder_and_remove_keeps_disk_untouched() {
        let base =
            std::env::temp_dir().join(format!("carryover-ui-add-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let invalid_dir = base.join("no-mods");
        let valid_dir = base.join("CustomPack");
        std::fs::create_dir_all(&invalid_dir).unwrap();
        std::fs::create_dir_all(valid_dir.join("mods")).unwrap();

        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) = test_state(
            Arc::new(MockEngine::default()),
            sink.clone(),
            Arc::new(Vec::new),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;
        sink.take();

        // Missing mods subfolder reports an error without opening the dialog
        state.handle_command(ControllerCommand::PickedFolder(Some(invalid_dir.clone())));
        let updates = sink.take();
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::Error(Some(msg)) if msg.contains("no 'mods' subfolder")
        )));
        assert!(!updates
            .iter()
            .any(|u| matches!(u, UiUpdate::AddFolderDialog(d) if d.open)));

        // Valid folder opens dialog with folder name default, then Confirm adds it
        state.handle_command(ControllerCommand::PickedFolder(Some(valid_dir.clone())));
        let updates = sink.take();
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::AddFolderDialog(d) if d.open && d.default_name == "CustomPack"
        )));

        state.handle_command(ControllerCommand::ConfirmAddFolder {
            name: "My Custom Pack".into(),
            loader: "Fabric".into(),
            version: "1.20.1".into(),
        });
        drain_all(&mut state, &mut disc_rx).await;

        let updates = sink.take();
        let added = updates
            .iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Instances(view) => Some(view),
                _ => None,
            })
            .unwrap();
        assert_eq!(added.items.len(), 1);
        assert_eq!(added.items[0].name, "My Custom Pack");
        assert_eq!(added.items[0].loader, "Fabric");
        assert_eq!(added.items[0].version, "1.20.1");
        assert_eq!(added.items[0].launcher, "Folder");
        assert!(added.items[0].removable);
        let added_id = added.items[0].id.clone();

        // Remove removes from list only and never touches disk
        state.handle_command(ControllerCommand::RemoveInstance(added_id));
        drain_all(&mut state, &mut disc_rx).await;
        let updates = sink.take();
        let after_remove = updates
            .iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Instances(view) => Some(view),
                _ => None,
            })
            .unwrap();
        assert!(after_remove.items.is_empty());
        assert!(valid_dir.join("mods").is_dir());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn unresolved_loader_or_version_blocks_update_check_until_confirmed() {
        let base =
            std::env::temp_dir().join(format!("carryover-ui-unresolved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join(".minecraft");
        std::fs::create_dir_all(root.join("mods")).unwrap();

        let unresolved = Instance {
            id: "game-unresolved".into(),
            name: "Minecraft".into(),
            root: root.clone(),
            launcher: Launcher::Vanilla,
            loader: Loader::Unknown,
            version: McVersion {
                release: "unknown".into(),
                data_version: None,
            },
        };

        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) = test_state(
            Arc::new(MockEngine::default()),
            sink.clone(),
            Arc::new(move || vec![unresolved.clone()]),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;
        sink.take();

        // Selecting unresolved instance blocks mod checks and opens metadata confirmation dialog
        state.handle_command(ControllerCommand::SelectInstance("game-unresolved".into()));
        assert!(state.active_receivers.is_empty());
        let updates = sink.take();
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::Mods(view) if view.current_instance_unresolved
        )));
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::ConfirmMetadataDialog(d) if d.open
        )));

        // RefreshMods remains blocked while unresolved
        state.handle_command(ControllerCommand::RefreshMods);
        assert!(state.active_receivers.is_empty());

        // Confirming loader + version rebuilds RealEngine with corrected Instance
        state.handle_command(ControllerCommand::ConfirmMetadata {
            loader: "Fabric".into(),
            version: "1.20.1".into(),
        });
        drain_all(&mut state, &mut disc_rx).await;
        let updates = sink.take();
        let inst_view = updates
            .iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Instances(view) => Some(view),
                _ => None,
            })
            .unwrap();
        assert_eq!(inst_view.items[0].loader, "Fabric");
        assert_eq!(inst_view.items[0].version, "1.20.1");
        assert!(!inst_view.items[0].unresolved_metadata);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn real_mode_gates_first_check_with_hash_notice_and_formats_unknown_and_file_errors() {
        let base =
            std::env::temp_dir().join(format!("carryover-ui-real-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("RealPack");
        std::fs::create_dir_all(root.join("mods")).unwrap();
        // Write a corrupt .jar so RealEngine's scanner surfaces an unreadable entry without network calls
        std::fs::write(root.join("mods").join("broken.jar"), b"not-a-zip").unwrap();

        let inst = Instance {
            id: "game-realpack".into(),
            name: "RealPack".into(),
            root: root.clone(),
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.20.1".into(),
                data_version: None,
            },
        };

        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || vec![inst.clone()]),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;
        state.handle_command(ControllerCommand::SelectInstance("game-realpack".into()));
        // Still on Home: no check sent, no notice opened prematurely
        assert!(state.active_receivers.is_empty());
        sink.take();

        // Navigating to Mods opens the first-check Modrinth hash notice without calling engine
        state.handle_command(ControllerCommand::Navigate(Screen::Mods));
        assert!(state.active_receivers.is_empty());
        let updates = sink.take();
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::Mods(view) if view.hash_notice_open
        )));

        // Cancel dismisses notice without running CheckModUpdates
        state.handle_command(ControllerCommand::CancelModrinthHashNotice);
        assert!(state.active_receivers.is_empty());

        // Refresh re-opens notice until accepted; Continue runs CheckModUpdates against RealEngine
        state.handle_command(ControllerCommand::RefreshMods);
        assert!(state.active_receivers.is_empty());
        state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
        assert_eq!(state.active_receivers.len(), 1);
        drain_all(&mut state, &mut disc_rx).await;

        let updates = sink.take();
        let view = updates
            .iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Mods(view) => Some(view),
                _ => None,
            })
            .unwrap();
        assert!(!view.hash_notice_open);
        assert_eq!(
            view.file_errors_summary,
            "Could not read 1 mod file(s): broken.jar"
        );
        assert_eq!(view.rows.len(), 1);
        assert!(!view.rows[0].status_tooltip.is_empty());
        assert_eq!(view.rows[0].info.file_name, "broken.jar");
        assert_eq!(view.rows[0].status_text, "Could not read mod file");
        assert_eq!(view.rows[0].status_kind, ModStatusKind::Incompatible);

        // Normal Unknown mod (not unreadable) displays "Not found on Modrinth" + CurseForge tooltip
        let (text, kind, tooltip, _) = format_mod_status_view(
            &ModInfo {
                file_name: "some-cf-mod".into(),
                project_id: None,
                installed_version_id: None,
                id: "some-cf-mod".into(),
                name: "CF Mod".into(),
                installed: "1.0.0".into(),
                status: UpdateStatus::Unknown,
            },
            Some(Loader::Fabric),
        );
        assert_eq!(text, "Not found on Modrinth");
        assert_eq!(kind, ModStatusKind::Unknown);
        assert_eq!(
            tooltip,
            "Some mods are only published on CurseForge, so they can't be checked yet."
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn status_and_instance_formatting_cover_all_variants() {
        let inst = Instance {
            id: "folder".into(),
            name: "建築".into(),
            root: PathBuf::from("Games/建築"),
            launcher: Launcher::Folder,
            loader: Loader::Quilt,
            version: McVersion {
                release: "1.21".into(),
                data_version: Some(3953),
            },
        };
        assert_eq!(format_loader(inst.loader), "Quilt");
        assert_eq!(format_launcher(inst.launcher), "Folder");

        assert_eq!(
            format_mod_status(&UpdateStatus::Current),
            ("Up to date".into(), ModStatusKind::Current, String::new())
        );
        assert_eq!(
            format_mod_status(&UpdateStatus::Available {
                version_id: "build".into(),
                file_name: "target.jar".into(),
                url: "https://example.invalid/target.jar".into(),
                sha512: "a".repeat(128),
                version: "0.6.0".into()
            }),
            ("0.6.0".into(), ModStatusKind::Available, String::new())
        );
        assert_eq!(
            format_mod_status(&UpdateStatus::NoBuildForTarget {
                alternatives: ["embeddium", "rubidium"]
                    .map(|title| carryover_types::Alternative {
                        title: title.into(),
                        project_id: format!("id-{title}"),
                        url: None
                    })
                    .to_vec()
            }),
            (
                "No build for target version".into(),
                ModStatusKind::NoBuild,
                "embeddium, rubidium".into()
            )
        );
        assert_eq!(
            format_mod_status(&UpdateStatus::Unknown),
            ("Unknown".into(), ModStatusKind::Unknown, String::new())
        );

        assert_eq!(
            strip_loader_prefix("fabric-0.5.11", Some(Loader::Fabric)),
            "0.5.11"
        );
        assert_eq!(
            strip_loader_prefix("Fabric-0.5.11", Some(Loader::Fabric)),
            "0.5.11"
        );
        assert_eq!(
            strip_loader_prefix("quilt-1.2.3", Some(Loader::Fabric)),
            "quilt-1.2.3"
        );
        assert_eq!(
            strip_loader_prefix("0.5.11", Some(Loader::Fabric)),
            "0.5.11"
        );

        let mut summary_mods: Vec<ModInfo> = (0..20)
            .map(|i| ModInfo {
                file_name: format!("ok-{i}"),
                project_id: None,
                installed_version_id: None,
                id: format!("ok-{i}"),
                name: format!("Mod {i}"),
                installed: "1.0.0".into(),
                status: UpdateStatus::Current,
            })
            .collect();
        summary_mods.push(ModInfo {
            file_name: "up".into(),
            project_id: None,
            installed_version_id: None,
            id: "up".into(),
            name: "Updatable".into(),
            installed: "1.0.0".into(),
            status: UpdateStatus::Available {
                version_id: "build".into(),
                file_name: "target.jar".into(),
                url: "https://example.invalid/target.jar".into(),
                sha512: "a".repeat(128),
                version: "fabric-1.1.0".into(),
            },
        });
        summary_mods.push(ModInfo {
            file_name: "cf".into(),
            project_id: None,
            installed_version_id: None,
            id: "cf".into(),
            name: "CF".into(),
            installed: "1.0.0".into(),
            status: UpdateStatus::Unknown,
        });
        summary_mods.push(ModInfo {
            file_name: "broken.jar".into(),
            project_id: None,
            installed_version_id: None,
            id: "broken.jar".into(),
            name: "broken.jar".into(),
            installed: String::new(),
            status: UpdateStatus::Unreadable {
                reason: "Invalid archive".into(),
            },
        });
        assert_eq!(
            format_mods_summary(&summary_mods),
            "23 mods: 20 up to date, 1 update available, 1 not found, 1 could not be read"
        );
        let (avail_text, _, _, _) = format_mod_status_view(&summary_mods[20], Some(Loader::Fabric));
        assert_eq!(avail_text, "1.1.0");
    }

    #[tokio::test]
    async fn alternatives_column_tracks_current_rows() {
        let (mut state, mut disc_rx) = test_state_mock(
            Arc::new(MockEngine::default()),
            Arc::new(RecordingSink::new()),
            Arc::new(Vec::new),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;
        state.handle_command(ControllerCommand::SelectInstance("prism".into()));
        drain_all(&mut state, &mut disc_rx).await;
        assert!(state.build_mods_view().has_alternatives);

        let index = state
            .mods
            .iter()
            .position(|m| matches!(m.status, UpdateStatus::NoBuildForTarget { .. }))
            .unwrap();
        let row = state.mods.remove(index);
        assert!(!state.mods.is_empty());
        assert!(!state.build_mods_view().has_alternatives);
        state.mods.push(row);
        assert!(state.build_mods_view().has_alternatives);
    }

    #[tokio::test]
    async fn select_all_updatable_and_select_none_update_checkboxes() {
        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) = test_state_mock(
            Arc::new(MockEngine::default()),
            sink.clone(),
            Arc::new(Vec::new),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;
        state.handle_command(ControllerCommand::SelectInstance("prism".into()));
        drain_all(&mut state, &mut disc_rx).await;
        sink.take();

        state.handle_command(ControllerCommand::SelectNoMods);
        let none_view = match sink.take().pop().unwrap() {
            UiUpdate::Mods(v) => v,
            other => panic!("unexpected update: {other:?}"),
        };
        assert_eq!(none_view.selected_count, 0);
        assert_eq!(none_view.updatable_count, 1);

        state.handle_command(ControllerCommand::SelectAllUpdatableMods);
        let all_view = match sink.take().pop().unwrap() {
            UiUpdate::Mods(v) => v,
            other => panic!("unexpected update: {other:?}"),
        };
        assert_eq!(all_view.selected_count, 1);
        assert!(
            all_view
                .rows
                .iter()
                .find(|r| r.info.id == "sodium")
                .unwrap()
                .checked
        );
    }

    #[tokio::test]
    async fn phase0_real_mod_update_flow_gates_execution_pairs_delete_and_cancels_cleanly() {
        use carryover_types::{
            Action, ActionKind, ConflictPolicy, Destination, ModSelection, PlanRequest,
        };

        struct StubRealFlowEngine {
            inst: Instance,
            cmds: Mutex<Vec<EngineCommand>>,
            cancelled: Mutex<bool>,
            deleted: Mutex<bool>,
        }

        impl Engine for StubRealFlowEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                self.cmds.lock().unwrap().push(command.clone());
                let (tx, rx) = mpsc::channel(16);
                match command {
                    EngineCommand::CheckModUpdates { .. } => {
                        let _ = tx.try_send(Event::Mods(vec![ModInfo {
                            id: "sodium".into(),
                            name: "Sodium".into(),
                            installed: "0.5.11".into(),
                            file_name: "sodium-0.5.11.jar".into(),
                            project_id: Some("AANobbMI".into()),
                            installed_version_id: Some("old-ver".into()),
                            status: UpdateStatus::Available {
                                version: "0.6.0".into(),
                                version_id: "new-ver".into(),
                                file_name: "sodium-0.6.0.jar".into(),
                                url: "https://example.invalid/sodium-0.6.0.jar".into(),
                                sha512: "a".repeat(128),
                            },
                        }]));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::Plan(request) => {
                        let _ = tx.try_send(Event::PlanReady(Plan {
                            fingerprint: "fp-1".into(),
                            request,
                            actions: vec![
                                Action {
                                    id: "mod:sodium-0.5.11.jar".into(),
                                    category: Category::Mods,
                                    kind: ActionKind::Download {
                                        project_id: "AANobbMI".into(),
                                        version_id: "new-ver".into(),
                                        sha: "a".repeat(128),
                                        url: "https://example.invalid/sodium-0.6.0.jar".into(),
                                    },
                                    source: "mods/sodium-0.5.11.jar".into(),
                                    destination: "mods/sodium-0.6.0.jar".into(),
                                    size_bytes: 4096,
                                    selected: true,
                                },
                                Action {
                                    id: "retire:sodium-0.5.11.jar".into(),
                                    category: Category::Mods,
                                    kind: ActionKind::Delete,
                                    source: PathBuf::new(),
                                    destination: "mods/sodium-0.5.11.jar".into(),
                                    size_bytes: 0,
                                    selected: true,
                                },
                            ],
                            warnings: vec![],
                        }));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::Cancel { .. } => {
                        *self.cancelled.lock().unwrap() = true;
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::ListSnapshots => {
                        let rows = if *self.deleted.lock().unwrap() {
                            Vec::new()
                        } else {
                            vec![SnapshotInfo {
                                destination_root: Some(self.inst.root.clone()),
                                created_new_instance: false,
                                id: "snap-real".into(),
                                name: self.inst.id.clone(),
                                created_at_unix_secs: 1_700_000_000,
                                completed_count: 1,
                                failed_count: 0,
                                backup_bytes: 4096,
                                written_bytes: 4096,
                                can_undo: true,
                            }]
                        };
                        let _ = tx.try_send(Event::Snapshots(rows));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::Undo { snapshot_id } => {
                        let _ = tx.try_send(Event::Started {
                            operation_id: "op-undo".into(),
                            total_actions: 1,
                            total_bytes: 0,
                        });
                        let _ = tx.try_send(Event::Report(Report {
                            completed: vec!["retire:sodium-0.5.11.jar".into()],
                            failed: vec![],
                            snapshot_id: Some(snapshot_id),
                            resolved_destinations: Default::default(),
                        }));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::DeleteSnapshot { force, .. } => {
                        if !force {
                            let _ = tx.try_send(Event::Error(EngineError::Failed(
                                "snapshot has outstanding changes".into(),
                            )));
                        } else {
                            *self.deleted.lock().unwrap() = true;
                            let _ = tx.try_send(Event::Completed);
                        }
                    }
                    _ => {
                        let _ = tx.try_send(Event::Completed);
                    }
                }
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let inst_dir = tmp.path().join("pack");
        std::fs::create_dir_all(inst_dir.join("mods")).unwrap();
        let inst = Instance {
            id: "pack".into(),
            name: "Pack".into(),
            root: inst_dir.clone(),
            launcher: Launcher::Folder,
            version: McVersion {
                release: "1.21.1".into(),
                data_version: None,
            },
            loader: Loader::Fabric,
        };
        let sink = Arc::new(RecordingSink::new());
        let inst_disc = inst.clone();
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || vec![inst_disc.clone()]),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let stub = Arc::new(StubRealFlowEngine {
            inst: inst.clone(),
            cmds: Mutex::new(Vec::new()),
            cancelled: Mutex::new(false),
            deleted: Mutex::new(false),
        });
        state.swap_engine(stub.clone());

        state.handle_command(ControllerCommand::Navigate(Screen::Mods));
        state.handle_command(ControllerCommand::SelectInstance(inst.id.clone()));
        assert!(state.hash_notice_open);
        state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
        drain_all(&mut state, &mut disc_rx).await;

        sink.take();
        state.handle_command(ControllerCommand::UpdateSelected);
        drain_all(&mut state, &mut disc_rx).await;

        // Plan navigated to Screen::Migrate and showed Review with 1 paired row + exact path.
        assert_eq!(state.current_screen, Screen::Migrate);
        let review_view = sink
            .take()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Review(Some(v)) => Some(v),
                _ => None,
            })
            .unwrap();
        assert_eq!(review_view.actions.len(), 1);
        assert_eq!(review_view.replacements, 1);
        assert_eq!(review_view.root, review::path(&inst_dir));

        let plan_req = stub
            .cmds
            .lock()
            .unwrap()
            .iter()
            .find_map(|c| match c {
                EngineCommand::Plan(r) => Some(r.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            plan_req,
            PlanRequest {
                release_channel: Default::default(),
                server_remap: Default::default(),
                from: "pack".into(),
                to: Destination::Existing("pack".into()),
                include: vec![Category::Mods],
                target_version: Some(McVersion {
                    release: "1.21.1".into(),
                    data_version: None,
                }),
                mod_selection: Some(vec![ModSelection {
                    file_name: "sodium-0.5.11.jar".into(),
                    project_id: "AANobbMI".into(),
                }]),
                conflict_policy: ConflictPolicy::Overwrite,
            }
        );

        // Execute requires closed == true in MyFolders mode.
        let rev = state.review_revision;
        state.handle_command(ControllerCommand::Execute(false, false, rev));
        assert!(state.executing.is_none());

        // Inject a controlled Execute stream so we can verify EngineCommand::Cancel + Report + duplicate notice.
        let (exec_tx, exec_rx) = mpsc::channel(8);
        let exec_id = state.next_op_id;
        state.next_op_id += 1;
        state.run_engine = Some(stub.clone());
        let plan = state.plan.take().unwrap();
        state.run = Run::migration(&plan);
        state.report = None;
        state.executing = Some(exec_id);
        state.active_receivers.insert(
            exec_id,
            ActiveOperation {
                kind: OpKind::Execute,
                rx: exec_rx,
            },
        );
        state.clear_review();

        exec_tx
            .send(Event::Started {
                operation_id: "op-real".into(),
                total_actions: 2,
                total_bytes: 4096,
            })
            .await
            .unwrap();
        let (id, ev) = poll_next_event(&mut state).await.unwrap();
        state.handle_event(id, ev.unwrap());

        state.handle_command(ControllerCommand::CancelRun);
        // Original execute receiver must stay open while EngineCommand::Cancel is submitted.
        assert!(!exec_tx.is_closed());
        assert!(stub.cmds.lock().unwrap().iter().any(|c| matches!(
            c,
            EngineCommand::Cancel { operation_id } if operation_id == "op-real"
        )));

        exec_tx
            .send(Event::Report(Report {
                completed: vec!["mod:sodium-0.5.11.jar".into()],
                failed: vec![],
                snapshot_id: Some("snap-real".into()),
                resolved_destinations: Default::default(),
            }))
            .await
            .unwrap();
        exec_tx
            .send(Event::Error(EngineError::Failed(
                "operation cancelled".into(),
            )))
            .await
            .unwrap();
        drop(exec_tx);
        drain_all(&mut state, &mut disc_rx).await;

        assert!(stub
            .cmds
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, EngineCommand::ListSnapshots)));
        let report_view = sink
            .take()
            .into_iter()
            .find_map(|u| match u {
                UiUpdate::Result(v) => Some(v),
                _ => None,
            })
            .unwrap();
        assert!(report_view.duplicate);
        assert_eq!(report_view.snapshot, "snap-real");

        let approved_path = review::path(
            crate::backups::snapshot_path(&state.snapshots[0], &state.instances).unwrap(),
        );
        // Undo requires closed == true.
        state.handle_command(ControllerCommand::Undo(
            "snap-real".into(),
            approved_path.clone(),
            false,
        ));
        assert!(state.executing.is_none());
        state.handle_command(ControllerCommand::Undo(
            "snap-real".into(),
            approved_path.clone(),
            true,
        ));
        assert!(state.run.undo);
        drain_all(&mut state, &mut disc_rx).await;

        // DeleteBackup requires closed == true; with force=false hits protection and marks snapshot protected; force=true removes it.
        sink.take();
        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-real".into(),
            approved_path.clone(),
            false,
            false,
        ));
        assert!(!stub
            .cmds
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, EngineCommand::DeleteSnapshot { .. })));
        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-real".into(),
            approved_path.clone(),
            false,
            true,
        ));
        drain_all(&mut state, &mut disc_rx).await;
        assert_eq!(state.protected.as_deref(), Some("snap-real"));
        assert!(sink
            .take()
            .iter()
            .any(|u| matches!(u, UiUpdate::Protected(id) if id == "snap-real")));

        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-real".into(),
            approved_path.clone(),
            true,
            false,
        ));
        assert!(!state.snapshots.is_empty());
        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-real".into(),
            approved_path.clone(),
            true,
            true,
        ));
        drain_all(&mut state, &mut disc_rx).await;
        assert!(state.snapshots.is_empty());
    }

    #[tokio::test]
    async fn phase0_unsafe_update_plan_and_gamerunning_and_new_parent_are_handled() {
        use carryover_types::{Action, ActionKind, ConflictPolicy, Destination, PlanRequest};

        let tmp = tempfile::tempdir().unwrap();
        let inst_dir = tmp.path().join("pack");
        let parent_dir = tmp.path().join("new-instances");
        std::fs::create_dir_all(inst_dir.join("mods")).unwrap();
        std::fs::create_dir_all(&parent_dir).unwrap();
        let inst = Instance {
            id: "pack".into(),
            name: "Pack".into(),
            root: inst_dir,
            launcher: Launcher::Folder,
            version: McVersion {
                release: "1.21.1".into(),
                data_version: None,
            },
            loader: Loader::Fabric,
        };
        let sink = Arc::new(RecordingSink::new());
        let inst_disc = inst.clone();
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || vec![inst_disc.clone()]),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        // Configure folder for new instances and verify RealEngine rebuild + emitted Parent update.
        sink.take();
        state.handle_command(ControllerCommand::ChooseParent);
        state.handle_command(ControllerCommand::PickedFolder(Some(parent_dir.clone())));
        drain_all(&mut state, &mut disc_rx).await;
        assert_eq!(state.new_parent.as_deref(), Some(parent_dir.as_path()));
        assert!(sink.take().iter().any(|u| matches!(
            u,
            UiUpdate::Parent(p, true) if *p == review::path(&parent_dir)
        )));

        // Inject an orphaned Delete in an in-place Mods plan and verify UNSAFE block.
        let bad_req = PlanRequest {
            release_channel: Default::default(),
            server_remap: Default::default(),
            from: "pack".into(),
            to: Destination::Existing("pack".into()),
            include: vec![Category::Mods],
            target_version: Some(inst.version.clone()),
            mod_selection: None,
            conflict_policy: ConflictPolicy::Overwrite,
        };
        let bad_plan = Plan {
            fingerprint: "fp-bad".into(),
            request: bad_req.clone(),
            actions: vec![Action {
                id: "retire:orphan.jar".into(),
                category: Category::Mods,
                kind: ActionKind::Delete,
                source: PathBuf::new(),
                destination: "mods/orphan.jar".into(),
                size_bytes: 0,
                selected: true,
            }],
            warnings: vec![],
        };
        let (plan_tx, plan_rx) = mpsc::channel(4);
        let plan_id = state.next_op_id;
        state.next_op_id += 1;
        state.requested = Some(bad_req);
        state.planning = Some(plan_id);
        state.active_receivers.insert(
            plan_id,
            ActiveOperation {
                kind: OpKind::Plan,
                rx: plan_rx,
            },
        );
        plan_tx.send(Event::PlanReady(bad_plan)).await.unwrap();
        plan_tx.send(Event::Completed).await.unwrap();
        drop(plan_tx);
        sink.take();
        drain_all(&mut state, &mut disc_rx).await;
        assert!(state.plan.is_none());
        assert!(sink.take().iter().any(|u| matches!(
            u,
            UiUpdate::Error(Some(msg)) if msg.contains(review::UNSAFE)
        )));

        // Verify GameRunning refusal adds clear user guidance in Result outcome.
        let (exec_tx, exec_rx) = mpsc::channel(4);
        let exec_id = state.next_op_id;
        state.next_op_id += 1;
        state.executing = Some(exec_id);
        state.run = Run::default();
        state.active_receivers.insert(
            exec_id,
            ActiveOperation {
                kind: OpKind::Execute,
                rx: exec_rx,
            },
        );
        exec_tx
            .send(Event::Warning(Warning::GameRunning))
            .await
            .unwrap();
        exec_tx
            .send(Event::Error(EngineError::Failed(
                "instance lock active".into(),
            )))
            .await
            .unwrap();
        drop(exec_tx);
        sink.take();
        drain_all(&mut state, &mut disc_rx).await;
        let result_view = sink
            .take()
            .into_iter()
            .find_map(|u| match u {
                UiUpdate::Result(v) => Some(v),
                _ => None,
            })
            .unwrap();
        assert!(result_view
            .outcome
            .starts_with("Minecraft looks like it's running. Close it and try again."));
    }

    #[tokio::test]
    async fn mods_update_allows_same_version_and_blocks_cross_version_with_migrate_prefill() {
        use carryover_types::{Action, ActionKind};

        struct TargetGateEngine {
            plans: Mutex<Vec<carryover_types::PlanRequest>>,
        }

        impl Engine for TargetGateEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                let (tx, rx) = mpsc::channel(8);
                match command {
                    EngineCommand::CheckModUpdates { .. } => {
                        let _ = tx.try_send(Event::Mods(vec![ModInfo {
                            id: "sodium".into(),
                            name: "Sodium".into(),
                            installed: "0.5.11".into(),
                            file_name: "sodium-0.5.11.jar".into(),
                            project_id: Some("AANobbMI".into()),
                            installed_version_id: Some("old-ver".into()),
                            status: UpdateStatus::Available {
                                version: "0.6.0".into(),
                                version_id: "new-ver".into(),
                                file_name: "sodium-0.6.0.jar".into(),
                                url: "https://example.invalid/sodium-0.6.0.jar".into(),
                                sha512: "a".repeat(128),
                            },
                        }]));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::Plan(req) => {
                        self.plans.lock().unwrap().push(req.clone());
                        let _ = tx.try_send(Event::PlanReady(Plan {
                            fingerprint: "fp-same".into(),
                            request: req,
                            actions: vec![
                                Action {
                                    id: "mod:sodium-0.5.11.jar".into(),
                                    category: Category::Mods,
                                    kind: ActionKind::Download {
                                        project_id: "AANobbMI".into(),
                                        version_id: "new-ver".into(),
                                        sha: "a".repeat(128),
                                        url: "https://example.invalid/sodium-0.6.0.jar".into(),
                                    },
                                    source: PathBuf::from("mods/sodium-0.5.11.jar"),
                                    destination: PathBuf::from("mods/sodium-0.6.0.jar"),
                                    size_bytes: 2048,
                                    selected: true,
                                },
                                Action {
                                    id: "retire:sodium-0.5.11.jar".into(),
                                    category: Category::Mods,
                                    kind: ActionKind::Delete,
                                    source: PathBuf::new(),
                                    destination: PathBuf::from("mods/sodium-0.5.11.jar"),
                                    size_bytes: 0,
                                    selected: true,
                                },
                            ],
                            warnings: vec![],
                        }));
                        let _ = tx.try_send(Event::Completed);
                    }
                    _ => {
                        let _ = tx.try_send(Event::Completed);
                    }
                }
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let first_dir = tmp.path().join("pack-a");
        let second_dir = tmp.path().join("pack-b");
        std::fs::create_dir_all(first_dir.join("mods")).unwrap();
        std::fs::create_dir_all(second_dir.join("mods")).unwrap();
        let first = Instance {
            id: "pack-a".into(),
            name: "Pack A".into(),
            root: first_dir,
            launcher: Launcher::Folder,
            version: McVersion {
                release: "1.20.4".into(),
                data_version: None,
            },
            loader: Loader::Fabric,
        };
        let second = Instance {
            id: "pack-b".into(),
            name: "Pack B".into(),
            root: second_dir,
            launcher: Launcher::Folder,
            version: McVersion {
                release: "1.21.1".into(),
                data_version: None,
            },
            loader: Loader::Fabric,
        };

        let sink = Arc::new(RecordingSink::new());
        let disc = vec![first.clone(), second.clone()];
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || disc.clone()),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let engine = Arc::new(TargetGateEngine {
            plans: Mutex::new(Vec::new()),
        });
        state.swap_engine(engine.clone());

        // Case 1: target version equals instance release -> Update selected is offered and plans.
        state.handle_command(ControllerCommand::Navigate(Screen::Mods));
        state.handle_command(ControllerCommand::SelectInstance(second.id.clone()));
        state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
        drain_all(&mut state, &mut disc_rx).await;

        let same_view = state.build_mods_view();
        assert!(!same_view.target_differs);
        assert!(same_view.can_update);

        state.handle_command(ControllerCommand::UpdateSelected);
        drain_all(&mut state, &mut disc_rx).await;
        assert_eq!(engine.plans.lock().unwrap().len(), 1);
        assert!(state.plan.is_some());

        // Case 2: target version differs -> Update selected is blocked and Migrate opens pre-filled.
        state.handle_command(ControllerCommand::Navigate(Screen::Mods));
        state.handle_command(ControllerCommand::SelectTargetVersion("1.21.4".into()));
        drain_all(&mut state, &mut disc_rx).await;

        let diff_view = state.build_mods_view();
        assert!(diff_view.target_differs);
        assert!(!diff_view.can_update);

        state.handle_command(ControllerCommand::UpdateSelected);
        drain_all(&mut state, &mut disc_rx).await;
        assert_eq!(engine.plans.lock().unwrap().len(), 1);

        let expected_source_index = state
            .instances
            .iter()
            .position(|i| i.id == second.id)
            .unwrap() as i32;
        sink.take();
        state.handle_command(ControllerCommand::MigrateModsToNewInstance);
        assert_eq!(state.current_screen, Screen::Migrate);
        assert!(state.plan.is_none());

        let updates = sink.take();
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::MigratePrefill {
                source_index,
                target_version,
            } if *source_index == expected_source_index && target_version == "1.21.4"
        )));
        assert!(updates
            .iter()
            .any(|u| matches!(u, UiUpdate::ScreenChanged(Screen::Migrate))));
    }

    #[tokio::test]
    async fn minecraft_versions_filter_releases_by_default_and_handle_offline_fallback() {
        struct VersionStubEngine {
            offline: Mutex<bool>,
        }

        impl Engine for VersionStubEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                let (tx, rx) = mpsc::channel(8);
                match command {
                    EngineCommand::ListMinecraftVersions => {
                        if *self.offline.lock().unwrap() {
                            let _ = tx.try_send(Event::Error(EngineError::Failed(
                                "offline: network unreachable".into(),
                            )));
                        } else {
                            let _ = tx.try_send(Event::MinecraftVersions(vec![
                                MinecraftVersionInfo {
                                    version: McVersion {
                                        release: "25w02a".into(),
                                        data_version: None,
                                    },
                                    kind: VersionKind::Snapshot,
                                },
                                MinecraftVersionInfo {
                                    version: McVersion {
                                        release: "1.21.4".into(),
                                        data_version: Some(4189),
                                    },
                                    kind: VersionKind::Release,
                                },
                                MinecraftVersionInfo {
                                    version: McVersion {
                                        release: "1.21.1".into(),
                                        data_version: Some(3955),
                                    },
                                    kind: VersionKind::Release,
                                },
                            ]));
                            let _ = tx.try_send(Event::Completed);
                        }
                    }
                    EngineCommand::CheckModUpdates { .. } => {
                        let _ = tx.try_send(Event::Mods(vec![]));
                        let _ = tx.try_send(Event::Completed);
                    }
                    _ => {
                        let _ = tx.try_send(Event::Completed);
                    }
                }
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let inst_dir = tmp.path().join("pack");
        std::fs::create_dir_all(inst_dir.join("mods")).unwrap();
        let inst = Instance {
            id: "pack".into(),
            name: "Pack".into(),
            root: inst_dir,
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.21.1".into(),
                data_version: Some(3955),
            },
        };

        let sink = Arc::new(RecordingSink::new());
        let inst_disc = inst.clone();
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || vec![inst_disc.clone()]),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let stub = Arc::new(VersionStubEngine {
            offline: Mutex::new(false),
        });
        state.swap_engine(stub.clone());
        state.start_versions_load();
        // Should not call ListMinecraftVersions while auto_fetch_versions is false.
        assert!(state.active_receivers.is_empty());

        state.auto_fetch_versions = true;
        state.start_versions_load();
        drain_all(&mut state, &mut disc_rx).await;

        // Releases shown by default; snapshot omitted until toggled.
        state.handle_command(ControllerCommand::SelectInstance("pack".into()));
        let view_rel = state.build_mods_view();
        assert!(!view_rel.include_snapshots);
        assert_eq!(view_rel.target_versions, vec!["1.21.4", "1.21.1"]);
        assert!(view_rel.versions_offline_note.is_empty());

        // Enabling snapshots reveals 25w02a; disabling while snapshot is selected resets to instance release.
        state.handle_command(ControllerCommand::SetIncludeSnapshots(true));
        let view_snap = state.build_mods_view();
        assert!(view_snap.include_snapshots);
        assert_eq!(
            view_snap.target_versions,
            vec!["25w02a", "1.21.4", "1.21.1"]
        );
        state.handle_command(ControllerCommand::AcceptModrinthHashNotice);
        drain_all(&mut state, &mut disc_rx).await;
        state.handle_command(ControllerCommand::SelectTargetVersion("25w02a".into()));
        drain_all(&mut state, &mut disc_rx).await;
        assert_eq!(
            state
                .selected_target_version
                .as_ref()
                .map(|v| v.release.as_str()),
            Some("25w02a")
        );

        state.handle_command(ControllerCommand::SetIncludeSnapshots(false));
        drain_all(&mut state, &mut disc_rx).await;
        assert_eq!(
            state
                .selected_target_version
                .as_ref()
                .map(|v| v.release.as_str()),
            Some("1.21.1")
        );

        // Offline error preserves cached versions and displays offline notice.
        *stub.offline.lock().unwrap() = true;
        state.start_versions_load();
        drain_all(&mut state, &mut disc_rx).await;
        let cached_offline = state.build_mods_view();
        assert_eq!(cached_offline.target_versions, vec!["1.21.4", "1.21.1"]);
        assert_eq!(
            cached_offline.versions_offline_note,
            "Offline: using cached Minecraft versions."
        );

        // Fresh offline state with no cache falls back to instance versions and says so.
        state.all_versions.clear();
        state.versions_offline_note.clear();
        state.start_versions_load();
        drain_all(&mut state, &mut disc_rx).await;
        let inst_offline = state.build_mods_view();
        assert_eq!(inst_offline.target_versions, vec!["1.21.1"]);
        assert_eq!(
            inst_offline.versions_offline_note,
            "Offline: using versions from your instances."
        );
    }

    #[tokio::test]
    async fn first_run_with_no_instances_starts_empty_and_keeps_real_engine() {
        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(Vec::new),
        );

        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        assert!(state.instances.is_empty());
        assert!(state.known_versions.is_empty());
        let inst_view = state.build_instances_view();
        assert!(inst_view.items.is_empty());
        assert!(!inst_view.loading);
        assert!(!inst_view.has_current);
        let mods_view = state.build_mods_view();
        assert!(!mods_view.has_current_instance);
        assert!(mods_view.target_versions.is_empty());
    }

    #[tokio::test]
    async fn migrate_detects_categories_on_source_selection_and_handles_loading_and_errors() {
        struct DetectStubEngine {
            fail: Mutex<bool>,
            calls: Mutex<Vec<String>>,
        }

        impl Engine for DetectStubEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                let (tx, rx) = mpsc::channel(8);
                if let EngineCommand::Detect { instance } = command {
                    self.calls.lock().unwrap().push(instance.clone());
                    if *self.fail.lock().unwrap() {
                        let _ = tx.try_send(Event::Error(EngineError::Failed(
                            "permission denied reading saves".into(),
                        )));
                    } else {
                        let detected = if instance == "pack-a" {
                            vec![
                                DetectedCategory {
                                    category: Category::Worlds,
                                    entries: 2,
                                    files: 18,
                                    bytes: 42_000_000,
                                },
                                DetectedCategory {
                                    category: Category::Mods,
                                    entries: 4,
                                    files: 4,
                                    bytes: 3_100_000,
                                },
                            ]
                        } else {
                            vec![DetectedCategory {
                                category: Category::Options,
                                entries: 1,
                                files: 1,
                                bytes: 2048,
                            }]
                        };
                        let _ = tx.try_send(Event::Detected(detected));
                        let _ = tx.try_send(Event::Completed);
                    }
                } else {
                    let _ = tx.try_send(Event::Completed);
                }
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let dir_a = tmp.path().join("pack-a");
        let dir_b = tmp.path().join("pack-b");
        std::fs::create_dir_all(dir_a.join("mods")).unwrap();
        std::fs::create_dir_all(dir_b.join("mods")).unwrap();
        let inst_a = Instance {
            id: "pack-a".into(),
            name: "Pack A".into(),
            root: dir_a,
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.21.1".into(),
                data_version: Some(3955),
            },
        };
        let inst_b = Instance {
            id: "pack-b".into(),
            name: "Pack B".into(),
            root: dir_b,
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            },
        };

        let sink = Arc::new(RecordingSink::new());
        let disc = vec![inst_a.clone(), inst_b.clone()];
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || disc.clone()),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let engine = Arc::new(DetectStubEngine {
            fail: Mutex::new(false),
            calls: Mutex::new(Vec::new()),
        });
        state.swap_engine(engine.clone());

        sink.take();
        state.handle_command(ControllerCommand::Navigate(Screen::Migrate));
        assert!(state.detect_loading);
        assert!(sink.take().iter().any(|u| matches!(
            u,
            UiUpdate::MigrateDetect(view) if view.loading && view.error.is_none()
        )));

        drain_all(&mut state, &mut disc_rx).await;
        assert!(!state.detect_loading);
        assert_eq!(state.detect_loaded_for.as_deref(), Some("pack-a"));
        assert_eq!(state.detected_categories.len(), 2);
        let done_view = sink
            .take()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::MigrateDetect(v) => Some(v),
                _ => None,
            })
            .unwrap();
        assert!(!done_view.loading);
        assert!(done_view.error.is_none());
        assert_eq!(done_view.source_index, Some(0));

        // Selecting a different source triggers Detect for that instance.
        *engine.fail.lock().unwrap() = true;
        sink.take();
        state.handle_command(ControllerCommand::SelectMigrateSource(1));
        assert!(state.detect_loading);
        drain_all(&mut state, &mut disc_rx).await;
        assert!(!state.detect_loading);
        assert!(state
            .detect_error
            .as_ref()
            .is_some_and(|e| e.summary.contains("permission")
                && e.details.contains("permission denied reading saves")));
        let updates = sink.take();
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::Error(Some(msg)) if msg.contains("permission") && !msg.contains("operation failed:")
        )));
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::ErrorDetails(Some(d)) if d.contains("permission denied reading saves")
        )));
        assert!(updates.iter().any(|u| matches!(
            u,
            UiUpdate::MigrateDetect(v) if !v.loading && v.error.is_some()
        )));

        // Retrying succeeds cleanly.
        *engine.fail.lock().unwrap() = false;
        state.handle_command(ControllerCommand::RetryDetect);
        drain_all(&mut state, &mut disc_rx).await;
        assert!(state.detect_error.is_none());
        assert_eq!(state.detect_loaded_for.as_deref(), Some("pack-b"));
        assert_eq!(
            *engine.calls.lock().unwrap(),
            vec!["pack-a", "pack-b", "pack-b"]
        );
    }

    #[tokio::test]
    async fn phase2_real_stage3_planning_and_execution_across_combined_categories() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("src-pack");
        let dst_dir = tmp.path().join("dst-pack");
        std::fs::create_dir_all(src_dir.join("saves/Survival")).unwrap();
        std::fs::write(src_dir.join("saves/Survival/level.dat"), b"invalid-nbt").unwrap();
        std::fs::write(src_dir.join("options.txt"), b"lang:en_us\n").unwrap();
        std::fs::write(src_dir.join("servers.dat"), b"servers").unwrap();
        std::fs::create_dir_all(src_dir.join("config")).unwrap();
        std::fs::write(src_dir.join("config/sodium-options.json"), b"{}").unwrap();
        std::fs::create_dir_all(src_dir.join("resourcepacks/Pack")).unwrap();
        std::fs::write(src_dir.join("resourcepacks/Pack/pack.mcmeta"), b"{}").unwrap();
        std::fs::create_dir_all(src_dir.join("shaderpacks/Shader")).unwrap();
        std::fs::write(src_dir.join("shaderpacks/Shader/test.fsh"), b"//").unwrap();
        std::fs::create_dir_all(src_dir.join("screenshots")).unwrap();
        std::fs::write(src_dir.join("screenshots/shot.png"), b"png").unwrap();
        std::fs::create_dir_all(src_dir.join("mods")).unwrap();

        std::fs::create_dir_all(dst_dir.join("mods")).unwrap();
        std::fs::write(dst_dir.join("options.txt"), b"lang:en_gb\n").unwrap();

        let src = Instance {
            id: "src".into(),
            name: "Source".into(),
            root: src_dir,
            launcher: Launcher::Folder,
            loader: Loader::Vanilla,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            },
        };
        let dst = Instance {
            id: "dst".into(),
            name: "Dest".into(),
            root: dst_dir.clone(),
            launcher: Launcher::Folder,
            loader: Loader::Fabric,
            version: McVersion {
                release: "1.20.1".into(),
                data_version: Some(3465),
            },
        };

        let sink = Arc::new(RecordingSink::new());
        let disc = vec![src.clone(), dst.clone()];
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(disc.clone()).unwrap()),
            sink.clone(),
            Arc::new(move || disc.clone()),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        // Plan combined Stage 3 non-Mod categories from a Vanilla source into an Existing destination.
        // No new_parent or Modrinth hash consent is required when Mods is not included.
        sink.take();
        state.handle_command(ControllerCommand::Plan(
            MigrationDraft {
                source: "src".into(),
                destination: "dst".into(),
                target: "1.20.1".into(),
                policy: 0,
                ..Default::default()
            },
            vec![
                Category::Worlds,
                Category::Servers,
                Category::Options,
                Category::ModConfigs,
                Category::ResourcePacks,
                Category::ShaderPacks,
                Category::Screenshots,
            ],
            Vec::new(),
        ));
        drain_all(&mut state, &mut disc_rx).await;

        let plan = state
            .plan
            .as_ref()
            .expect("real Stage 3 plan should be ready");
        assert_eq!(plan.request.include.len(), 7);
        assert!(plan.actions.iter().any(|a| a.category == Category::Worlds));
        assert!(plan
            .actions
            .iter()
            .any(|a| a.category == Category::ModConfigs));
        assert!(plan
            .warnings
            .iter()
            .any(|w| matches!(w, Warning::ReviewCompatibility { category: Category::Worlds, entry: Some(name) } if name == "Survival")));
        assert!(plan
            .warnings
            .iter()
            .any(|w| matches!(w, Warning::ReviewCompatibility { category: Category::ModConfigs, entry: Some(name) } if name == "sodium-options.json")));

        let review = sink
            .take()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Review(Some(view)) => Some(view),
                _ => None,
            })
            .expect("review view should be emitted");
        assert_eq!(review.root, review::path(&dst_dir));
        assert!(review.has_worlds);
        assert!(!review.inplace_mods);
        assert!(review.warnings.iter().any(|w| w.text.contains("Survival")));
        assert!(review
            .warnings
            .iter()
            .any(|w| w.text.contains("sodium-options.json")));
        assert!(review
            .actions
            .iter()
            .any(|a| a.badge_text == "check manually" && a.badge_tooltip.contains("mod IDs")));
        assert!(review.actions.iter().any(|a| a.prominent_size));
        assert!(review
            .confirm_summary
            .contains("Old files are backed up first and can be restored with Undo."));

        // Gate check: Execute is ignored if closed == false.
        let rev = state.review_revision;
        state.handle_command(ControllerCommand::Execute(false, false, rev));
        assert!(state.executing.is_none());

        // Including Mods requires Modrinth consent + non-Vanilla source loader.
        state.clear_review();
        sink.take();
        state.handle_command(ControllerCommand::Plan(
            MigrationDraft {
                source: "src".into(),
                destination: "dst".into(),
                target: "1.20.1".into(),
                policy: 0,
                ..Default::default()
            },
            vec![Category::Worlds, Category::Mods],
            Vec::new(),
        ));
        assert!(state.planning.is_none());
        assert!(sink.take().iter().any(|u| matches!(
            u,
            UiUpdate::Error(Some(msg)) if msg.contains("Modrinth hash notice")
        )));
    }

    #[tokio::test]
    async fn audit_execute_requires_safety_gate_retains_plan_and_invalidates_on_toggle() {
        use carryover_types::{Action, ActionKind, ConflictPolicy, Destination, PlanRequest};

        struct AuditExecEngine {
            issued: Plan,
            submitted: Mutex<Vec<EngineCommand>>,
        }

        impl Engine for AuditExecEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                self.submitted.lock().unwrap().push(command.clone());
                let (tx, rx) = mpsc::channel(8);
                match command {
                    EngineCommand::Plan(_) => {
                        let _ = tx.try_send(Event::PlanReady(self.issued.clone()));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::Execute { plan, .. } => {
                        let _ = tx.try_send(Event::Started {
                            operation_id: "op-exec".into(),
                            total_actions: plan.actions.len() as u64,
                            total_bytes: 2048,
                        });
                        let _ = tx.try_send(Event::Report(Report {
                            completed: vec![],
                            failed: vec![],
                            snapshot_id: Some("snap-1".into()),
                            resolved_destinations: Default::default(),
                        }));
                        let _ = tx.try_send(Event::Completed);
                    }
                    _ => {
                        let _ = tx.try_send(Event::Completed);
                    }
                }
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("src");
        let dst_dir = tmp.path().join("dst");
        std::fs::create_dir_all(src_dir.join("mods")).unwrap();
        std::fs::create_dir_all(dst_dir.join("mods")).unwrap();
        let src = Instance {
            id: "src".into(),
            name: "Src".into(),
            root: src_dir,
            launcher: Launcher::Folder,
            loader: Loader::Vanilla,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            },
        };
        let dst = Instance {
            id: "dst".into(),
            name: "Dst".into(),
            root: dst_dir.clone(),
            launcher: Launcher::Folder,
            loader: Loader::Vanilla,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: Some(4189),
            },
        };
        let issued = Plan {
            fingerprint: "engine-retained-fp".into(),
            request: PlanRequest {
                release_channel: Default::default(),
                from: "src".into(),
                to: Destination::Existing("dst".into()),
                target_version: Some(McVersion {
                    release: "1.21.4".into(),
                    data_version: Some(4189),
                }),
                conflict_policy: ConflictPolicy::Overwrite,
                include: vec![Category::Options, Category::Servers],
                mod_selection: None,
                server_remap: Default::default(),
            },
            actions: vec![
                Action {
                    id: "Options:options.txt".into(),
                    kind: ActionKind::Copy,
                    source: "options.txt".into(),
                    destination: "options.txt".into(),
                    category: Category::Options,
                    size_bytes: 1024,
                    selected: true,
                },
                Action {
                    id: "Servers:servers.dat".into(),
                    kind: ActionKind::Copy,
                    source: "servers.dat".into(),
                    destination: "servers.dat".into(),
                    category: Category::Servers,
                    size_bytes: 1024,
                    selected: true,
                },
            ],
            warnings: vec![Warning::ReviewCompatibility {
                category: Category::Options,
                entry: Some("options.txt".into()),
            }],
        };

        let sink = Arc::new(RecordingSink::new());
        let disc = vec![src, dst];
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || disc.clone()),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let engine = Arc::new(AuditExecEngine {
            issued: issued.clone(),
            submitted: Mutex::new(Vec::new()),
        });
        state.swap_engine(engine.clone());

        sink.take();
        state.handle_command(ControllerCommand::Plan(
            MigrationDraft {
                source: "src".into(),
                destination: "dst".into(),
                target: "1.21.4".into(),
                policy: 0,
                ..Default::default()
            },
            vec![Category::Options, Category::Servers],
            Vec::new(),
        ));
        drain_all(&mut state, &mut disc_rx).await;

        let initial_review = sink
            .take()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Review(Some(v)) => Some(v),
                _ => None,
            })
            .unwrap();
        assert_eq!(initial_review.root, review::path(&dst_dir));

        // Verify Slint UI resets confirm_run when selection changes after opening the gate.
        init_headless_slint();
        let ui = crate::MainWindow::new().unwrap();
        review::apply(&ui, Some(initial_review.clone()));
        assert_eq!(ui.get_run_path(), review::path(&dst_dir));
        ui.set_confirm_run(true);

        // User had opened gate at revision_before_toggle, then toggled an action:
        let stale_rev = state.review_revision;
        state.handle_command(ControllerCommand::ToggleAction(
            "Servers:servers.dat".into(),
        ));
        let toggled_review = sink
            .take()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Review(Some(v)) => Some(v),
                _ => None,
            })
            .unwrap();
        review::apply(&ui, Some(toggled_review));
        assert!(!ui.get_confirm_run());

        // 1. Stale gate revision rejected even if closed == true.
        state.handle_command(ControllerCommand::Execute(false, true, stale_rev));
        assert!(state.executing.is_none());

        // 2. Unticked checkbox rejected even with fresh revision.
        let current_rev = state.review_revision;
        state.handle_command(ControllerCommand::Execute(false, false, current_rev));
        assert!(state.executing.is_none());

        // 3. Missing destination path (e.g. removed from instances) rejected.
        let saved_instances = state.instances.clone();
        state.instances.clear();
        state.handle_command(ControllerCommand::Execute(false, true, current_rev));
        assert!(state.executing.is_none());
        state.instances = saved_instances;

        // 4. Completing safety gate executes the retained engine-issued plan verbatim (only selected updated).
        state.handle_command(ControllerCommand::Execute(false, true, current_rev));
        drain_all(&mut state, &mut disc_rx).await;

        let executed_plan = engine
            .submitted
            .lock()
            .unwrap()
            .iter()
            .find_map(|cmd| match cmd {
                EngineCommand::Execute { plan, .. } => Some(plan.clone()),
                _ => None,
            })
            .expect("EngineCommand::Execute must be submitted after completing gate");
        assert_eq!(executed_plan.fingerprint, issued.fingerprint);
        assert_eq!(executed_plan.request, issued.request);
        assert_eq!(executed_plan.warnings, issued.warnings);
        assert_eq!(executed_plan.actions.len(), issued.actions.len());
        assert_eq!(executed_plan.actions[0], issued.actions[0]);
        assert_eq!(executed_plan.actions[1].id, issued.actions[1].id);
        assert!(!executed_plan.actions[1].selected);
    }

    #[tokio::test]
    async fn audit_undo_requires_safety_gate_and_snapshot_path() {
        struct AuditUndoEngine {
            submitted: Mutex<Vec<EngineCommand>>,
            root: PathBuf,
        }

        impl Engine for AuditUndoEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                self.submitted.lock().unwrap().push(command.clone());
                let (tx, rx) = mpsc::channel(8);
                match command {
                    EngineCommand::ListSnapshots => {
                        let _ = tx.try_send(Event::Snapshots(vec![SnapshotInfo {
                            destination_root: Some(self.root.clone()),
                            created_new_instance: false,
                            id: "snap-audit".into(),
                            name: "dst".into(),
                            created_at_unix_secs: 1_700_000_000,
                            completed_count: 1,
                            failed_count: 0,
                            backup_bytes: 128,
                            written_bytes: 128,
                            can_undo: true,
                        }]));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::Undo { snapshot_id } => {
                        let _ = tx.try_send(Event::Started {
                            operation_id: "op-undo".into(),
                            total_actions: 1,
                            total_bytes: 128,
                        });
                        let _ = tx.try_send(Event::Report(Report {
                            completed: vec!["a".into()],
                            failed: vec![],
                            snapshot_id: Some(snapshot_id),
                            resolved_destinations: Default::default(),
                        }));
                        let _ = tx.try_send(Event::Completed);
                    }
                    _ => {
                        let _ = tx.try_send(Event::Completed);
                    }
                }
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let dst_dir = tmp.path().join("dst");
        std::fs::create_dir_all(dst_dir.join("mods")).unwrap();
        let dst = Instance {
            id: "dst".into(),
            name: "Dst".into(),
            root: dst_dir.clone(),
            launcher: Launcher::Folder,
            loader: Loader::Vanilla,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: None,
            },
        };
        let sink = Arc::new(RecordingSink::new());
        let disc = vec![dst];
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink.clone(),
            Arc::new(move || disc.clone()),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let engine = Arc::new(AuditUndoEngine {
            submitted: Mutex::new(Vec::new()),
            root: state.instances[0].root.clone(),
        });
        state.swap_engine(engine.clone());
        sink.take();
        state.handle_command(ControllerCommand::RefreshSnapshots);
        drain_all(&mut state, &mut disc_rx).await;
        // Spawn blocking backups::rows resolves the exact path onto SnapshotRow.
        let mut rows = None;
        for _ in 0..80 {
            if let Some(found) = sink.take().into_iter().find_map(|u| match u {
                UiUpdate::Snapshots(_, rows) => Some(rows),
                _ => None,
            }) {
                rows = Some(found);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        let rows = rows.expect("SnapshotRow list should be emitted after RefreshSnapshots");
        assert_eq!(rows[0].path, review::path(&dst_dir));

        let approved_path = rows[0].path.to_string();
        // 1. Unticked safety gate rejected.
        state.handle_command(ControllerCommand::Undo(
            "snap-audit".into(),
            approved_path.clone(),
            false,
        ));
        assert!(state.executing.is_none());

        // 2. Removing a registered root blocks Undo even with its previous approved path.
        let instances = std::mem::take(&mut state.instances);
        state.snapshots[0].destination_root = None;
        state.new_parent = Some(tmp.path().to_path_buf());
        state.handle_command(ControllerCommand::Undo(
            "snap-audit".into(),
            approved_path.clone(),
            true,
        ));
        assert!(state.executing.is_none());

        // 3. Unknown snapshot or can_undo == false rejected.
        state.instances = instances;
        state.snapshots[0].destination_root = Some(state.instances[0].root.clone());
        state.snapshots[0].can_undo = false;
        state.handle_command(ControllerCommand::Undo(
            "snap-audit".into(),
            approved_path.clone(),
            true,
        ));
        assert!(state.executing.is_none());
        state.handle_command(ControllerCommand::Undo(
            "missing".into(),
            approved_path.clone(),
            true,
        ));
        assert!(state.executing.is_none());

        // 4. Ticked gate + valid snapshot submits Undo.
        state.snapshots[0].can_undo = true;
        state.handle_command(ControllerCommand::Undo(
            "snap-audit".into(),
            approved_path.clone(),
            true,
        ));
        drain_all(&mut state, &mut disc_rx).await;
        assert!(engine.submitted.lock().unwrap().iter().any(
            |c| matches!(c, EngineCommand::Undo { snapshot_id } if snapshot_id == "snap-audit")
        ));
    }

    #[tokio::test]
    async fn audit_delete_snapshot_requires_safety_gate_and_force_confirmation() {
        struct AuditDeleteEngine {
            submitted: Mutex<Vec<EngineCommand>>,
            root: PathBuf,
        }

        impl Engine for AuditDeleteEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                self.submitted.lock().unwrap().push(command.clone());
                let (tx, rx) = mpsc::channel(8);
                match command {
                    EngineCommand::ListSnapshots => {
                        let _ = tx.try_send(Event::Snapshots(vec![SnapshotInfo {
                            destination_root: Some(self.root.clone()),
                            created_new_instance: false,
                            id: "snap-del".into(),
                            name: "dst".into(),
                            created_at_unix_secs: 1_700_000_000,
                            completed_count: 1,
                            failed_count: 0,
                            backup_bytes: 128,
                            written_bytes: 128,
                            can_undo: true,
                        }]));
                        let _ = tx.try_send(Event::Completed);
                    }
                    EngineCommand::DeleteSnapshot { force: false, .. } => {
                        let _ = tx.try_send(Event::Error(EngineError::Failed(
                            "snapshot has outstanding changes".into(),
                        )));
                    }
                    EngineCommand::DeleteSnapshot { force: true, .. } => {
                        let _ = tx.try_send(Event::Completed);
                    }
                    _ => {
                        let _ = tx.try_send(Event::Completed);
                    }
                }
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let dst_dir = tmp.path().join("dst");
        std::fs::create_dir_all(dst_dir.join("mods")).unwrap();
        let dst = Instance {
            id: "dst".into(),
            name: "Dst".into(),
            root: dst_dir,
            launcher: Launcher::Folder,
            loader: Loader::Vanilla,
            version: McVersion {
                release: "1.21.4".into(),
                data_version: None,
            },
        };
        let sink = Arc::new(RecordingSink::new());
        let disc = vec![dst];
        let (mut state, mut disc_rx) = test_state(
            Arc::new(RealEngine::new(Vec::new()).unwrap()),
            sink,
            Arc::new(move || disc.clone()),
        );
        state.handle_command(ControllerCommand::LoadInstances);
        drain_all(&mut state, &mut disc_rx).await;

        let engine = Arc::new(AuditDeleteEngine {
            submitted: Mutex::new(Vec::new()),
            root: state.instances[0].root.clone(),
        });
        state.swap_engine(engine.clone());
        state.handle_command(ControllerCommand::RefreshSnapshots);
        drain_all(&mut state, &mut disc_rx).await;

        let approved_path = review::path(&state.instances[0].root);
        let instances = std::mem::take(&mut state.instances);
        state.snapshots[0].destination_root = None;
        state.new_parent = Some(tmp.path().to_path_buf());
        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-del".into(),
            approved_path.clone(),
            false,
            true,
        ));
        assert!(!engine
            .submitted
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, EngineCommand::DeleteSnapshot { .. })));
        state.instances = instances;
        state.snapshots[0].destination_root = Some(state.instances[0].root.clone());

        // 1. Unticked gate rejected.
        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-del".into(),
            approved_path.clone(),
            false,
            false,
        ));
        assert!(!engine
            .submitted
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, EngineCommand::DeleteSnapshot { .. })));

        // 2. Force delete rejected before protection flag is earned.
        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-del".into(),
            approved_path.clone(),
            true,
            true,
        ));
        assert!(!engine
            .submitted
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, EngineCommand::DeleteSnapshot { .. })));

        // 3. Unknown snapshot rejected.
        state.handle_command(ControllerCommand::DeleteBackup(
            "missing".into(),
            approved_path.clone(),
            false,
            true,
        ));
        assert!(!engine
            .submitted
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, EngineCommand::DeleteSnapshot { .. })));

        // 4. First delete with closed=true hits protection; unticked force=true is still rejected; ticked force=true deletes.
        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-del".into(),
            approved_path.clone(),
            false,
            true,
        ));
        drain_all(&mut state, &mut disc_rx).await;
        assert_eq!(state.protected.as_deref(), Some("snap-del"));

        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-del".into(),
            approved_path.clone(),
            true,
            false,
        ));
        assert!(!engine
            .submitted
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, EngineCommand::DeleteSnapshot { force: true, .. })));

        state.handle_command(ControllerCommand::DeleteBackup(
            "snap-del".into(),
            approved_path.clone(),
            true,
            true,
        ));
        drain_all(&mut state, &mut disc_rx).await;
        assert!(engine.submitted.lock().unwrap().iter().any(|c| matches!(
            c,
            EngineCommand::DeleteSnapshot { snapshot_id, force: true } if snapshot_id == "snap-del"
        )));
    }

    fn init_headless_slint() {
        i_slint_backend_testing::init_no_event_loop();
    }

    #[test]
    fn dialog_safety_escape_cancels_and_enter_never_confirms_destructive_actions() {
        use slint::platform::{Key, WindowEvent};
        use slint::ComponentHandle;
        use std::sync::atomic::{AtomicBool, Ordering};

        init_headless_slint();
        let ui = crate::MainWindow::new().unwrap();
        ui.window().dispatch_event(WindowEvent::Resized {
            size: slint::LogicalSize::new(1160.0, 700.0),
        });
        ui.window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        let fired = Arc::new(AtomicBool::new(false));

        {
            let fired = Arc::clone(&fired);
            ui.on_execute_plan(move |_, _, _| fired.store(true, Ordering::SeqCst));
        }
        {
            let fired = Arc::clone(&fired);
            ui.on_undo(move |_, _, _| fired.store(true, Ordering::SeqCst));
        }
        {
            let fired = Arc::clone(&fired);
            ui.on_cancel_run(move || fired.store(true, Ordering::SeqCst));
        }
        {
            let fired = Arc::clone(&fired);
            ui.on_delete_backup(move |_, _, _, _| fired.store(true, Ordering::SeqCst));
        }
        {
            let fired = Arc::clone(&fired);
            ui.on_reset_settings(move || fired.store(true, Ordering::SeqCst));
        }

        // Open each destructive dialog, verify Cancel focus if window accepts focus,
        // verify Return never triggers any destructive callback, and verify Escape closes it.
        // 1. Run dialog
        ui.set_current_screen(Screen::Migrate);
        ui.set_reviewing(true);
        ui.set_run_path("/tmp/dst".into());
        ui.set_confirm_run(true);
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(10.0, 10.0),
        });
        assert!(ui.get_run_cancel_focused());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
        assert!(!fired.load(Ordering::SeqCst));
        assert!(
            !ui.get_confirm_run(),
            "Return on default-focused Cancel button should dismiss dialog safely"
        );
        ui.set_confirm_run(true);
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(10.0, 10.0),
        });
        // Move focus forward via Tab (away from Cancel, into CheckBox) and press Return; still never confirms.
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Tab.into(),
        });
        assert!(!ui.get_run_cancel_focused());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        assert!(!fired.load(Ordering::SeqCst));
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Escape.into(),
        });
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Escape.into(),
        });
        assert!(!ui.get_confirm_run());
        assert!(!fired.load(Ordering::SeqCst));

        // 2. Undo dialog
        ui.set_undo_path("/tmp/dst".into());
        ui.set_undo_id("snap-1".into());
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(10.0, 10.0),
        });
        assert!(ui.get_undo_cancel_focused());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        assert!(!fired.load(Ordering::SeqCst));
        assert!(ui.get_undo_id().is_empty());
        ui.set_undo_id("snap-1".into());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Escape.into(),
        });
        assert!(ui.get_undo_id().is_empty());

        // 3. Cancel run dialog
        ui.set_current_screen(Screen::Progress);
        ui.set_executing(true);
        ui.set_confirm_cancel(true);
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(10.0, 10.0),
        });
        assert!(ui.get_progress_cancel_focused());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        assert!(!fired.load(Ordering::SeqCst));
        assert!(!ui.get_confirm_cancel());
        ui.set_confirm_cancel(true);
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Escape.into(),
        });
        assert!(!ui.get_confirm_cancel());

        // 4. Delete backup dialog
        ui.set_delete_path("/tmp/dst".into());
        ui.set_delete_id("snap-1".into());
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(10.0, 10.0),
        });
        assert!(ui.get_delete_cancel_focused());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        assert!(!fired.load(Ordering::SeqCst));
        assert!(ui.get_delete_id().is_empty());
        ui.set_delete_id("snap-1".into());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Escape.into(),
        });
        assert!(ui.get_delete_id().is_empty());

        // 5. Reset settings dialog
        ui.set_reset_open(true);
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(10.0, 10.0),
        });
        assert!(ui.get_reset_cancel_focused());
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        assert!(!fired.load(Ordering::SeqCst));
        assert!(!ui.get_reset_open());
        ui.set_reset_open(true);
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Escape.into(),
        });
        assert!(!ui.get_reset_open());
        assert!(!fired.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn startup_snapshot_notice_uses_the_discovered_registry_in_both_completion_orders() {
        // An earlier Backups refresh may finish before or after discovery. Neither
        // order may replace the startup check against the registered instances.
        for stale_finishes_first in [true, false] {
            let (mut state, _) = test_state_mock(
                Arc::new(MockEngine::default()),
                Arc::new(RecordingSink::new()),
                Arc::new(Vec::new),
            );
            state.handle_command(ControllerCommand::RefreshSnapshots);
            let stale = state.listing.unwrap();
            state.initialize(None);
            state.unclean_snapshot_id = Some("interrupted".into());
            let discovery = state.latest_instances_op.unwrap();
            assert!(state.snapshot_refresh_pending);
            assert!(state.listing.is_none());

            let dir = tempfile::tempdir().unwrap();
            let instance = Instance {
                id: "registered".into(),
                name: "Survival".into(),
                root: dir.path().to_owned(),
                launcher: Launcher::Folder,
                loader: Loader::Vanilla,
                version: McVersion {
                    release: "1.21.4".into(),
                    data_version: None,
                },
            };
            let snapshot = SnapshotInfo {
                destination_root: Some(dir.path().to_owned()),
                created_new_instance: false,
                id: "interrupted".into(),
                name: instance.id.clone(),
                created_at_unix_secs: 1,
                completed_count: 1,
                failed_count: 0,
                backup_bytes: 1,
                written_bytes: 1,
                can_undo: true,
            };
            let finish_stale = |state: &mut WorkerState| {
                let mut stale_snapshot = snapshot.clone();
                stale_snapshot.can_undo = false;
                state.handle_event(stale, Event::Snapshots(vec![stale_snapshot]));
                state.handle_event(stale, Event::Completed);
            };
            if stale_finishes_first {
                finish_stale(&mut state);
            }

            state.handle_event(discovery, Event::Instances(vec![instance]));
            assert!(
                state.listing.is_none(),
                "wait for the instance terminal event"
            );
            state.handle_event(discovery, Event::Completed);
            let current = state.listing.unwrap();
            assert_ne!(current, stale);
            assert!(crate::backups::snapshot_path(&snapshot, &state.instances).is_some());
            state.handle_event(current, Event::Snapshots(vec![snapshot.clone()]));
            state.handle_event(current, Event::Completed);

            if !stale_finishes_first {
                finish_stale(&mut state);
            }
            assert_eq!(
                state.startup_notice_snapshot_id.as_deref(),
                Some("interrupted")
            );
            assert_eq!(state.snapshots, vec![snapshot]);
        }
    }

    #[tokio::test]
    async fn startup_notice_surfaces_for_unclean_snapshot_and_persists_dismissal_per_id() {
        struct StartupStubEngine {
            snapshots: Mutex<Vec<SnapshotInfo>>,
        }

        impl Engine for StartupStubEngine {
            fn submit(&self, command: EngineCommand) -> mpsc::Receiver<Event> {
                let (tx, rx) = mpsc::channel(8);
                if matches!(command, EngineCommand::ListSnapshots) {
                    let _ = tx.try_send(Event::Snapshots(self.snapshots.lock().unwrap().clone()));
                }
                let _ = tx.try_send(Event::Completed);
                rx
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let prefs_path = tmp.path().join("settings.json");

        // Case 1: Most recent snapshot has failed_count > 0 -> shows banner, dismiss persists per ID.
        let engine = Arc::new(StartupStubEngine {
            snapshots: Mutex::new(vec![
                SnapshotInfo {
                    destination_root: None,
                    created_new_instance: false,
                    id: "snap-old-clean".into(),
                    name: "dst".into(),
                    created_at_unix_secs: 100,
                    completed_count: 2,
                    failed_count: 0,
                    backup_bytes: 100,
                    written_bytes: 100,
                    can_undo: false,
                },
                SnapshotInfo {
                    destination_root: None,
                    created_new_instance: false,
                    id: "snap-failed".into(),
                    name: "dst".into(),
                    created_at_unix_secs: 200,
                    completed_count: 1,
                    failed_count: 1,
                    backup_bytes: 100,
                    written_bytes: 100,
                    can_undo: false,
                },
            ]),
        });
        let sink = Arc::new(RecordingSink::new());
        let (mut state, mut rx) = test_state_mock(engine.clone(), sink.clone(), Arc::new(Vec::new));
        state.initialize(Some(prefs_path.clone()));
        drain_all(&mut state, &mut rx).await;

        assert_eq!(
            state.startup_notice_snapshot_id.as_deref(),
            Some("snap-failed")
        );
        assert!(sink
            .take()
            .into_iter()
            .rev()
            .any(|u| matches!(u, UiUpdate::StartupNotice(true))));

        state.handle_command(ControllerCommand::DismissStartupNotice);
        assert!(state.startup_notice_snapshot_id.is_none());
        assert!(state.dismissed_snapshot_notices.contains("snap-failed"));
        assert!(sink
            .take()
            .iter()
            .any(|u| matches!(u, UiUpdate::StartupNotice(false))));

        // Simulate app restart with same settings.json and same failed snapshot: stays dismissed.
        let sink2 = Arc::new(RecordingSink::new());
        let (mut state2, mut rx2) =
            test_state_mock(engine.clone(), sink2.clone(), Arc::new(Vec::new));
        state2.initialize(Some(prefs_path.clone()));
        drain_all(&mut state2, &mut rx2).await;
        assert!(state2.startup_notice_snapshot_id.is_none());
        assert!(!sink2
            .take()
            .iter()
            .any(|u| matches!(u, UiUpdate::StartupNotice(true))));

        // Case 2: New cancelled/errored run sets unclean_snapshot_id + can_undo == true -> notice returns.
        state2.report = Some(Report {
            completed: vec!["a".into()],
            failed: vec![],
            snapshot_id: Some("snap-cancelled".into()),
            resolved_destinations: Default::default(),
        });
        state2.unclean_snapshot_id = Some("snap-cancelled".into());
        state2.save_preferences();

        engine.snapshots.lock().unwrap().push(SnapshotInfo {
            destination_root: None,
            created_new_instance: false,
            id: "snap-cancelled".into(),
            name: "dst".into(),
            created_at_unix_secs: 300,
            completed_count: 1,
            failed_count: 0,
            backup_bytes: 100,
            written_bytes: 100,
            can_undo: true,
        });

        let sink3 = Arc::new(RecordingSink::new());
        let (mut state3, mut rx3) = test_state_mock(engine, sink3.clone(), Arc::new(Vec::new));
        state3.initialize(Some(prefs_path));
        drain_all(&mut state3, &mut rx3).await;
        assert_eq!(
            state3.startup_notice_snapshot_id.as_deref(),
            Some("snap-cancelled")
        );
        assert!(sink3
            .take()
            .iter()
            .any(|u| matches!(u, UiUpdate::StartupNotice(true))));
    }
}
