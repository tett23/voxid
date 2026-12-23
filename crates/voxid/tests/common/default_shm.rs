//! Guard for the tests that open the default shared memory `/voxid-shm-v1`.
//!
//! The library tests of `voxid` and `voxid-hal-driver` include this file with `#[path]`.

/// Returns whether a test may initialize `/voxid-shm-v1`.
///
/// A running Voxid shares that memory with its HAL driver, so initializing it removes the
/// virtual devices of whoever runs the tests. CI sets `VOXID_TEST_DEFAULT_SHM=1`; without it,
/// this prints why the test does nothing.
pub fn default_shm_allowed(test: &str) -> bool {
    let allowed = std::env::var_os("VOXID_TEST_DEFAULT_SHM").is_some_and(|value| value == "1");
    if !allowed {
        eprintln!(
            "{test}: skipped because it initializes /voxid-shm-v1, which a running Voxid uses; \
             set VOXID_TEST_DEFAULT_SHM=1 to run it"
        );
    }
    allowed
}
