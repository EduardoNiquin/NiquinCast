//! What a program does with a log that is full, through the public API.
//!
//! In a file of its own: the log is one for the whole process.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use cast_core::logging::{self, LogConfig};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::{FormatTime, SystemTime};

/// As much as a program logs in a day.
const FULL: u64 = 64 * 1024 * 1024;

#[test]
fn a_program_that_starts_with_a_full_log_writes_no_more_into_it() {
    let directory = tempfile::tempdir().unwrap();
    let mut now = String::new();
    SystemTime.format_time(&mut Writer::new(&mut now)).unwrap();
    let path = directory.path().join(format!("app.{}.jsonl", &now[..10]));
    // It takes no room on the disk: nothing was ever written there.
    File::create(&path).unwrap().set_len(FULL).unwrap();
    let config = LogConfig {
        app_name: "app".to_owned(),
        directory: directory.path().to_owned(),
        console_filter: "off".to_owned(),
        file_filter: "info".to_owned(),
    };

    let guard = logging::init(&config).unwrap();
    for _ in 0..1_000 {
        tracing::info!("one more");
    }
    drop(guard);

    let mut file = File::open(&path).unwrap();
    let mut added = String::new();
    file.seek(SeekFrom::Start(FULL)).unwrap();
    file.read_to_string(&mut added).unwrap();
    assert_eq!(added, "");
}
