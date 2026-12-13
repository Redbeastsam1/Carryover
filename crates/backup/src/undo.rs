use super::*;

fn metadata_matches(dir: &Dir, path: &Path, expected: Option<&DigestInfo>) -> io::Result<()> {
    match (inspect(dir, path)?, expected) {
        (None, None) => Ok(()),
        (Some(meta), Some(expected)) if meta.is_file() && meta.len() == expected.bytes => Ok(()),
        _ => Err(bad("conflict: file changed since execution")),
    }
}

impl Record {
    /// Hint-only check for snapshot listing: verifies types and exact byte sizes
    /// without opening or hashing file payloads. `restore()` always verifies SHA-256.
    pub(super) fn metadata_restorable(&self, dst: &Dir, snapshot: &Dir) -> io::Result<()> {
        if self.directory {
            if !inspect(dst, &self.destination)?.is_some_and(|m| m.is_dir()) {
                return Err(bad("directory changed"));
            }
            return Ok(());
        }
        metadata_matches(dst, &self.destination, self.after.as_ref())?;
        if let Some(path) = &self.backup_file {
            metadata_matches(snapshot, path, self.before.as_ref())
                .map_err(|_| bad("missing or damaged backup"))?;
        }
        Ok(())
    }

    pub(super) fn restorable(&self, dst: &Dir, snapshot: &Dir) -> io::Result<()> {
        if self.directory {
            if !inspect(dst, &self.destination)?.is_some_and(|m| m.is_dir()) {
                return Err(bad("directory changed"));
            }
            return Ok(());
        }
        if digest(dst, &self.destination)? != self.after {
            return Err(bad("conflict: file changed since execution"));
        }
        if let Some(path) = &self.backup_file {
            if digest(snapshot, path)? != self.before {
                return Err(bad("missing or damaged backup"));
            }
        }
        Ok(())
    }

    fn restore(&mut self, dst: &Dir, snapshot: &Dir) -> io::Result<()> {
        self.restorable(dst, snapshot)?;
        if !self.directory {
            match (&self.before, &self.backup_file) {
                (Some(before), Some(path)) => {
                    let backup_reader = retry_io(path, || snapshot.open(path))?;
                    publish(
                        dst,
                        &self.destination,
                        backup_reader,
                        before,
                        self.after.as_ref(),
                        |_| Ok(()),
                        |_, _| Ok(()),
                    )?
                }
                (None, None) if self.after.is_some() => {
                    retry_io(&self.destination, || dst.remove_file(&self.destination))?
                }
                _ => return Err(bad("incomplete undo record")),
            }
            if digest(dst, &self.destination)? != self.before {
                return Err(bad("restoration verification failed"));
            }
        }
        self.state = State::Undone;
        Ok(())
    }
}

impl Manifest {
    // A failed group rolls back in reverse order. Never remove a nonempty
    // directory or a pre-existing parent.
    pub(super) fn rollback(
        &mut self,
        dst: &Dir,
        snapshot: &Dir,
        tracker: &mut store::Tracker,
        start: usize,
        end: usize,
        dirs: usize,
    ) -> io::Result<()> {
        for record in self.records[start..end].iter_mut().rev() {
            // Normal errors before publication leave no file to undo.
            if record.state == State::Pending {
                record.state = State::Planned;
            } else if record.state == State::Applied {
                record.restore(dst, snapshot)?;
            }
        }
        if matches!(tracker, store::Tracker::Log(_)) {
            for idx in start..end {
                let state = self.records[idx].state;
                if matches!(state, State::Planned | State::Undone) {
                    tracker.record_state(self, snapshot, idx, state)?;
                }
            }
        }
        self.clean_dirs(dst, dirs)?;
        tracker.finish_rollback(self, snapshot)
    }

    pub(super) fn clean_dirs(&mut self, dst: &Dir, start: usize) -> io::Result<()> {
        for i in (start..self.created_dirs.len()).rev() {
            let path = &self.created_dirs[i];
            if inspect(dst, path)?.is_some_and(|m| m.is_dir()) {
                match retry_io(path, || dst.remove_dir(path)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => continue,
                    Err(e) => return Err(e),
                }
            }
            self.created_dirs.remove(i);
        }
        Ok(())
    }
}

impl Store {
    pub fn undo(
        &self,
        instances: &[Instance],
        id: &str,
        events: &dyn Events,
    ) -> Result<Report, EngineError> {
        if !store::valid_id(id) || !self.path.is_dir() {
            return Err(EngineError::UnknownSnapshot(id.into()));
        }
        self.undo_inner(instances, id, events).map_err(failure)
    }

    fn undo_inner(
        &self,
        instances: &[Instance],
        id: &str,
        events: &dyn Events,
    ) -> io::Result<Report> {
        let (dir, _guard) = self.open(false)?;
        let (mut manifest, snap) = store::load(&dir, id)?;
        let mut tracker = store::Tracker::start(&manifest, &snap)?;
        let active_records = manifest.records.iter().filter(|r| r.state.needs_undo());
        events.start(
            active_records
                .clone()
                .map(|r| &r.action_id)
                .collect::<BTreeSet<_>>()
                .len() as u64,
            active_records
                .filter_map(|r| r.before.as_ref())
                .fold(0u64, |n, d| n.saturating_add(d.bytes)),
        );
        self.location(&manifest.source_root, &manifest.destination_root)?;
        let dst = manifest.destination(instances)?;
        let _locks = if let Some(root) = &manifest.new_root {
            if inspect(&dst, root)?.is_some() {
                game_locks(&dst.open_dir(root)?, events)?
            } else {
                vec![]
            }
        } else {
            game_locks(&dst, events)?
        };
        let mut result = report(id);
        events.emit(Event::Stage(Stage::Undo));
        let mut restored = BTreeSet::new();
        let mut failed = BTreeSet::new();
        let mut active = None;
        for i in (0..manifest.records.len()).rev() {
            let record = &mut manifest.records[i];
            if !record.state.needs_undo() {
                continue;
            }
            if active.as_ref() != Some(&record.action_id) && events.stop_requested() {
                break;
            }
            let action = record.action_id.clone();
            active = Some(action.clone());
            let path = match &manifest.new_root {
                Some(root) => record
                    .destination
                    .strip_prefix(root)
                    .map_err(io::Error::other)?
                    .to_owned(),
                None => record.destination.clone(),
            };
            let bytes = record.before.as_ref().map_or(0, |h| h.bytes);
            match record.restore(&dst, &snap) {
                Ok(()) => {
                    restored.insert(action.clone());
                    result.resolved_destinations.insert(action.clone(), path);
                    tracker.record_state(&manifest, &snap, i, State::Undone)?;
                    progress(events, &action, ProgressUnit::Bytes, bytes, bytes);
                    progress(events, &action, ProgressUnit::Items, 1, 1);
                }
                Err(e) => {
                    failed.insert(action.clone());
                    result.failed.push(FailedAction {
                        kind: FailureKind::UndoConflict,
                        action_id: action,
                        reason: format!("{path:?}: {e}"),
                    });
                }
            }
        }
        if !restored.is_empty() {
            manifest.clean_dirs(&dst, 0)?;
        }
        tracker.finish_undo(&manifest, &snap, !restored.is_empty())?;
        result.completed = restored.difference(&failed).cloned().collect();
        events.emit(Event::Stage(Stage::Verify));
        Ok(result)
    }
}
