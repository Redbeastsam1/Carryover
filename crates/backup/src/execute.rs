use super::*;
use std::io::Read;

fn capacity(records: &[Record]) -> io::Result<u64> {
    let bytes = records
        .iter()
        .try_fold(0u64, |total, r| {
            total
                .checked_add(r.before.as_ref().map_or(0, |h| h.bytes))?
                .checked_add(if matches!(r.input, Input::Download { size: 0, .. }) {
                    256 * 1024 * 1024
                } else {
                    r.output_bytes()
                })?
                .checked_add(8192)
        })
        .ok_or_else(|| bad("size overflow"))?;
    bytes
        .checked_add((bytes / 10).max(1024 * 1024))
        .ok_or_else(|| bad("margin overflow"))
}

impl Store {
    pub fn execute(
        &self,
        instances: &[Instance],
        plan: &Plan,
        continue_on_error: bool,
        events: &dyn Events,
    ) -> Result<Report, EngineError> {
        let preview = prepare(instances, plan).map_err(|_| EngineError::InvalidPlan)?;
        events.start(
            preview.resolved.len() as u64,
            preview.records.iter().map(Record::output_bytes).sum(),
        );
        if preview.fingerprint != plan.fingerprint {
            return Err(EngineError::InvalidPlan);
        }
        // Preparation validates pair structure, but selection is editable after planning.
        if plan.request.include == [Category::Mods]
            && plan.request.conflict_policy == ConflictPolicy::Overwrite
            && matches!(&plan.request.to, Destination::Existing(id) if id == &plan.request.from)
        {
            for (download, delete) in plan.actions.iter().zip(plan.actions.iter().skip(1)) {
                if matches!(download.kind, ActionKind::Download { .. })
                    && !download.selected
                    && delete.kind == ActionKind::Delete
                    && delete.selected
                {
                    return Err(EngineError::Failed(format!(
                        "orphaned Delete {}: select its Download or deselect both actions",
                        delete.id
                    )));
                }
            }
        }
        self.run(preview, continue_on_error, events)
            .map_err(failure)
    }

