//! A session's sandbox record is one registry row, and the edge refuses a
//! row's write over 16 KB together with everything pushed beside it. A
//! session may have hundreds of sandboxes, each with its last runs, so the
//! record is cut to fit before it is written: old runs and long commands
//! first, then sandboxes that do nothing. The host keeps all of it, and its
//! answers (`CloudSandboxRuns`) are never cut.

use crate::cloud_sandbox::{SandboxRunSummary, SessionSandbox, SessionSandboxState};

/// The most a record takes on the wire. The row's own id, clocks and cleared
/// fields come on top of it, under the edge's 16 KB.
pub const RECORD_MAX: usize = 12 * 1024;

/// How much of each part is kept, for the record's first sandbox and for the
/// others.
struct Cut {
    runs: usize,
    command: usize,
    other_runs: usize,
    other_command: usize,
    files: usize,
    words: usize,
}

const CUTS: [Cut; 4] = [
    Cut {
        runs: 10,
        command: 500,
        other_runs: 3,
        other_command: 200,
        files: 100,
        words: 500,
    },
    Cut {
        runs: 10,
        command: 200,
        other_runs: 1,
        other_command: 120,
        files: 50,
        words: 300,
    },
    Cut {
        runs: 5,
        command: 120,
        other_runs: 0,
        other_command: 80,
        files: 20,
        words: 200,
    },
    Cut {
        runs: 2,
        command: 80,
        other_runs: 0,
        other_command: 40,
        files: 5,
        words: 120,
    },
];

/// How long `value` is in the edge's own count: `JSON.stringify(…).length`.
pub fn wire_len<T: serde::Serialize>(value: &T) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |json| json.encode_utf16().count())
}

fn cut_text(text: &mut String, max: usize) {
    if text.chars().count() > max {
        *text = text.chars().take(max.saturating_sub(1)).collect();
        text.push('\u{2026}');
    }
}

fn cut_run(run: &mut SandboxRunSummary, command: usize, words: usize) {
    cut_text(&mut run.command, command);
    if let Some(reason) = &mut run.held_reason {
        cut_text(reason, words);
    }
}

impl SessionSandbox {
    /// Whether it is at work: running a command, or a background run is
    /// alive.
    pub fn is_at_work(&self) -> bool {
        self.state == SessionSandboxState::Running
            || self.live_runs > 0
            || self.run.as_ref().is_some_and(|run| run.ended_at.is_none())
    }

    /// This record within `max` ([`wire_len`]).
    pub fn fitted(&self, max: usize) -> SessionSandbox {
        let mut record = self.clone();
        for cut in &CUTS {
            if wire_len(&record) <= max {
                return record;
            }
            record.cut(cut.runs, cut.command, cut.files, cut.words);
            for other in &mut record.others {
                other.cut(cut.other_runs, cut.other_command, cut.files, cut.words);
            }
        }
        if wire_len(&record) > max {
            record.leave_some_out(max);
        }
        record
    }

    fn cut(&mut self, runs: usize, command: usize, files: usize, words: usize) {
        // The run whose changes are held says why.
        let held = self.held_patch.as_ref().map(|held| held.run_id.clone());
        let mut n = 0;
        self.runs.retain(|run| {
            n += 1;
            n <= runs || Some(&run.id) == held.as_ref()
        });
        for run in self.runs.iter_mut().chain(&mut self.run) {
            cut_run(run, command, words);
        }
        if let Some(message) = &mut self.message {
            cut_text(message, words);
        }
        if let Some(held) = &mut self.held_patch
            && held.files.len() > files
        {
            held.more_files += (held.files.len() - files) as u32;
            held.files.truncate(files);
        }
    }

