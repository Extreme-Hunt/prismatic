use super::*;

/// latest.json as the release job writes it (same shape as the sample the
/// 1.0.0 updater was checked against).
const SAMPLE: &str = r#"{
  "version": "2.0.0",
  "notes": "Prismatic 2.0.0",
  "pub_date": "2026-12-22T12:00:00Z",
  "platforms": {
    "windows-x86_64": { "signature": "S-setup", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic_2.0.0_x64-setup.exe" },
    "windows-x86_64-nsis": { "signature": "S-setup", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic_2.0.0_x64-setup.exe" },
    "windows-x86_64-msi": { "signature": "S-msi", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic_2.0.0_x64_en-US.msi" },
    "windows-x86_64-portable": { "signature": "S-portable", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic_v2.0.0_standalone.exe" },
    "linux-x86_64": { "signature": "S-appimage", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic_2.0.0_amd64.AppImage" },
    "linux-x86_64-appimage": { "signature": "S-appimage", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic_2.0.0_amd64.AppImage" },
    "linux-x86_64-deb": { "signature": "S-deb", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic_2.0.0_amd64.deb" },
    "linux-x86_64-rpm": { "signature": "S-rpm", "url": "https://github.com/Extreme-Hunt/prismatic/releases/download/v2.0.0/Prismatic-2.0.0-1.x86_64.rpm" }
  }
}"#;

fn v(s: &str) -> semver::Version {
    semver::Version::parse(s).unwrap()
}

fn pick(kind: InstallKind) -> UpdateInfo {
    select_update(SAMPLE, &v("1.0.0"), kind).unwrap().unwrap()
}

#[test]
fn markers_map_to_install_kinds() {
    use InstallKind::*;
    let cases = [
        ("windows", "NSS", Some(Nsis)),
        ("windows", "MSI", Some(Msi)),
        ("windows", "UNK", Some(Portable)),
        ("linux", "APP", Some(AppImage)),
        ("linux", "DEB", Some(Deb)),
        ("linux", "RPM", Some(Rpm)),
        ("linux", "UNK", None),
        ("macos", "UNK", None),
    ];
    for (os, marker, kind) in cases {
        assert_eq!(InstallKind::from_marker(marker, os), kind, "{os} {marker}");
    }
}

#[test]
fn each_install_kind_gets_its_own_file() {
    let file = |kind| pick(kind).url.rsplit('/').next().unwrap().to_string();
    assert_eq!(file(InstallKind::Nsis), "Prismatic_2.0.0_x64-setup.exe");
    assert_eq!(file(InstallKind::Msi), "Prismatic_2.0.0_x64_en-US.msi");
    assert_eq!(
        file(InstallKind::Portable),
        "Prismatic_v2.0.0_standalone.exe"
    );
    assert_eq!(
        file(InstallKind::AppImage),
        "Prismatic_2.0.0_amd64.AppImage"
    );
    assert_eq!(file(InstallKind::Deb), "Prismatic_2.0.0_amd64.deb");
    assert_eq!(file(InstallKind::Rpm), "Prismatic-2.0.0-1.x86_64.rpm");
    assert_eq!(pick(InstallKind::Msi).signature, "S-msi");
    let info = pick(InstallKind::Deb);
    assert_eq!(info.version, v("2.0.0"));
    assert_eq!(info.notes, "Prismatic 2.0.0");
    assert_eq!(info.pub_date.as_deref(), Some("2026-12-22T12:00:00Z"));
}

#[test]
fn falls_back_to_the_generic_key_like_the_plugin() {
    // A manifest with only the generic keys (what tauri-action used to write).
    let only_generic = r#"{"version":"2.1.0","platforms":{
        "windows-x86_64":{"url":"https://h/setup.exe","signature":"a"},
        "linux-x86_64":{"url":"https://h/x.AppImage","signature":"b"}}}"#;
    let one = |kind| select_update(only_generic, &v("2.0.0"), kind);
    assert_eq!(
        one(InstallKind::Nsis).unwrap().unwrap().url,
        "https://h/setup.exe"
    );
    assert_eq!(
        one(InstallKind::Msi).unwrap().unwrap().url,
        "https://h/setup.exe"
    );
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

#[test]
fn only_newer_versions_are_offered() {
    let at = |current: &str| select_update(SAMPLE, &v(current), InstallKind::Nsis).unwrap();
    assert!(at("1.0.0").is_some());
    assert!(
        at("2.0.0-dev").is_some(),
        "a pre-release is older than its release"
    );
    assert!(at("2.0.0").is_none());
    assert!(at("2.0.1").is_none());
    assert!(at("10.0.0").is_none());
    let v_prefixed = SAMPLE.replace("\"version\": \"2.0.0\"", "\"version\": \"v2.0.0\"");
    assert!(select_update(&v_prefixed, &v("1.9.9"), InstallKind::Nsis)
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
        r#"{"version":"2.0.0","platforms":{"windows-x86_64-nsis":{"url":"http://h/x.exe","signature":"s"}}}"#,
    ] {
        assert!(
            select_update(bad, &current, InstallKind::Nsis).is_err(),
            "{bad}"
        );
    }
    // `name` is accepted for the version, as in the plugin.
    let named = r#"{"name":"3.0.0","platforms":{"linux-x86_64-deb":{"url":"https://h/x.deb","signature":"s"}}}"#;
    assert!(select_update(named, &current, InstallKind::Deb)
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

fn sign(sk: &minisign::SecretKey, data: &[u8]) -> String {
    let sig = minisign::sign(
        None,
        sk,
        data,
        Some("timestamp:1766400000\tfile:Prismatic_2.0.0_amd64.deb"),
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
        signature: sign(&sk, &data),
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
    let signature = sign(&sk, &data);

    let mut tampered = data.clone();
    tampered[0] ^= 0x20;
    let info = UpdateInfo {
        signature: signature.clone(),
        ..pick(InstallKind::Nsis)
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
    // No temp file left behind.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(windows)]
#[test]
fn windows_installer_arguments_match_the_plugin() {
    let path = Path::new(r"C:\Temp\Prismatic-2.0.0-installer.msi");
    let (file, params) = platform::installer_command(path, FileType::Msi);
    assert!(file.to_ascii_lowercase().ends_with("msiexec.exe"));
    assert_eq!(
        params,
        r#"/i "C:\Temp\Prismatic-2.0.0-installer.msi" /passive /promptrestart AUTOLAUNCHAPP=True LAUNCHAPPARGS="""#
    );
    let exe = Path::new(r"C:\Temp\Prismatic-2.0.0-installer.exe");
    let (file, params) = platform::installer_command(exe, FileType::Exe);
    assert_eq!(file, exe.display().to_string());
    assert_eq!(params, "/P /R /UPDATE /ARGS");
}
