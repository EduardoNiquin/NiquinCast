//! End-to-end check of the logging pipeline through the public API.
//!
//! `logging::init` installs a process-wide logger, so this file holds a single
//! test: integration test files run in their own process.

// Clippy only exempts `#[test]` functions, not their helpers.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use cast_core::logging::{self, LogConfig};
use cast_core::metrics::{self, Timer, Unit};
use serde_json::Value;

#[test]
fn events_and_metrics_are_written_as_json_lines() {
    let directory = tempfile::tempdir().unwrap();
    let config = LogConfig {
        app_name: "test-app".to_owned(),
        directory: directory.path().to_owned(),
        console_filter: "off".to_owned(),
        file_filter: "info".to_owned(),
    };

    let guard = logging::init(&config).unwrap();
    tracing::info!(frame = 42, "frame captured");
    tracing::debug!("filtered out");
    metrics::record("bitrate", 8_000_000.0, Unit::BitsPerSecond);
    drop(Timer::start("encode"));
    metrics::count("frames", u64::MAX);
    drop(guard);

    let events = read_events(directory.path());
    assert_eq!(events.len(), 4, "unexpected events: {events:#?}");

    assert_eq!(events[0]["level"], "INFO");
    assert_eq!(events[0]["fields"]["message"], "frame captured");
    assert_eq!(events[0]["fields"]["frame"], 42);

    assert_eq!(events[1]["target"], metrics::TARGET);
    assert_eq!(events[1]["fields"]["metric"], "bitrate");
    assert_eq!(events[1]["fields"]["value"], 8_000_000.0);
    assert_eq!(events[1]["fields"]["unit"], "bps");

    assert_eq!(events[2]["fields"]["metric"], "encode");
    assert_eq!(events[2]["fields"]["unit"], "ms");
    assert!(events[2]["fields"]["value"].as_f64().unwrap() >= 0.0);

    assert_eq!(events[3]["fields"]["metric"], "frames");
    assert_eq!(events[3]["fields"]["value"], u64::MAX);
    assert_eq!(events[3]["fields"]["unit"], "count");

    assert!(matches!(
        logging::init(&config),
        Err(logging::LogError::AlreadyInitialized(_))
    ));
}

fn read_events(directory: &Path) -> Vec<Value> {
    let mut files: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(
        files.len(),
        1,
        "expected exactly one log file, found {files:?}"
    );

    let contents = std::fs::read_to_string(files.remove(0)).unwrap();
    contents
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