    /// Keep the others that fit, those at work first, then those that need
    /// the person; the rest is counted.
    fn leave_some_out(&mut self, max: usize) {
        use SessionSandboxState as S;
        let others = std::mem::take(&mut self.others);
        // With the most the two counts take.
        (self.more_sandboxes, self.more_at_work) = (u32::MAX, u32::MAX);
        let mut left = max.saturating_sub(wire_len(self) + "\"others\":[],".len());
        (self.more_sandboxes, self.more_at_work) = (0, 0);
        let mut ranked: Vec<usize> = (0..others.len()).collect();
        ranked.sort_by_key(|&ix| {
            let one = &others[ix];
            match one.state {
                _ if one.is_at_work() => 0,
                _ if one.held_patch.is_some() => 1,
                S::Error | S::Creating | S::Starting | S::Syncing => 2,
                S::Idle | S::Stopping | S::Running => 3,
                S::Stopped => 4,
                S::Deleted => 5,
            }
        });
        let mut kept = vec![false; others.len()];
        for ix in ranked {
            let len = wire_len(&others[ix]) + 1;
            if len <= left {
                left -= len;
                kept[ix] = true;
            } else if others[ix].state != S::Deleted {
                self.more_sandboxes += 1;
                self.more_at_work += u32::from(others[ix].is_at_work());
            }
        }
        self.others = others
            .into_iter()
            .zip(kept)
            .filter_map(|(one, kept)| kept.then_some(one))
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_sandbox::{ChangedFile, FileChange, HeldPatch, RECORD_COMMAND_CHARS};

    fn run(n: usize, command: usize) -> SandboxRunSummary {
        SandboxRunSummary {
            id: format!("r-0123456789abcdef-{n}"),
            command: "ü".repeat(command),
            started_at: 1_766_400_000_000,
            ended_at: Some(1_766_400_060_000),
            exit_code: Some(0),
            duration_ms: Some(60_000),
            ..Default::default()
        }
    }

    fn sandbox(n: usize, runs: usize, command: usize) -> SessionSandbox {
        let runs: Vec<_> = (0..runs).map(|r| run(r, command)).collect();
        SessionSandbox {
            session_id: "0b7a9f3e-95a4-4f0e-8a3b-0f0f6c1d2e3f".into(),
            sandbox_id: Some(format!("sb-0b7a9f3e-95a4-4f0e-8a3b-{n:012}")),
            host_device_id: "0b7a9f3e-95a4-4f0e-8a3b-0f0f6c1d2e3f".into(),
            state: SessionSandboxState::Idle,
            machine: Some("default".into()),
            cores: Some(4),
            memory_gb: Some(8.0),
            run: runs.first().cloned(),
            runs,
            name: (n > 0).then(|| format!("shard-{n}")),
            updated_at: 1_766_400_060_000,
            ..Default::default()
        }
    }

    fn session(count: usize, runs: usize, command: usize) -> SessionSandbox {
        SessionSandbox {
            others: (1..count).map(|n| sandbox(n, runs, command)).collect(),
            ..sandbox(0, runs, command)
        }
    }

    #[test]
    fn a_record_that_fits_is_left_alone() {
        let small = session(3, 3, 60);
        assert_eq!(small.fitted(RECORD_MAX), small);
    }

    #[test]
    fn any_number_of_sandboxes_and_runs_fits_and_all_are_counted() {
        for count in [1, 8, 50, 300] {
            for (runs, command) in [(1, 20), (10, 60), (10, RECORD_COMMAND_CHARS)] {
                let whole = session(count, runs, command);
                let fitted = whole.fitted(RECORD_MAX);
                assert!(
                    wire_len(&fitted) <= RECORD_MAX,
                    "{count} sandboxes, {runs} runs of {command}: {}",
                    wire_len(&fitted)
                );
                assert_eq!(fitted.count(), count);
                assert!(fitted.run.is_some() && !fitted.runs.is_empty());
                if count == 8 {
                    assert_eq!(fitted.others.len(), 7);
                }
                // Most of the room is used.
                if count == 300 {
                    assert!(fitted.others.len() > 15, "{}", fitted.others.len());
                }
            }
        }
    }

    #[test]
    fn those_at_work_or_with_held_changes_stay_and_deleted_ones_go_first() {
        let mut whole = session(300, 1, 40);
        for (ix, one) in whole.others.iter_mut().enumerate() {
            one.state = match ix {
                0..100 => SessionSandboxState::Deleted,
                200..205 => SessionSandboxState::Running,
                _ => SessionSandboxState::Stopped,
            };
        }
        whole.others[298].held_patch = Some(HeldPatch {
            run_id: "r-1".into(),
            ..Default::default()
        });
        let fitted = whole.fitted(RECORD_MAX);
        let names: Vec<_> = fitted
            .others
            .iter()
            .filter_map(|o| o.name.clone())
            .collect();
        for name in ["shard-201", "shard-205", "shard-299"] {
            assert!(names.iter().any(|n| n == name), "{name}");
        }
        assert!(
            fitted
                .others
                .iter()
                .all(|o| o.state != SessionSandboxState::Deleted)
        );
        // The deleted ones are nobody's to count.
        assert_eq!(fitted.count(), 200);
        assert_eq!(fitted.more_at_work, 0);

        for one in &mut whole.others {
            one.state = SessionSandboxState::Running;
        }
        let busy = whole.fitted(RECORD_MAX);
        assert!(busy.more_at_work > 0);
        assert_eq!(busy.more_at_work, busy.more_sandboxes);
    }

    #[test]
    fn held_changes_keep_their_count_and_their_reason() {
        let mut whole = sandbox(0, 10, 500);
        whole.runs[9].held_reason = Some("The folder changed.".into());
        whole.held_patch = Some(HeldPatch {
            run_id: whole.runs[9].id.clone(),
            files: (0..2_000)
                .map(|n| ChangedFile {
                    path: format!("src/generated/file-{n}.rs"),
                    change: FileChange::Modified,
                    binary: false,
                })
                .collect(),
            ..Default::default()
        });
        let fitted = whole.fitted(RECORD_MAX);
        assert!(wire_len(&fitted) <= RECORD_MAX);
        let held = fitted.held_patch.as_ref().unwrap();
        assert_eq!(held.count(), 2_000);
        let why = fitted.runs.iter().find(|r| r.id == held.run_id).unwrap();
        assert_eq!(why.held_reason.as_deref(), Some("The folder changed."));
    }
}
