//! Contract and live verification tests for root ADR 0217:
//! macOS default icon bundling, AppleDouble (`._*`) exclusion, signature preservation,
//! and `diskutil image create from` DMG migration. Also covers the entitlements hook of
//! root ADR 0189.

#![cfg(all(unix, not(target_family = "wasm")))]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Runs the tests of this file one at a time. A process that another test starts while a script is
/// being written keeps the script open, and Linux then refuses to run it ("Text file busy").
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn unique_temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0217-{name}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_executable(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

fn path_with_mock_bin(mock_bin: &Path) -> String {
    let current = std::env::var("PATH").unwrap_or_default();
    format!("{}:{current}", mock_bin.display())
}

/// Lays out a repository under `tmp` in which `build-app-bundle.sh --skip-build` runs on stub binaries.
fn mock_app_bundle_repo(tmp: &Path) -> PathBuf {
    let mock_repo = tmp.join("repo");
    fs::create_dir_all(mock_repo.join("scripts/macos")).unwrap();
    fs::create_dir_all(mock_repo.join("assets")).unwrap();
    fs::create_dir_all(mock_repo.join("target/release/Voxid.driver/Contents/MacOS")).unwrap();
    fs::write(
        mock_repo.join("Cargo.toml"),
        "[workspace.package]\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::copy(
        repo_root().join("scripts/macos/build-app-bundle.sh"),
        mock_repo.join("scripts/macos/build-app-bundle.sh"),
    )
    .unwrap();
    let mut perms = fs::metadata(mock_repo.join("scripts/macos/build-app-bundle.sh"))
        .unwrap()
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(mock_repo.join("scripts/macos/build-app-bundle.sh"), perms).unwrap();
    write_executable(
        &mock_repo.join("scripts/macos/build-driver-bundle.sh"),
        "#!/bin/sh\nexit 0\n",
    );
    write_executable(
        &mock_repo.join("scripts/macos/uninstall-voxid.sh"),
        "#!/bin/sh\necho uninstall\n",
    );
    write_executable(&mock_repo.join("target/release/voxid-gui"), "#!/bin/sh\n");
    write_executable(&mock_repo.join("target/release/voxid"), "#!/bin/sh\n");
    fs::write(mock_repo.join("assets/Voxid.icns"), b"icnsDEFAULT").unwrap();
    mock_repo
}

#[test]
fn adr0217_a1_generate_icns_cli_contract() {
    let _guard = one_at_a_time();
    let root = repo_root();
    let script = root.join("scripts/macos/generate-icns.sh");
    assert!(
        script.is_file(),
        "generate-icns.sh must exist at {}",
        script.display()
    );

    // --help exits 0 and prints exact Usage line.
    let help = Command::new(&script).arg("--help").output().unwrap();
    assert_eq!(help.status.code(), Some(0));
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(
        help_out.contains("Usage: generate-icns.sh [--input <SVG>] [--output <ICNS>]"),
        "unexpected help output: {help_out}"
    );

    // Unknown option and missing argument exit 2.
    let unknown = Command::new(&script).arg("--bogus").output().unwrap();
    assert_eq!(unknown.status.code(), Some(2));
    let missing_arg = Command::new(&script).arg("--input").output().unwrap();
    assert_eq!(missing_arg.status.code(), Some(2));
    let missing_out_arg = Command::new(&script).arg("--output").output().unwrap();
    assert_eq!(missing_out_arg.status.code(), Some(2));

    let tmp = unique_temp_dir("gen-icns");
    let mock_bin = tmp.join("bin");
    let log_file = tmp.join("calls.log");
    fs::create_dir_all(&mock_bin).unwrap();
    fs::write(&log_file, "").unwrap();

    // Missing input SVG exits 1.
    let missing_svg = Command::new(&script)
        .arg("--input")
        .arg(tmp.join("does-not-exist.svg"))
        .arg("--output")
        .arg(tmp.join("out.icns"))
        .env("PATH", path_with_mock_bin(&mock_bin))
        .output()
        .unwrap();
    assert_eq!(missing_svg.status.code(), Some(1));

    // Missing required tools exits 1 even when SVG exists.
    let svg = tmp.join("icon.svg");
    fs::write(&svg, "<svg></svg>").unwrap();
    let empty_bin = tmp.join("empty-bin");
    fs::create_dir_all(&empty_bin).unwrap();
    let missing_tools = Command::new(&script)
        .arg("--input")
        .arg(&svg)
        .arg("--output")
        .arg(tmp.join("out.icns"))
        .env("PATH", &empty_bin)
        .output()
        .unwrap();
    assert_eq!(missing_tools.status.code(), Some(1));

    // Mock qlmanage, sips, iconutil and verify all 10 iconset sizes are generated.
    write_executable(
        &mock_bin.join("qlmanage"),
        r#"#!/bin/sh
set -eu
out_dir=""
input=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out_dir="$2"; shift 2 ;;
    -t) shift 1 ;;
    -s) shift 2 ;;
    *) input="$1"; shift 1 ;;
  esac
