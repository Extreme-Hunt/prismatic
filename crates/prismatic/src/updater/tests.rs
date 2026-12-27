use super::*;

/// latest.json as the release job writes it (same shape as the sample the
/// 1.0.0 updater was checked against).
const X86_64_SAMPLE: &str = r#"{
  "version": "2.0.0",
  "notes": "Prismatic 2.0.0",
  "pub_date": "2026-12-22T12:00:00Z",
  "platforms": {
    "windows-x86_64-msi": { "signature": "S-msi", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/prismatic-2.0.0-windows-x64.msi" },
    "windows-x86_64-portable": { "signature": "S-portable", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/prismatic-2.0.0-windows-x64-standalone.exe" },
    "linux-x86_64": { "signature": "S-appimage", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/prismatic-2.0.0-linux-x86_64.AppImage" },
    "linux-x86_64-appimage": { "signature": "S-appimage", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/prismatic-2.0.0-linux-x86_64.AppImage" },
    "linux-x86_64-deb": { "signature": "S-deb", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/prismatic-2.0.0-linux-x86_64.deb" },
    "linux-x86_64-rpm": { "signature": "S-rpm", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/prismatic-2.0.0-linux-x86_64.rpm" }
  }
}"#;

/// The sample with this build's architecture in its keys and Linux files.
fn sample() -> String {
    X86_64_SAMPLE.replace("x86_64", ARCH)
}

fn v(s: &str) -> semver::Version {
    semver::Version::parse(s).unwrap()
}

const MSI: InstallKind = InstallKind::Msi { per_machine: false };

fn pick(kind: InstallKind) -> UpdateInfo {
    select_update(&sample(), &v("1.0.0"), kind)
        .unwrap()
        .unwrap()
}

#[test]
fn each_install_kind_gets_its_own_file() {
    let file = |kind| pick(kind).url.rsplit('/').next().unwrap().to_string();
    assert_eq!(file(MSI), "prismatic-2.0.0-windows-x64.msi");
    assert_eq!(
        file(InstallKind::Portable),
        "prismatic-2.0.0-windows-x64-standalone.exe"
    );
    assert_eq!(
        file(InstallKind::AppImage),
        format!("prismatic-2.0.0-linux-{ARCH}.AppImage")
    );
    assert_eq!(
        file(InstallKind::Deb),
        format!("prismatic-2.0.0-linux-{ARCH}.deb")
    );
    assert_eq!(
        file(InstallKind::Rpm),
        format!("prismatic-2.0.0-linux-{ARCH}.rpm")
    );
    assert_eq!(pick(MSI).signature, "S-msi");
    let info = pick(InstallKind::Deb);
    assert_eq!(info.version, v("2.0.0"));
    assert_eq!(info.notes, "Prismatic 2.0.0");
    assert_eq!(info.pub_date.as_deref(), Some("2026-12-22T12:00:00Z"));
}

#[test]
fn only_the_appimage_falls_back_to_the_generic_key() {
    // A manifest with only the generic keys (what 1.0.0's release had).
    let only_generic = r#"{"version":"2.1.0","platforms":{
        "windows-x86_64":{"url":"https://h/setup.exe","signature":"a"},
        "linux-x86_64":{"url":"https://h/x.AppImage","signature":"b"}}}"#
        .replace("x86_64", ARCH);
    let one = |kind| select_update(&only_generic, &v("2.0.0"), kind);
    // Never a setup program for a copy that the MSI installed.
    assert!(matches!(one(MSI), Err(UpdateError::NoDownload { .. })));
    assert_eq!(
        one(InstallKind::AppImage).unwrap().unwrap().url,
        "https://h/x.AppImage"
    );
    // Not an AppImage for dpkg/rpm, and not an installer for the portable exe.
    assert!(matches!(
        one(InstallKind::Deb),
        Err(UpdateError::NoDownload { .. })
    ));
    assert!(matches!(
        one(InstallKind::Rpm),
        Err(UpdateError::NoDownload { .. })
    ));
    assert!(matches!(
        one(InstallKind::Portable),
        Err(UpdateError::NoDownload { .. })
    ));
}

/// 1.0.0 looks these up, so they must not change.
#[cfg(target_arch = "x86_64")]
#[test]
fn the_x86_64_keys_are_those_of_1_0_0() {
    assert_eq!(MSI.manifest_keys(), ["windows-x86_64-msi"]);
    assert_eq!(
        InstallKind::AppImage.manifest_keys(),
        ["linux-x86_64-appimage", "linux-x86_64"]
    );
}

#[test]
fn copies_that_cannot_update_themselves_get_the_release_page() {
    for kind in [
        InstallKind::Tarball,
        InstallKind::Flatpak,
        InstallKind::MacApp,
    ] {
        assert!(!kind.updates_itself());
        // Whatever files the release has.
        let info = select_update(r#"{"version":"2.1.0"}"#, &v("2.0.0"), kind);
        assert_eq!(info.unwrap().unwrap().url, RELEASE_PAGE);
        assert_eq!(select_update(&sample(), &v("2.0.0"), kind).unwrap(), None);
        let update = VerifiedUpdate {
            info: pick(kind),
            bytes: b"MZ".to_vec(),
        };
        assert!(matches!(install(update), Err(UpdateError::Unsupported(_))));
    }
}

#[test]
fn only_newer_versions_are_offered() {
    let at = |current: &str| select_update(&sample(), &v(current), MSI).unwrap();
    assert!(at("1.0.0").is_some());
    assert!(
        at("2.0.0-dev").is_some(),
        "a pre-release is older than its release"
    );
    assert!(at("2.0.0").is_none());
    assert!(at("2.0.1").is_none());
    assert!(at("10.0.0").is_none());
    let v_prefixed = sample().replace("\"version\": \"2.0.0\"", "\"version\": \"v2.0.0\"");
    assert!(select_update(&v_prefixed, &v("1.9.9"), MSI)
        .unwrap()
        .is_some());
}

#[test]
fn bad_manifests_are_errors() {
    let current = v("1.0.0");
    for bad in [
        "not json",
        r#"{"platforms":{}}"#,
        r#"{"version":"two","platforms":{}}"#,
        r#"{"version":"2.0.0","platforms":{"windows-x86_64-msi":{"url":"http://h/x.msi","signature":"s"}}}"#,
    ] {
        assert!(
            select_update(&bad.replace("x86_64", ARCH), &current, MSI).is_err(),
            "{bad}"
        );
    }
    // `name` is accepted for the version, as in the plugin.
    let named = r#"{"name":"3.0.0","platforms":{"linux-x86_64-deb":{"url":"https://h/x.deb","signature":"s"}}}"#
        .replace("x86_64", ARCH);
    assert!(select_update(&named, &current, InstallKind::Deb)
        .unwrap()
        .is_some());
}

// ---- signatures, with throwaway keys signed the `tauri signer` way ----

fn keypair() -> (String, minisign::SecretKey) {
    let minisign::KeyPair { pk, sk } =
        minisign::KeyPair::generate_encrypted_keypair(Some(String::new())).unwrap();
    // Through the stored form, as `tauri signer sign` loads the key: the
    // in-memory key from generation is still encrypted.
    let sk = sk
        .to_box(None)
        .unwrap()
        .into_secret_key(Some(String::new()))
        .unwrap();
    (B64.encode(pk.to_box().unwrap().to_string()), sk)
}

/// As .github/scripts/sign.sh signs `file`.
fn sign(sk: &minisign::SecretKey, data: &[u8], file: &str) -> String {
    let sig = minisign::sign(
        None,
        sk,
        data,
        Some(&format!("timestamp:1766400000\tfile:{file}")),
        Some("signature from tauri secret key"),
    )
    .unwrap();
    B64.encode(sig.to_string())
}

#[test]
fn a_correctly_signed_download_verifies() {
    let (pk, sk) = keypair();
    let data = b"!<arch>\ndebian-binary   package".to_vec();
    let info = UpdateInfo {
        signature: sign(&sk, &data, &format!("prismatic-2.0.0-linux-{ARCH}.deb")),
        ..pick(InstallKind::Deb)
    };
    let verified = verify_download(info, data, &pk).unwrap();
    assert_eq!(verified.info().version, v("2.0.0"));
}

#[test]
fn tampered_or_foreign_signatures_are_rejected() {
    let (pk, sk) = keypair();
    let (other_pk, _) = keypair();
    let data = b"installer".to_vec();
    let name = MSI.file_name(&v("2.0.0")).unwrap();
    let signature = sign(&sk, &data, &name);

    let mut tampered = data.clone();
    tampered[0] ^= 0x20;
    let info = UpdateInfo {
        signature: signature.clone(),
        ..pick(MSI)
    };
    assert!(matches!(
        verify_download(info.clone(), tampered, &pk),
        Err(UpdateError::Signature(_))
    ));
    assert!(verify_download(info.clone(), data.clone(), &other_pk).is_err());
    let garbage = UpdateInfo {
        signature: "not base64!".into(),
        ..info
    };
    assert!(verify_download(garbage, data, &pk).is_err());
}

/// latest.json isn't signed: whoever changes it must not be able to pass off
/// another signed file as the update.
#[test]
fn a_file_signed_as_another_one_is_rejected() {
    let (pk, sk) = keypair();
    let data = b"package".to_vec();
    let check = |file: &str| {
        let info = UpdateInfo {
            version: v("2.1.0-rc.1"),
            signature: sign(&sk, &data, file),
            ..pick(InstallKind::Deb)
        };
        verify_download(info, data.clone(), &pk)
    };
    check(&format!("prismatic-2.1.0-rc.1-linux-{ARCH}.deb")).unwrap();
    for other in [
        format!("prismatic-2.0.0-linux-{ARCH}.deb"),
        format!("prismatic-2.1.0-linux-{ARCH}.deb"),
        format!("prismatic-2.1.0-rc.1-linux-{ARCH}.rpm"),
        "prismatic-2.1.0-rc.1-linux-riscv64.deb".into(),
        String::new(),
    ] {
        let error = check(&other).unwrap_err();
        assert!(matches!(error, UpdateError::Signature(_)), "{other}");
    }
}

/// The names that the release's files get (the sample) are the ones expected.
#[test]
fn expected_file_names_are_those_of_the_release() {
    let windows_arch = match ARCH {
        "x86_64" => "x64",
        "i686" => "x86",
        _ => "arm64",
    };
    for kind in [
        MSI,
        InstallKind::Portable,
        InstallKind::AppImage,
        InstallKind::Deb,
        InstallKind::Rpm,
    ] {
        let url = pick(kind)
            .url
            .replace("windows-x64", &format!("windows-{windows_arch}"));
        assert_eq!(
            kind.file_name(&v("2.0.0")).as_deref(),
            url.rsplit('/').next()
        );
    }
    assert_eq!(InstallKind::MacApp.file_name(&v("2.0.0")), None);
}

#[test]
fn a_download_that_stands_still_fails() {
    use std::io::Write;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file", server.local_addr().unwrap());
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        stream.read_exact(&mut [0; 16]).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc")
            .unwrap();
        stopped.recv().ok();
    });
    assert!(agent(None).config().timeout_per_read().is_some());
    let impatient: ureq::Agent = ureq::Agent::config_builder()
        .timeout_per_read(Some(Duration::from_millis(200)))
        .build()
        .into();
    let result = download(&impatient, &url, |_, _| {});
    assert!(matches!(result, Err(UpdateError::Network(_))));
    drop(stop);
    serving.join().unwrap();
}

#[test]
fn the_embedded_key_is_the_1_0_0_key() {
    let text = decode_text(PUBLIC_KEY).unwrap();
    assert!(text.starts_with("untrusted comment: minisign public key: 7E925295FA6C13FA"));
    minisign_verify::PublicKey::decode(&text).unwrap();
}

#[test]
fn file_types_by_magic() {
    assert_eq!(file_type(b"MZ\x90\x00"), FileType::Exe);
    assert_eq!(
        file_type(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0]),
        FileType::Msi
    );
    assert_eq!(
        file_type(b"\x7fELF\x02\x01\x01\x00AI\x02\x00"),
        FileType::AppImage
    );
    assert_eq!(
        file_type(b"\x7fELF\x02\x01\x01\x00\x00\x00\x00"),
        FileType::Unknown
    );
    assert_eq!(file_type(b"!<arch>\ndebian-binary   "), FileType::Deb);
    assert_eq!(file_type(&[0xED, 0xAB, 0xEE, 0xDB, 3, 0]), FileType::Rpm);
}

#[test]
fn install_refuses_the_wrong_kind_of_file() {
    let update = VerifiedUpdate {
        info: pick(InstallKind::Deb),
        bytes: b"MZ...".to_vec(),
    };
    assert!(matches!(install(update), Err(UpdateError::Install(_))));
    let update = VerifiedUpdate {
        info: pick(InstallKind::Portable),
        bytes: b"\xD0\xCF".to_vec(),
    };
    assert!(matches!(install(update), Err(UpdateError::Install(_))));
}

#[test]
fn replace_file_swaps_contents_and_keeps_permissions() {
    let dir = std::env::temp_dir().join(format!("prismatic-replace-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("Prismatic.AppImage");
    std::fs::write(&target, b"old").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    replace_file(&target, b"new contents").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"new contents");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }
    // No temp file left behind. On Windows the old file waits for the next
    // start, as a running exe can't be deleted.
    #[cfg(windows)]
    {
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        assert!(remove_old_exes(&target));
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_failed_swap_keeps_the_old_file() {
    let dir = std::env::temp_dir().join(format!("prismatic-swap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("prismatic.exe");
    std::fs::write(&target, b"old").unwrap();
    assert!(swap_in(&dir.join("missing"), &target).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(windows)]
#[test]
fn clean_up_removes_only_what_updates_left() {
    let dir = std::env::temp_dir().join(format!("prismatic-clean-{}", std::process::id()));
    let installer = dir.join("Prismatic-2.1.0-updater-7-0");
    let other = dir.join("Prismatic-notes");
    for folder in [&installer, &other] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("file"), b"x").unwrap();
    }
    remove_installers(&dir, Duration::from_secs(3600));
    assert!(installer.exists(), "an installer may still read it");
    remove_installers(&dir, Duration::ZERO);
    assert!(!installer.exists());
    assert!(other.exists());

    let exe = dir.join("prismatic.exe");
    let keep = [
        ".prismatic.exe.old-mine",
        ".other.exe.old-12",
        "prismatic.exe",
    ];
    for name in keep.iter().chain(&[".prismatic.exe.old-12"]) {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    assert!(remove_old_exes(&exe));
    assert!(!dir.join(".prismatic.exe.old-12").exists());
    assert!(keep.iter().all(|name| dir.join(name).exists()));
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(windows)]
#[test]
fn updates_name_the_scope_of_the_installed_copy() {
    let path = Path::new(r"C:\Temp\Prismatic-2.0.0-installer.msi");
    let (file, params) = platform::msiexec_command(path, false);
    assert!(file.to_ascii_lowercase().ends_with("msiexec.exe"));
    assert_eq!(
        params,
        r#"/i "C:\Temp\Prismatic-2.0.0-installer.msi" /passive /promptrestart ALLUSERS=2 MSIINSTALLPERUSER=1 AUTOLAUNCHAPP=1"#
    );
    let (_, params) = platform::msiexec_command(path, true);
    assert_eq!(
        params,
        r#"/i "C:\Temp\Prismatic-2.0.0-installer.msi" /passive /promptrestart ALLUSERS=1 AUTOLAUNCHAPP=1"#
    );
}
