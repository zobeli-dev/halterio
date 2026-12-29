//! What trimming would do to a folder of run journals. Trims it in place, so
//! give it a copy: `cargo run -p halterio-engine --example journal_trim -- <copy>
//! [outline]`.

use halterio_engine::run_journal::{RunJournal, trim::Keep};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("a copy of a journals folder"));
    let keep = match args.next().as_deref() {
        Some("outline") => Keep::Outline,
        _ => Keep::LastTurn,
    };
    let journal = RunJournal::open(&dir)?;
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        let id = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let before = std::fs::metadata(&path)?.len();
        let freed = journal.trim(&id, keep)?;
        println!("{id} {before} {}", before - freed);
    }
    Ok(())
}