done
printf 'qlmanage %s\n' "$input" >> "$MOCK_LOG"
printf 'PNG' > "$out_dir/$(basename -- "$input").png"
"#,
    );
    write_executable(
        &mock_bin.join("sips"),
        r#"#!/bin/sh
set -eu
h=""
w=""
out=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -z) h="$2"; w="$3"; shift 3 ;;
    --out) out="$2"; shift 2 ;;
    *) shift 1 ;;
  esac
done
printf 'sips %sx%s %s\n' "$h" "$w" "$(basename -- "$out")" >> "$MOCK_LOG"
printf 'PNG' > "$out"
"#,
    );
    write_executable(
        &mock_bin.join("iconutil"),
        r#"#!/bin/sh
set -eu
out=""
src=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -c) shift 2 ;;
    -o) out="$2"; shift 2 ;;
    *) src="$1"; shift 1 ;;
  esac
done
printf 'iconutil %s\n' "$src" >> "$MOCK_LOG"
printf 'icnsMOCK' > "$out"
"#,
    );

    let out_icns = tmp.join("nested/Voxid.icns");
    let ok = Command::new(&script)
        .arg("--input")
        .arg(&svg)
        .arg("--output")
        .arg(&out_icns)
        .env("PATH", path_with_mock_bin(&mock_bin))
        .env("MOCK_LOG", &log_file)
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "generate-icns.sh failed: stdout={} stderr={}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(out_icns.is_file());

    let log = fs::read_to_string(&log_file).unwrap();
    let expected_sizes = [
        "sips 16x16 icon_16x16.png",
        "sips 32x32 icon_16x16@2x.png",
        "sips 32x32 icon_32x32.png",
        "sips 64x64 icon_32x32@2x.png",
        "sips 128x128 icon_128x128.png",
        "sips 256x256 icon_128x128@2x.png",
        "sips 256x256 icon_256x256.png",
        "sips 512x512 icon_256x256@2x.png",
        "sips 512x512 icon_512x512.png",
        "sips 1024x1024 icon_512x512@2x.png",
    ];
    for entry in expected_sizes {
        assert!(log.contains(entry), "missing {entry} in log:\n{log}");
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn adr0217_i1_a1_app_bundle_script_bundles_default_icon_and_uninstaller_before_signing() {
    let _guard = one_at_a_time();
    let root = repo_root();
    let icns_path = root.join("assets/Voxid.icns");
    assert!(
        icns_path.is_file(),
        "default icon must exist at {}",
        icns_path.display()
    );
    let icns_bytes = fs::read(&icns_path).unwrap();
    assert!(
        icns_bytes.len() > 8 && &icns_bytes[..4] == b"icns",
        "assets/Voxid.icns must start with 'icns' magic bytes"
    );

    let script_path = root.join("scripts/macos/build-app-bundle.sh");
    let content = fs::read_to_string(&script_path).unwrap();

    // Must export COPYFILE_DISABLE=1 and COPY_EXTENDED_ATTRIBUTES_DISABLE=1.
    assert!(content.contains("export COPYFILE_DISABLE=1"));
    assert!(content.contains("export COPY_EXTENDED_ATTRIBUTES_DISABLE=1"));

    // Must default ICON_PATH to $REPO_ROOT/assets/Voxid.icns and NOT reuse existing FINAL_DIR .icns.
    assert!(content.contains("$REPO_ROOT/assets/Voxid.icns"));
    assert!(
        !content.contains(r#"elif [ -f "$FINAL_DIR/Contents/Resources/Voxid.icns" ]; then"#),
        "must remove legacy reuse of existing FINAL_DIR Voxid.icns"
    );

    // Must always emit CFBundleIconFile = Voxid.icns.
    assert!(content.contains("<key>CFBundleIconFile</key>"));
    assert!(content.contains("<string>Voxid.icns</string>"));

    // Must copy uninstall-voxid.sh and delete ._* BEFORE calling sign_target.
    let uninstall_pos = content
        .find(r#"$STAGING_DIR/Contents/Resources/uninstall-voxid.sh"#)
        .expect("build-app-bundle.sh must bundle uninstall-voxid.sh");
    let sign_pos = content
        .find(r#"sign_target "$STAGING_DIR""#)
        .expect("build-app-bundle.sh must sign staging dir");
    assert!(
        uninstall_pos < sign_pos,
        "uninstall-voxid.sh must be copied before signing Voxid.app"
    );

    // Behavioral check with mock repo layout: --icon > VOXID_MACOS_ICON > default assets/Voxid.icns.
    let tmp = unique_temp_dir("app-bundle");
    let mock_repo = mock_app_bundle_repo(&tmp);
    let env_icon = tmp.join("env.icns");
    let cli_icon = tmp.join("cli.icns");
    fs::write(&env_icon, b"icnsENV").unwrap();
    fs::write(&cli_icon, b"icnsCLI").unwrap();

    let mock_bin = tmp.join("bin");
    write_executable(&mock_bin.join("codesign"), "#!/bin/sh\nexit 0\n");

    let run_bundle = |extra_args: &[&str], env_val: Option<&Path>| {
        let mut cmd = Command::new(mock_repo.join("scripts/macos/build-app-bundle.sh"));
        cmd.args(["--profile", "release", "--skip-build"])
            .args(extra_args)
            .env("PATH", path_with_mock_bin(&mock_bin));
        if let Some(val) = env_val {
            cmd.env("VOXID_MACOS_ICON", val);
        } else {
            cmd.env_remove("VOXID_MACOS_ICON");
        }
        cmd.output().unwrap()
    };

    // 1. Default icon
    let out1 = run_bundle(&[], None);
    assert!(
        out1.status.success(),
        "default icon build failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let app = mock_repo.join("target/release/Voxid.app");
    assert_eq!(
        fs::read(app.join("Contents/Resources/Voxid.icns")).unwrap(),
        b"icnsDEFAULT"
    );
    assert!(app.join("Contents/Resources/uninstall-voxid.sh").is_file());
    let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    assert!(plist.contains("<key>CFBundleIconFile</key>"));
    assert!(plist.contains("<string>Voxid.icns</string>"));

    // 2. VOXID_MACOS_ICON overrides default
    let out2 = run_bundle(&[], Some(&env_icon));
    assert!(out2.status.success());
    assert_eq!(
        fs::read(app.join("Contents/Resources/Voxid.icns")).unwrap(),
        b"icnsENV"
    );

    // 3. --icon overrides VOXID_MACOS_ICON
    let out3 = run_bundle(&["--icon", cli_icon.to_str().unwrap()], Some(&env_icon));
    assert!(out3.status.success());
    assert_eq!(
        fs::read(app.join("Contents/Resources/Voxid.icns")).unwrap(),
        b"icnsCLI"
    );

    // 4. Missing --icon exits 1
    let missing = tmp.join("missing.icns");
    let out4 = run_bundle(&["--icon", missing.to_str().unwrap()], None);
    assert_eq!(out4.status.code(), Some(1));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn adr0189_app_bundle_script_signs_app_and_executables_with_entitlements() {
    let _guard = one_at_a_time();
    let tmp = unique_temp_dir("app-entitlements");
    let mock_repo = mock_app_bundle_repo(&tmp);
    write_executable(
        &mock_repo.join("target/release/Voxid.driver/Contents/MacOS/Voxid"),
        "#!/bin/sh\n",
    );
    let entitlements = tmp.join("voxid.entitlements");
    fs::write(&entitlements, "<plist/>").unwrap();
    let entitlements = entitlements.to_str().unwrap();

    let mock_bin = tmp.join("bin");
    write_executable(
        &mock_bin.join("codesign"),
        "#!/bin/sh\necho \"$*\" >> \"$MOCK_LOG\"\n",
    );

    // Paths inside the staged app, and whether each one takes the entitlements.
    let targets = [
        (
            "/Contents/Resources/Voxid.driver/Contents/MacOS/Voxid",
            false,
        ),
        ("/Contents/Resources/Voxid.driver", false),
        ("/Contents/MacOS/voxid", true),
        ("/Contents/MacOS/voxid-gui", true),
        ("", true),
    ];

    for (case, identity) in [("adhoc", None), ("identity", Some("X"))] {
        for with_entitlements in [true, false] {
            let log_path = tmp.join(format!("{case}-{with_entitlements}.log"));
            let mut cmd = Command::new(mock_repo.join("scripts/macos/build-app-bundle.sh"));
            cmd.args(["--profile", "release", "--skip-build"])
                .env("PATH", path_with_mock_bin(&mock_bin))
                .env("MOCK_LOG", &log_path)
                .env_remove("VOXID_MACOS_ICON")
                .env_remove("VOXID_CODESIGN_IDENTITY")
                .env_remove("VOXID_MACOS_ENTITLEMENTS");
            if let Some(identity) = identity {
                cmd.args(["--sign-identity", identity]);
            }
            if with_entitlements {
                cmd.args(["--entitlements", entitlements]);
            }
            let out = cmd.output().unwrap();
            assert!(
                out.status.success(),
                "{case}: build-app-bundle.sh failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );

            let log = fs::read_to_string(&log_path).unwrap();
            let signings: Vec<&str> = log.lines().filter(|l| l.contains("--sign ")).collect();
            assert_eq!(signings.len(), targets.len(), "{case}: signings:\n{log}");
            let expected_identity = format!("--sign {} ", identity.unwrap_or("-"));
            for (line, (suffix, takes_entitlements)) in signings.iter().zip(targets) {
                // The staged app is `.Voxid.app.staging.<pid>`.
                let (_, staged) = line.rsplit_once("/.Voxid.app.staging.").unwrap();
                let inside = staged.trim_start_matches(|c: char| c.is_ascii_digit());
                assert_eq!(inside, suffix, "{case}: signing order:\n{log}");
                assert!(line.contains(&expected_identity), "{case}: {line}");
                assert_eq!(
                    line.contains(&format!("--entitlements {entitlements} ")),
                    with_entitlements && takes_entitlements,
                    "{case}, entitlements given: {with_entitlements}, target {suffix:?}: {line}"
                );
                assert_eq!(
                    line.contains("--entitlements"),
                    with_entitlements && takes_entitlements,
                    "{case}: {line}"
                );
            }
        }
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn adr0217_i2_i3_i4_a1_pkg_script_strips_appledouble_and_preserves_signature() {
    let _guard = one_at_a_time();
    let root = repo_root();
    let script_path = root.join("scripts/macos/build-macos-pkg.sh");
    let content = fs::read_to_string(&script_path).unwrap();

    // Structural requirements from ADR 0217.
    assert!(content.contains("export COPYFILE_DISABLE=1"));
    assert!(content.contains("export COPY_EXTENDED_ATTRIBUTES_DISABLE=1"));
    assert!(content.contains("Darwin"));
    assert!(content.contains("-X"));
    assert_eq!(
        content.matches("--compression legacy").count(),
        3,
        "all 3 pkgbuild calls must pass --compression legacy"
    );
    assert!(content.contains("mkbom -i"));
    assert!(content.contains("lsbom"));
    assert!(content.contains("000000000000"));
    assert!(content.contains("pkgutil --payload-files"));
    assert!(
        content.contains(r#"if [ ! -f "$APP_ROOT/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh" ]"#),
        "must preserve existing uninstall-voxid.sh inside signed Voxid.app"
    );

    // Dry-run strips ._* from staged bundle and preserves existing uninstall-voxid.sh.
    let tmp = unique_temp_dir("pkg-mock");
    let app = tmp.join("Voxid.app");
    fs::create_dir_all(app.join("Contents/Resources")).unwrap();
    fs::write(app.join("Contents/Resources/Voxid.icns"), b"icnsTEST").unwrap();
    fs::write(
        app.join("Contents/Resources/uninstall-voxid.sh"),
        "#!/bin/sh\n# signed-original\n",
    )
    .unwrap();
    fs::write(app.join("Contents/Resources/._dummy"), b"appledouble").unwrap();

    let out_dry = tmp.join("out-dry");
    let dry = Command::new(&script_path)
        .args([
            "--app",
            app.to_str().unwrap(),
            "--out-dir",
            out_dry.to_str().unwrap(),
            "--arch",
            "arm64",
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(
        dry.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(
        !out_dry
            .join("stage/app-root/Applications/Voxid.app/Contents/Resources/._dummy")
            .exists(),
        "._dummy must be removed during staging"
    );
    let kept_uninstaller = fs::read_to_string(
        out_dry.join("stage/app-root/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh"),
    )
    .unwrap();
    assert!(
        kept_uninstaller.contains("# signed-original"),
        "existing uninstall-voxid.sh must not be overwritten"
    );

    // Mock pkgbuild/pkgutil/mkbom/lsbom/productbuild and verify failure when ._* remains.
    let mock_bin = tmp.join("bin");
    write_executable(
        &mock_bin.join("pkgbuild"),
        r#"#!/bin/sh
set -eu
root=""
scripts=""
out=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --root) root="$2"; shift 2 ;;
    --scripts) scripts="$2"; shift 2 ;;
    --identifier|--version|--install-location|--compression) shift 2 ;;
    *) out="$1"; shift 1 ;;
  esac
done
mkdir -p "$out.dir/Scripts"
printf '<pkg-info numberOfFiles="1"/>\n' > "$out.dir/PackageInfo"
(cd "$root" && find . -print | cpio -o --format odc 2>/dev/null | gzip -c > "$out.dir/Payload")
printf '.\t40755\t501/20\n./._leak\t100644\t501/20\t1\t0\n' > "$out.dir/Bom"
if [ -n "$scripts" ] && [ -d "$scripts" ]; then
  cp -R "$scripts/." "$out.dir/Scripts/"
fi
touch "$out.dir/Scripts/._postinstall"
mv "$out.dir" "$out"
"#,
    );
    write_executable(
        &mock_bin.join("productbuild"),
        r#"#!/bin/sh
set -eu
out=""
pkg_path=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --distribution|--identifier|--version) shift 2 ;;
    --package-path) pkg_path="$2"; shift 2 ;;
    *) out="$1"; shift 1 ;;
  esac
done
rm -rf "$out"
mkdir -p "$out"
cp -R "$pkg_path"/*.pkg "$out/"
"#,
    );
    write_executable(
        &mock_bin.join("mkbom"),
        r#"#!/bin/sh
set -eu
if [ "$1" = "-i" ]; then
  cp "$2" "$3"
else
  # Emit deterministic mock Bom tab-separated lines with uid/gid 501/20.
  src="$1"
  dst="$2"
  (cd "$src" && find . -print | sed 's/$/\t100644\t501\/20/') > "$dst"
fi
"#,
    );
    write_executable(
        &mock_bin.join("lsbom"),
        r#"#!/bin/sh
set -eu
if [ "${1:-}" = "-p" ] && [ "${2:-}" = "f" ]; then
  awk -F'\t' '{print $1}' "$3"
else
  cat "$1"
fi
"#,
    );
    write_executable(
        &mock_bin.join("pkgutil"),
        r#"#!/bin/sh
set -eu
case "$1" in
  --expand)
    rm -rf "$3"
    cp -R "$2" "$3"
    ;;
  --flatten)
    rm -rf "$3"
    cp -R "$2" "$3"
    ;;
  --payload-files)
    if [ "${MOCK_FORCE_LEAK:-0}" = "1" ]; then
      printf './Applications/Voxid.app/Contents/Resources/Voxid.icns\n'
      printf './Applications/Voxid.app/Contents/Resources/._leaked\n'
    else
      printf './Applications/Voxid.app/Contents/Resources/Voxid.icns\n'
    fi
    ;;
  *)
    exit 1
    ;;
esac
"#,
    );

    // Clean mock run succeeds and strips ._postinstall and Bom/Payload ._* entries.
    let out_clean = tmp.join("out-clean");
    let clean = Command::new(&script_path)
        .args([
            "--app",
            app.to_str().unwrap(),
            "--out-dir",
            out_clean.to_str().unwrap(),
            "--arch",
            "arm64",
        ])
        .env("PATH", path_with_mock_bin(&mock_bin))
        .env("MOCK_FORCE_LEAK", "0")
        .output()
        .unwrap();
    assert!(
        clean.status.success(),
        "clean mock pkg build failed: stdout={} stderr={}",
        String::from_utf8_lossy(&clean.stdout),
        String::from_utf8_lossy(&clean.stderr)
    );
    let final_pkg = out_clean.join("Voxid-macos-arm64.pkg");
    let bom = fs::read_to_string(final_pkg.join("VoxidApp.pkg/Bom")).unwrap();
    assert!(
        bom.contains("\t0/0"),
        "expected normalized 0/0 owner in Bom:\n{bom}"
    );
    assert!(!bom.contains("._"), "Bom must not contain ._*:\n{bom}");
    assert!(
        !final_pkg
            .join("VoxidApp.pkg/Scripts/._postinstall")
            .exists(),
        "._postinstall must be stripped from Scripts"
    );

    // Leak mock run MUST fail non-zero.
    let out_leak = tmp.join("out-leak");
    let leak = Command::new(&script_path)
        .args([
            "--app",
            app.to_str().unwrap(),
            "--out-dir",
            out_leak.to_str().unwrap(),
            "--arch",
            "arm64",
        ])
        .env("PATH", path_with_mock_bin(&mock_bin))
        .env("MOCK_FORCE_LEAK", "1")
        .output()
        .unwrap();
    assert!(
        !leak.status.success(),
        "build-macos-pkg.sh must fail when ._* remains in payload"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn adr0217_i5_a1_dmg_script_prefers_diskutil_and_falls_back_to_hdiutil() {
    let _guard = one_at_a_time();
    let root = repo_root();
    let script_path = root.join("scripts/macos/build-macos-dmg.sh");

    let tmp = unique_temp_dir("dmg-mock");
    let app = tmp.join("Voxid.app");
    fs::create_dir_all(app.join("Contents/Resources")).unwrap();
    fs::write(app.join("Contents/Resources/._dummy"), b"appledouble").unwrap();
    fs::write(app.join("Contents/Resources/Voxid.icns"), b"icnsTEST").unwrap();

    let mock_bin = tmp.join("bin");
    let log_diskutil = tmp.join("diskutil.log");
    let log_fallback = tmp.join("fallback.log");
    fs::write(&log_diskutil, "").unwrap();
    fs::write(&log_fallback, "").unwrap();

    write_executable(
        &mock_bin.join("diskutil"),
        r#"#!/bin/sh
set -eu
if [ "${1:-}" = "help" ] && [ "${2:-}" = "image" ] && [ "${3:-}" = "create" ] && [ "${4:-}" = "from" ]; then
  if [ "${MOCK_DISKUTIL_HAS_IMAGE_CREATE:-1}" = "1" ]; then
    exit 0
  else
    exit 1
  fi
fi
printf 'diskutil %s\n' "$*" >> "$MOCK_LOG"
# Verify staging dir has no ._* files.
stage=""
out=""
for arg in "$@"; do
  prev="${out:-}"
  out="$arg"
  stage="$prev"
done
if find "$stage" -name '._*' | grep -q .; then
  echo "error: ._* leaked into dmg stage" >&2
  exit 99
fi
printf 'DMG' > "$out"
"#,
    );
    write_executable(
        &mock_bin.join("hdiutil"),
        r#"#!/bin/sh
set -eu
printf 'hdiutil %s\n' "$*" >> "$MOCK_LOG"
out=""
for arg in "$@"; do
  out="$arg"
done
printf 'DMG' > "$out"
"#,
    );

    // 1. diskutil supports `image create from` -> uses diskutil, never calls hdiutil.
    let out1 = tmp.join("out-diskutil");
    let r1 = Command::new(&script_path)
        .args([
            "--app",
            app.to_str().unwrap(),
            "--out-dir",
            out1.to_str().unwrap(),
            "--arch",
            "arm64",
        ])
        .env("PATH", path_with_mock_bin(&mock_bin))
        .env("MOCK_DISKUTIL_HAS_IMAGE_CREATE", "1")
        .env("MOCK_LOG", &log_diskutil)
        .output()
        .unwrap();
    assert!(
        r1.status.success(),
        "diskutil dmg path failed: stdout={} stderr={}",
        String::from_utf8_lossy(&r1.stdout),
        String::from_utf8_lossy(&r1.stderr)
    );
    let log1 = fs::read_to_string(&log_diskutil).unwrap();
    assert!(
        log1.contains("diskutil image create from --format UDZO --volumeName Voxid"),
        "expected diskutil image create from invocation, got:\n{log1}"
    );
    assert!(
        !log1.contains("hdiutil"),
        "hdiutil must not be called when diskutil image create from is available:\n{log1}"
    );

    // 2. diskutil lacks `image create from` -> falls back to hdiutil create.
    let out2 = tmp.join("out-fallback");
    let r2 = Command::new(&script_path)
        .args([
            "--app",
            app.to_str().unwrap(),
            "--out-dir",
            out2.to_str().unwrap(),
            "--arch",
            "arm64",
        ])
        .env("PATH", path_with_mock_bin(&mock_bin))
        .env("MOCK_DISKUTIL_HAS_IMAGE_CREATE", "0")
        .env("MOCK_LOG", &log_fallback)
        .output()
        .unwrap();
    assert!(
        r2.status.success(),
        "hdiutil fallback path failed: stdout={} stderr={}",
        String::from_utf8_lossy(&r2.stdout),
        String::from_utf8_lossy(&r2.stderr)
    );
    let log2 = fs::read_to_string(&log_fallback).unwrap();
    assert!(
        log2.contains("hdiutil create -volname Voxid -srcfolder"),
        "expected hdiutil create fallback, got:\n{log2}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(target_os = "macos")]
#[test]
fn adr0217_i1_i2_i3_i4_i5_a2_a3_macos_live_pkg_and_dmg_verification() {
    let _guard = one_at_a_time();
    let root = repo_root();
    let tmp = unique_temp_dir("macos-live");
    let work_repo = tmp.join("repo");
    fs::create_dir_all(work_repo.join("scripts/macos")).unwrap();
    fs::create_dir_all(work_repo.join("assets")).unwrap();
    fs::create_dir_all(work_repo.join("target/release")).unwrap();

    fs::write(
        work_repo.join("Cargo.toml"),
        "[workspace.package]\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::create_dir_all(work_repo.join("crates/voxid-hal-driver")).unwrap();
    fs::write(
        work_repo.join("crates/voxid-hal-driver/Cargo.toml"),
        "[package]\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::copy(
        root.join("assets/Voxid.icns"),
        work_repo.join("assets/Voxid.icns"),
    )
    .unwrap();
    for name in [
        "build-driver-bundle.sh",
        "build-app-bundle.sh",
        "build-macos-pkg.sh",
        "build-macos-dmg.sh",
        "uninstall-voxid.sh",
    ] {
        let dst = work_repo.join("scripts/macos").join(name);
        fs::copy(root.join("scripts/macos").join(name), &dst).unwrap();
        let mut perms = fs::metadata(&dst).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&dst, perms).unwrap();
    }

    // Build minimal real Mach-O stubs via cc so codesign genuinely signs and verifies them.
    let main_c = tmp.join("main.c");
    let drv_c = tmp.join("drv.c");
    fs::write(&main_c, "int main(void) { return 0; }\n").unwrap();
    fs::write(
        &drv_c,
        "void *voxid_hal_plugin_factory(void *a, void *b) { (void)a; (void)b; return 0; }\n",
    )
    .unwrap();
    for bin in ["voxid", "voxid-gui"] {
        let status = Command::new("cc")
            .args([
                main_c.to_str().unwrap(),
                "-o",
                work_repo.join("target/release").join(bin).to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "failed to compile stub {bin}");
    }
    let status = Command::new("cc")
        .args([
            "-dynamiclib",
            drv_c.to_str().unwrap(),
            "-o",
            work_repo
                .join("target/release/libvoxid_hal_driver.dylib")
                .to_str()
                .unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile stub driver dylib");

    // 1. Build Voxid.app with default icon, bundled uninstaller & entitlements.
    let entitlements = tmp.join("voxid.entitlements");
    fs::write(
        &entitlements,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>com.apple.security.device.audio-input</key>
    <true/>
</dict>
</plist>
"#,
    )
    .unwrap();
    let app_build = Command::new(work_repo.join("scripts/macos/build-app-bundle.sh"))
        .args(["--profile", "release", "--skip-build", "--entitlements"])
        .arg(&entitlements)
        .env_remove("VOXID_CODESIGN_IDENTITY")
        .env_remove("VOXID_MACOS_ENTITLEMENTS")
        .output()
        .unwrap();
    assert!(
        app_build.status.success(),
        "build-app-bundle.sh failed: {}",
        String::from_utf8_lossy(&app_build.stderr)
    );
    let app = work_repo.join("target/release/Voxid.app");
    assert!(app.join("Contents/Resources/Voxid.icns").is_file());
    assert!(app.join("Contents/Resources/uninstall-voxid.sh").is_file());
    let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    assert!(plist.contains("<key>CFBundleIconFile</key>"));
    assert!(plist.contains("<string>Voxid.icns</string>"));
    let cs = Command::new("codesign")
        .args(["--verify", "--deep", "--strict", app.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        cs.status.success(),
        "codesign failed on Voxid.app: {}",
        String::from_utf8_lossy(&cs.stderr)
    );
    // Signing the bundle re-signs its main executable, which must keep the entitlements (ADR 0189).
    for bin in ["voxid", "voxid-gui"] {
        let shown = Command::new("codesign")
            .args(["-d", "--entitlements", "-"])
            .arg(app.join("Contents/MacOS").join(bin))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&shown.stdout);
        assert!(
            shown.status.success() && text.contains("com.apple.security.device.audio-input"),
            "{bin} lost its entitlements: stdout={text} stderr={}",
            String::from_utf8_lossy(&shown.stderr)
        );
    }

    // 2. Build .pkg and verify Voxid.icns present, ._* == 0, and expanded codesign valid.
    let pkg_out = tmp.join("pkg");
    let pkg_build = Command::new(work_repo.join("scripts/macos/build-macos-pkg.sh"))
        .args([
            "--app",
            app.to_str().unwrap(),
            "--out-dir",
            pkg_out.to_str().unwrap(),
            "--arch",
            "arm64",
        ])
        .output()
        .unwrap();
    assert!(
        pkg_build.status.success(),
        "build-macos-pkg.sh failed: stdout={} stderr={}",
        String::from_utf8_lossy(&pkg_build.stdout),
        String::from_utf8_lossy(&pkg_build.stderr)
    );
    let pkg_file = pkg_out.join("Voxid-macos-arm64.pkg");
    let payload_files = Command::new("pkgutil")
        .args(["--payload-files", pkg_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(payload_files.status.success());
    let pf_text = String::from_utf8_lossy(&payload_files.stdout);
    assert!(
        pf_text.contains("Applications/Voxid.app/Contents/Resources/Voxid.icns"),
        "pkg payload missing Voxid.icns"
    );
    assert!(
        !pf_text
            .lines()
            .any(|l| l.contains("/._") || l.starts_with("._")),
        "pkg payload contains AppleDouble entries:\n{pf_text}"
    );
    let expanded = tmp.join("expanded");
    let exp_status = Command::new("pkgutil")
        .args([
            "--expand-full",
            pkg_file.to_str().unwrap(),
            expanded.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(exp_status.success());
    let exp_app = expanded.join("VoxidApp.pkg/Payload/Applications/Voxid.app");
    let exp_cs = Command::new("codesign")
        .args(["--verify", "--deep", "--strict", exp_app.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        exp_cs.status.success(),
        "codesign failed on expanded Voxid.app: {}",
        String::from_utf8_lossy(&exp_cs.stderr)
    );

    // 3. Build .dmg and verify no hdiutil deprecation warning when diskutil supports image create from.
    let has_diskutil_image = Command::new("diskutil")
        .args(["help", "image", "create", "from"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let dmg_out = tmp.join("dmg");
    let dmg_build = Command::new(work_repo.join("scripts/macos/build-macos-dmg.sh"))
        .args([
            "--app",
            app.to_str().unwrap(),
            "--out-dir",
            dmg_out.to_str().unwrap(),
            "--arch",
            "arm64",
        ])
        .output()
        .unwrap();
    assert!(
        dmg_build.status.success(),
        "build-macos-dmg.sh failed: stdout={} stderr={}",
        String::from_utf8_lossy(&dmg_build.stdout),
        String::from_utf8_lossy(&dmg_build.stderr)
    );
    let dmg_combined = format!(
        "{}{}",
        String::from_utf8_lossy(&dmg_build.stdout),
        String::from_utf8_lossy(&dmg_build.stderr)
    );
    if has_diskutil_image {
        assert!(
            !dmg_combined.contains("hdiutil: WARNING:"),
            "unexpected hdiutil deprecation warning:\n{dmg_combined}"
        );
    }
    let dmg_file = dmg_out.join("Voxid-macos-arm64.dmg");
    let verify = Command::new("hdiutil")
        .args(["verify", dmg_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        verify.status.success(),
        "hdiutil verify failed: {}",
        String::from_utf8_lossy(&verify.stderr)
    );

    // Mount and check Voxid.app, Applications symlink, and ._* == 0.
    let mount_dir = tmp.join("mnt");
    fs::create_dir_all(&mount_dir).unwrap();
    let mounted = if has_diskutil_image {
        Command::new("diskutil")
            .args([
                "image",
                "attach",
                "--readOnly",
                "--mountPoint",
                mount_dir.to_str().unwrap(),
                dmg_file.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success()
    } else {
        Command::new("hdiutil")
            .args([
                "attach",
                "-readonly",
                "-nobrowse",
                "-mountpoint",
                mount_dir.to_str().unwrap(),
                dmg_file.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success()
    };
    assert!(mounted, "failed to attach DMG");
    let has_app = mount_dir.join("Voxid.app").is_dir();
    let has_apps_link = fs::read_link(mount_dir.join("Applications"))
        .map(|p| p == Path::new("/Applications"))
        .unwrap_or(false);
    let find_ad = Command::new("find")
        .args([mount_dir.to_str().unwrap(), "-name", "._*"])
        .output()
        .unwrap();
    let ad_out = String::from_utf8_lossy(&find_ad.stdout).trim().to_string();
    let _ = if has_diskutil_image {
        Command::new("diskutil")
            .args(["eject", mount_dir.to_str().unwrap()])
            .status()
    } else {
        Command::new("hdiutil")
            .args(["detach", mount_dir.to_str().unwrap()])
            .status()
    };
    assert!(has_app, "mounted DMG missing Voxid.app");
    assert!(
        has_apps_link,
        "mounted DMG missing Applications -> /Applications symlink"
    );
    assert!(
        ad_out.is_empty(),
        "mounted DMG contains AppleDouble files:\n{ad_out}"
    );

    let _ = fs::remove_dir_all(&tmp);
}
