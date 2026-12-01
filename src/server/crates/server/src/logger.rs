//! One line per record on stdout: `2026-01-31T12:34:56.789Z INFO message`.

use log::{Level, LevelFilter, Log, Metadata, Record};

struct Logger;

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        // Dependencies (hyper, rustls…) only from warnings up.
        let ours = record.target().starts_with("dblumi");
        if !self.enabled(record.metadata()) || (!ours && record.level() > Level::Warn) {
            return;
        }
        println!("{} {:<5} {}", dblumi_base::time::now_iso(), record.level(), record.args());
    }

    fn flush(&self) {}
}

/// `LOG_LEVEL`: fatal, error, warn, info, debug, trace.
pub fn init(level: &str) {
    let filter = match level {
        "fatal" | "error" => LevelFilter::Error,
        "warn" => LevelFilter::Warn,
        "debug" => LevelFilter::Debug,
        "trace" => LevelFilter::Trace,
        _ => LevelFilter::Info,
    };
    let _ = log::set_logger(&Logger);
    log::set_max_level(filter);
}
