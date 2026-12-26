//! What the crate's own tests share, beside `testing`, which the app's tests use too.

/// A record [`capture_logs`] caught.
pub(crate) struct CapturedLog {
    pub(crate) level: log::Level,
    pub(crate) target: String,
    pub(crate) message: String,
}

/// Runs `f` and returns what it returned plus every record THIS thread wrote meanwhile.
pub(crate) fn capture_logs<R>(f: impl FnOnce() -> R) -> (R, Vec<CapturedLog>) {
    use std::cell::RefCell;

    thread_local! {
        static CAPTURED: RefCell<Vec<CapturedLog>> = const { RefCell::new(Vec::new()) };
    }
    struct ThreadCapture;
    impl log::Log for ThreadCapture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            let caught = CapturedLog {
                level: record.level(),
                target: record.target().to_string(),
                message: record.args().to_string(),
            };
            CAPTURED.with(|captured| captured.borrow_mut().push(caught));
        }
        fn flush(&self) {}
    }
    static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    assert!(
        *INSTALLED.get_or_init(|| {
            log::set_max_level(log::LevelFilter::Trace);
            log::set_logger(&ThreadCapture).is_ok()
        }),
        "another logger owns this test process"
    );
    CAPTURED.with(|captured| captured.borrow_mut().clear());
    let result = f();
    (
        result,
        CAPTURED.with(|captured| std::mem::take(&mut *captured.borrow_mut())),
    )
}
