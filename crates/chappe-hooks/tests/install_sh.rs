//! `install.sh` against a local release: the install and the link into a directory
//! on the default PATH.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("install-sh-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A release archive of this host's platform with a fake `chappe` binary.
fn local_release(root: &Path) -> Option<PathBuf> {
    let os = match output("uname", &["-s"]).trim() {
        "Linux" => "linux",
        "Darwin" => "macos",
        other => {
            eprintln!("unsupported OS {other}: skipped");
            return None;
        }
    };
    let arch = match output("uname", &["-m"]).trim() {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        other => {
            eprintln!("unsupported architecture {other}: skipped");
            return None;
        }
    };
    let asset = format!("chappe-{os}-{arch}");
    let release = root.join("release");
    let build = root.join("build");
    let dist = build.join(&asset);
    std::fs::create_dir_all(&release).unwrap();
    std::fs::create_dir_all(&dist).unwrap();
    let binary = dist.join("chappe");
    std::fs::write(&binary, "#!/bin/sh\necho chappe\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::copy(&binary, dist.join("chappe-host")).unwrap();
    let archive = format!("{asset}.tar.gz");
    let status = Command::new("tar")
        .current_dir(&build)
        .args(["-czf", release.join(&archive).to_str().unwrap(), &asset])
        .status()
        .ok()?;
    assert!(status.success(), "tar failed");
    let checksum = if Command::new("sha256sum").arg("--version").output().is_ok() {
        output("sha256sum", &[release.join(&archive).to_str().unwrap()])
    } else if Command::new("shasum").arg("--version").output().is_ok() {
        output(
            "shasum",
            &["-a", "256", release.join(&archive).to_str().unwrap()],
        )
    } else {
        eprintln!("no sha256sum or shasum: skipped");
        return None;
    };
    let hash = checksum.split_whitespace().next().unwrap();
    std::fs::write(release.join("SHA256SUMS"), format!("{hash}  {archive}\n")).unwrap();
    Some(release)
}

fn install(root: &Path, release: &Path, link: &Path) -> std::process::Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    let base = format!("file://{}", release.display());
    Command::new("sh")
        .arg(script)
        .env("CHAPPE_DOWNLOAD_BASE", base)
        .env("CHAPPE_COMPONENTS", "chappe")
        .env("CHAPPE_INSTALL_DIR", root.join("bin"))
        .env("CHAPPE_LINK_DIR", link)
        .env("HOME", root.join("home"))
        .output()
        .unwrap()
}

#[test]
fn the_installer_links_chappe_into_a_directory_on_the_default_path() {
    let root = temp_dir("link");
    let Some(release) = local_release(&root) else {
        return;
    };
    let link = root.join("link");
    std::fs::create_dir_all(&link).unwrap();
    let out = install(&root, &release, &link);
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    let installed = root.join("bin/chappe");
    assert!(installed.is_file(), "{text}");
    assert_eq!(std::fs::read_link(link.join("chappe")).unwrap(), installed);
    assert!(text.contains("Linked"), "{text}");

    // When the link directory cannot be written, the install still succeeds and says so.
    let blocked = root.join("not-a-dir");
    std::fs::write(&blocked, "file").unwrap();
    let out = install(&root, &release, &blocked);
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(text.contains("could not link"), "{text}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_mac_without_a_build_of_this_version_keeps_the_installed_one() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_dir("mac-not-built");
    let Some(release) = local_release(&root) else {
        return;
    };
    // The release has its checksums, but no macOS files yet.
    std::fs::write(
        release.join("SHA256SUMS"),
        "00  chappe-linux-x86_64.tar.gz\n",
    )
    .unwrap();
    let fake = root.join("fake");
    std::fs::create_dir_all(&fake).unwrap();
    let uname = fake.join("uname");
    std::fs::write(
        &uname,
        "#!/bin/sh\n[ \"$1\" = -s ] && echo Darwin || echo arm64\n",
    )
    .unwrap();
    std::fs::set_permissions(&uname, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("chappe"), "old").unwrap();

    let path = format!("{}:{}", fake.display(), std::env::var("PATH").unwrap());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    let out = Command::new("sh")
        .arg(script)
        .env("PATH", path)
        .env(
            "CHAPPE_DOWNLOAD_BASE",
            format!("file://{}", release.display()),
        )
        .env("CHAPPE_INSTALL_DIR", &bin)
        .env("HOME", root.join("home"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("not built yet for this version"), "{text}");
    assert_eq!(std::fs::read_to_string(bin.join("chappe")).unwrap(), "old");
    std::fs::remove_dir_all(root).unwrap();
}

fn text_of(out: &std::process::Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[cfg(target_os = "linux")]
#[test]
fn the_installer_replaces_a_running_binary() {
    let root = temp_dir("busy");
    let Some(release) = local_release(&root) else {
        return;
    };
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy("/bin/sleep", bin.join("chappe")).unwrap();
    let mut running = Command::new(bin.join("chappe")).arg("60").spawn().unwrap();
    let out = install(&root, &release, &root.join("no-link"));
    running.kill().unwrap();
    running.wait().unwrap();
    assert!(out.status.success(), "{}", text_of(&out));
    assert_eq!(
        std::fs::read_to_string(bin.join("chappe")).unwrap(),
        "#!/bin/sh\necho chappe\n"
    );
    // Nothing is left next to the installed binary.
    assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_upgrade_of_the_host_daemon_says_to_restart_it() {
    let root = temp_dir("upgrade");
    let Some(release) = local_release(&root) else {
        return;
    };
    let run = || {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
        let out = Command::new("sh")
            .arg(script)
            .env(
                "CHAPPE_DOWNLOAD_BASE",
                format!("file://{}", release.display()),
            )
            .env("CHAPPE_COMPONENTS", "chappe-host")
            .env("CHAPPE_INSTALL_DIR", root.join("bin"))
            .env("HOME", root.join("home"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text_of(&out));
        text_of(&out)
    };
    let fresh = run();
    assert!(!fresh.contains("restart"), "{fresh}");
    let upgrade = run();
    assert!(upgrade.contains("restart chappe-host"), "{upgrade}");
    std::fs::remove_dir_all(root).unwrap();
}
