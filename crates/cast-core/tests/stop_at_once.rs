//! What a process does that stops at once. The test starts itself once more to
//! see one end.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

use cast_core::{app, undo};

/// Names the file that the process which is to end writes to.
const FILE: &str = "CAST_TEST_STOP_AT_ONCE";

#[test]
fn a_process_that_stops_at_once_puts_back_what_it_changed_the_newest_first() {
    if let Some(file) = std::env::var_os(FILE) {
        let writes = |word: &'static str| {
            let file = PathBuf::from(&file);
            move || {
                let mut file = OpenOptions::new().append(true).open(file).unwrap();
                file.write_all(word.as_bytes()).unwrap();
            }
        };
        let _first = undo::at_the_end(writes("first."));
        drop(undo::at_the_end(writes("over before the end, ")));
        let _second = undo::at_the_end(writes("second, "));
        app::stop_at_once();
    }

    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("undone");
    fs::write(&file, "").unwrap();

    let ended = Command::new(std::env::current_exe().unwrap())
        .env(FILE, &file)
        .output()
        .unwrap();

    let undone = fs::read_to_string(&file).unwrap();
    assert_eq!(undone, "over before the end, second, first.");
    assert_eq!(ended.status.code(), Some(130));
}
