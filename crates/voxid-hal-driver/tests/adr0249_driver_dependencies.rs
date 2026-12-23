//! Tests for root ADR 0249: the driver does not depend on `voxid`, so that changes of the
//! application keep `Voxid.driver` the same
//! (docs/adr/0249-split-shared-memory-crate-from-core.md).

use std::collections::BTreeSet;
use std::process::Command;

/// Names of the packages that the macOS driver is built from. `cargo tree` resolves them for
/// macOS on every platform.
fn driver_packages() -> BTreeSet<String> {
    let output = Command::new(env!("CARGO"))
        .args(["tree", "--package", "voxid-hal-driver", "--edges", "no-dev"])
        .args(["--target", "aarch64-apple-darwin"])
        .args(["--prefix", "none", "--locked"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo tree must run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("package names are UTF-8")
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

#[test]
fn adr0249_i1_driver_depends_only_on_voxid_shm_and_libc() {
    let expected = ["libc", "voxid-hal-driver", "voxid-shm"].map(str::to_string);
    assert_eq!(driver_packages(), BTreeSet::from(expected));
}