    fn run(
        &self,
        preview: prepare::Preview,
        keep_going: bool,
        events: &dyn Events,
    ) -> io::Result<Report> {
        let src = anchor(&preview.source)?;
        let dst = anchor(&preview.destination)?;
        let _src_locks = game_locks(&src, events)?;
        let _dst_locks = if preview.source == preview.destination {
            vec![]
        } else {
            game_locks(&dst, events)?
        };
        let volume = self.location(&preview.source, &preview.destination)?;
        let needed = capacity(&preview.records)?;
        if (self.free)(&preview.destination)? < needed || (self.free)(&volume)? < needed {
            return Err(bad("insufficient space for writes, backup and margin"));
        }
        for warning in &preview.warnings {
            events.emit(Event::Warning(warning.clone()))
        }
        check_cancel(events)?;
        events.emit(Event::Stage(Stage::Backup));
        let new_root = preview.new_root.clone();
        let resolved = preview.resolved.clone();
        let (mut m, store, _guard) = self.create(preview)?;
        let mut active = None;
        let outcome = (|| -> io::Result<()> {
            let snap = store.open_dir(&m.id)?;
            for (i, r) in m.records.iter_mut().enumerate() {
                check_cancel(events)?;
                if let Some(before) = &r.before {
                    active = Some(r.action_id.clone());
                    if digest(&dst, &r.destination)?.as_ref() != Some(before) {
                        return Err(bad("stale destination"));
                    }
                    let name = PathBuf::from(format!("{i}.bak"));
                    let backup_reader = retry_io(&r.destination, || dst.open(&r.destination))?;
                    publish(
                        &snap,
                        &name,
                        backup_reader,
                        before,
                        None,
                        |_| check_cancel(events),
                        |_, _| check_cancel(events),
                    )?;
                    r.backup_file = Some(name);
                    active = None;
                }
            }
            m.save(&snap)?;
            let mut tracker = store::Tracker::start(&m, &snap)?;
            let mut known_dirs: BTreeSet<PathBuf> = m.created_dirs.iter().cloned().collect();
            check_cancel(events)?;
            events.emit(Event::Stage(Stage::Execute));
            if let Some(root) =
                new_root.filter(|_| !m.records.is_empty() && !events.stop_requested())
            {
                let name = PathBuf::from(
                    root.iter()
                        .next()
                        .ok_or_else(|| bad("missing instance name"))?,
                );
                dst.create_dir(&name)?;
                m.created_dirs.push(name.clone());
                known_dirs.insert(name.clone());
                tracker.created_dir(&m, &snap, &name, true)?;
            }
            let mut start = 0;
            while start < m.records.len() && !events.stop_requested() {
                events.boundary();
                let id = m.records[start].action_id.clone();
                active = Some(id.clone());
                let end = start
                    + m.records[start..]
                        .iter()
                        .take_while(|r| r.action_id == id)
                        .count();
                let dirs = m.created_dirs.len();
                let mut total = m.records[start..end].iter().map(Record::output_bytes).sum();
                let mut done = 0;
                let result = (|| -> io::Result<()> {
                    if let Some((owner, _)) = id
                        .strip_prefix("linked/")
                        .and_then(|rest| rest.split_once('/'))
                    {
                        if !m.completed.iter().any(|c| c == owner) {
                            return Err(bad("config skipped because its mod did not finish"));
                        }
                    }
                    for i in start..end {
                        check_cancel(events)?;
                        let r = &m.records[i];
                        let parent = if r.directory {
                            r.destination.as_path()
                        } else {
                            r.destination
                                .parent()
                                .ok_or_else(|| bad("missing parent"))?
                        };
                        let mut path = PathBuf::new();
                        for part in parent.components() {
                            path.push(part);
                            if !known_dirs.contains(&path) {
                                if inspect(&dst, &path)?.is_none() {
                                    dst.create_dir(&path)?;
                                    m.created_dirs.push(path.clone());
                                    tracker.created_dir(&m, &snap, &path, false)?;
                                }
                                known_dirs.insert(path.clone());
                            }
                        }
                        if !r.directory {
                            if digest(&dst, &r.destination)? != r.before {
                                return Err(bad("destination changed since backup"));
                            }
                            if let Some(backup) = &r.backup_file {
                                if digest(&snap, backup)? != r.before {
                                    return Err(verification("backup verification failed"));
                                }
                            }
                            check_cancel(events)?;
                            if let Input::Retire(required) = &r.input {
                                if !m.completed.contains(required) {
                                    return Err(bad("download did not complete"));
                                }
                                let downloaded = m
                                    .records
                                    .iter()
                                    .find(|r| r.action_id == *required)
                                    .ok_or_else(|| bad("missing download"))?;
                                downloaded.verify(&dst)?;
                            }
                            if matches!(r.input, Input::Download { .. }) {
                                m.download(i, &dst, &snap, &mut tracker, events)?;
                                total = m.records[i].output_bytes();
                            } else {
                                // Persist intent before either atomic publication or unlink.
                                m.records[i].state = State::Pending;
                                tracker.record_state(&m, &snap, i, State::Pending)?;
                                let r = &m.records[i];
                                if let Some(expected) = &r.after {
                                    let input: Box<dyn Read + '_> = match &r.input {
                                        Input::Bytes(data) => Box::new(data.as_slice()),
                                        Input::File(p) => {
                                            inspect(&src, p)?;
                                            Box::new(retry_io(p, || src.open(p))?)
                                        }
                                        _ => return Err(bad("missing input")),
                                    };
                                    publish(
                                        &dst,
                                        &r.destination,
                                        input,
                                        expected,
                                        r.before.as_ref(),
                                        |n| {
                                            progress(
                                                events,
                                                &id,
                                                ProgressUnit::Bytes,
                                                done + n,
                                                total,
                                            );
                                            check_cancel(events)
                                        },
                                        |_parent, _temp| {
                                            #[cfg(test)]
                                            if self.corrupt.as_ref() == Some(&id) {
                                                _parent.write(_temp, b"corrupt")?;
                                            }
                                            check_cancel(events)
                                        },
                                    )?;
                                    done += expected.bytes;
                                } else {
                                    retry_io(&r.destination, || dst.remove_file(&r.destination))?;
                                }
                            }
                        }
                        #[cfg(test)]
                        if self.crash_after_publish && !m.records[i].directory {
                            panic!("injected crash after publication");
                        }
                        m.records[i].state = State::Applied;
                        tracker.record_state(&m, &snap, i, State::Applied)?;
                        m.records[i].verify(&dst)?;
                        check_cancel(events)?;
                        if i + 1 < end {
                            progress(
                                events,
                                &id,
                                ProgressUnit::Items,
                                (i + 1 - start) as u64,
                                (end - start) as u64,
                            )
                        }
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        m.completed.push(id.clone());
                        tracker.completed_add(&m, &snap, &id)?;
                        progress(events, &id, ProgressUnit::Bytes, total, total);
                        progress(
                            events,
                            &id,
                            ProgressUnit::Items,
                            (end - start) as u64,
                            (end - start) as u64,
                        );
                    }
                    Err(error) => {
                        let failed = FailedAction {
                            kind: if error.kind() == io::ErrorKind::InvalidData {
                                FailureKind::VerificationFailed
                            } else {
                                FailureKind::Failed
                            },
                            action_id: id.clone(),
                            reason: error.to_string(),
                        };
                        m.failed.push(failed.clone());
                        tracker.failed_add(&failed)?;
                        m.rollback(&dst, &snap, &mut tracker, start, end, dirs)?;
                        known_dirs = m.created_dirs.iter().cloned().collect();
                        if !keep_going || events.cancelled() {
                            break;
                        }
                    }
                }
                start = end;
            }
            active = None;
            if m.new_root.is_some() && m.completed.is_empty() {
                m.clean_dirs(&dst, 0)?;
            }
            events.emit(Event::Stage(Stage::Verify));
            for r in &m.records {
                if r.state == State::Applied {
                    if let Err(e) = r.verify(&dst) {
                        m.completed.retain(|id| id != &r.action_id);
                        if !m.failed.iter().any(|f| f.action_id == r.action_id) {
                            m.failed.push(FailedAction {
                                kind: FailureKind::VerificationFailed,
                                action_id: r.action_id.clone(),
                                reason: e.to_string(),
                            });
                        }
                    }
                }
            }
            tracker.finish_execute(&m, &snap)?;
            Ok(())
        })();
        if let (Err(error), Some(action_id)) = (&outcome, active) {
            if !m.failed.iter().any(|f| f.action_id == action_id) {
                m.completed.retain(|id| *id != action_id);
                m.failed.push(FailedAction {
                    kind: FailureKind::Failed,
                    action_id,
                    reason: error.to_string(),
                });
            }
        }
        if m.source_root == m.destination_root
            && (events.stop_requested() || outcome.is_err() || !m.failed.is_empty())
        {
            for old in &m.records {
                let Input::Retire(required) = &old.input else {
                    continue;
                };
                let Some(new) = m
                    .records
                    .iter()
                    .find(|r| r.action_id == *required && r.state == State::Applied)
                else {
                    continue;
                };
                if [&old.destination, &new.destination]
                    .iter()
                    .all(|p| inspect(&dst, p).is_ok_and(|m| m.is_some_and(|m| m.is_file())))
                {
                    let reason=format!("Both old jar {:?} and new jar {:?} remain for the same mod ID. Undo or remove the duplicate before launching.",old.destination,new.destination);
                    if let Some(f) = m.failed.iter_mut().find(|f| f.action_id == old.action_id) {
                        f.reason.push(' ');
                        f.reason.push_str(&reason);
                    } else {
                        m.failed.push(FailedAction {
                            action_id: old.action_id.clone(),
                            kind: FailureKind::Failed,
                            reason,
                        });
                    }
                }
            }
        }
        let mut result = report(&m.id);
        result.resolved_destinations = resolved
            .into_iter()
            .filter(|(id, _)| m.completed.contains(id))
            .collect();
        result.completed = m.completed;
        result.failed = m.failed;
        // RealEngine emits successful returns. A fatal I/O error bypasses that
        // path, so deliver the partial report before propagating the error.
        match outcome {
            Ok(()) => Ok(result),
            Err(error) => {
                events.emit(Event::Report(result));
                Err(error)
            }
        }
    }
}

impl Record {
    fn verify(&self, dst: &Dir) -> io::Result<()> {
        let valid = if self.directory {
            inspect(dst, &self.destination)?.is_some_and(|m| m.is_dir())
        } else {
            digest(dst, &self.destination)? == self.after
        };
        if !valid {
            return Err(verification(
                "destination failed SHA-256 or size verification",
            ));
        }
        Ok(())
    }
}
