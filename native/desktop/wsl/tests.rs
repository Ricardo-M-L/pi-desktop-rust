use super::*;
use serde_json::json;

#[test]
fn host_and_guest_preserve_paths_and_reject_other_shares() {
    let distro = "Ubuntu-24.04";
    for (host, linux) in [
        (r"C:\Users\José Smith\repo", "/mnt/c/Users/José Smith/repo"),
        (r"\\?\D:\p", "/mnt/d/p"),
        (r"D:\", "/mnt/d"),
        (r"\\wsl$\Ubuntu-24.04\home\u", "/home/u"),
        (r"\\?\UNC\wsl.localhost\Ubuntu-24.04\src", "/src"),
    ] {
        assert_eq!(path::guest(distro, host).unwrap(), linux);
        assert_eq!(
            path::guest(distro, &path::host(distro, linux)).unwrap(),
            linux
        );
    }
    for foreign in [r"\\wsl$\Debian\home", r"\\server\share", "relative"] {
        assert!(path::guest(distro, foreign).is_err());
    }
    for invalid in ["", "-d", "../Debian", "Debian\n", ".", ".."] {
        assert!(!path::valid_distro(invalid));
    }
    assert!(path::valid_distro(distro));
}

#[test]
fn list_decodes_windows_utf16_and_utf8() {
    let s = "Debian\r\nUbuntu-24.04";
    for le in [true, false] {
        let bytes = s
            .encode_utf16()
            .flat_map(|w| if le { w.to_le_bytes() } else { w.to_be_bytes() })
            .collect::<Vec<_>>();
        assert_eq!(detect::decode(&bytes), s);
        let bom = if le { [0xff, 0xfe] } else { [0xfe, 0xff] };
        assert_eq!(
            detect::decode(&[bom.as_slice(), bytes.as_slice()].concat()),
            s
        );
    }
    assert_eq!(detect::decode(s.as_bytes()), s);
}
#[test]
fn maps_only_structured_paths_in_context_and_session_requests() {
    let r = Runtime {
        mode: "wsl".into(),
        distro: Some("Debian".into()),
        ..Default::default()
    };
    let mut outgoing = json!({"type":"switch_session","sessionPath":r"C:\repo\session.jsonl","message":r"C:\repo\message"});
    r.outgoing(&mut outgoing).unwrap();
    assert_eq!(outgoing["sessionPath"], "/mnt/c/repo/session.jsonl");
    assert_eq!(outgoing["message"], r"C:\repo\message");
    let mut reply = json!({"type":"response","data":{"cwd":"/mnt/c/repo","sessionFile":"/home/pi/chat.jsonl","systemPrompt":"/mnt/c/unchanged", "systemSource":null, "agentFiles":["/mnt/c/repo/AGENTS.md"], "appendSources":["/home/pi/APPEND.md"]}});
    r.incoming(&mut reply);
    assert_eq!(reply["data"]["cwd"], host_path("Debian", "/mnt/c/repo"));
    assert_eq!(
        reply["data"]["sessionFile"],
        host_path("Debian", "/home/pi/chat.jsonl")
    );
    assert_eq!(
        reply["data"]["agentFiles"][0],
        host_path("Debian", "/mnt/c/repo/AGENTS.md")
    );
    assert_eq!(
        reply["data"]["appendSources"][0],
        host_path("Debian", "/home/pi/APPEND.md")
    );
    let mut extension = json!({"type":"response","command":"desktop_extension_state","data":{
        "extensions":[{"path":"/home/pi/a/index.js","resolvedPath":"/mnt/c/a.js","commands":["/preserve"],"tools":["search"]}],
        "errors":[{"path":"/home/pi/failed.js","error":"/literal message"}]}});
    r.incoming(&mut extension);
    let loaded = &extension["data"]["extensions"][0];
    assert_eq!(loaded["path"], host_path("Debian", "/home/pi/a/index.js"));
    assert_eq!(loaded["resolvedPath"], host_path("Debian", "/mnt/c/a.js"));
    assert_eq!(loaded["commands"][0], "/preserve");
    assert_eq!(extension["data"]["errors"][0]["path"], host_path("Debian", "/home/pi/failed.js"));
    assert_eq!(extension["data"]["errors"][0]["error"], "/literal message");
    assert_eq!(reply["data"]["systemPrompt"], "/mnt/c/unchanged");
    assert!(reply["data"]["systemSource"].is_null());
    let row = json!({"filePath":"/mnt/c/work/SKILL.md","sourceInfo":{"path":"/home/pi/data","source":"auto"},"description":"/mnt/c/plain text"});
    let mut catalog = json!({"type":"response","data":{"skills":{"disabled":[&row],"skills":[&row],"shadowed":[&row]},"prompts":{"prompts":[&row]}}});
    r.incoming(&mut catalog);
    for (kind, name) in [
        ("skills", "skills"),
        ("skills", "disabled"),
        ("skills", "shadowed"),
        ("prompts", "prompts"),
    ] {
        let item = &catalog["data"][kind][name][0];
        assert_eq!(
            item["filePath"],
            host_path("Debian", "/mnt/c/work/SKILL.md")
        );
        assert_eq!(
            item["sourceInfo"]["path"],
            host_path("Debian", "/home/pi/data")
        );
        assert_eq!(item["description"], "/mnt/c/plain text");
    }
    let mut res = json!({"type":"response","data":{"skills":[{"name":"qa","description":"/home/u/text","filePath":"/home/u/SKILL.md","baseDir":"/home/u","sourceInfo":{"path":"/home/u/skill","source":"user"}}],"prompts":[{"content":"/home/u/keep","filePath":"/home/u/prompt.md"}]}});
    r.incoming(&mut res);
    assert_eq!(
        res["data"]["skills"][0]["filePath"],
        host_path("Debian", "/home/u/SKILL.md")
    );
    assert_eq!(res["data"]["skills"][0]["description"], "/home/u/text");
    assert_eq!(res["data"]["prompts"][0]["content"], "/home/u/keep");
    assert_eq!(
        r.attachment_path(Path::new(r"C:\work\file.png"))
            .unwrap()
            .to_str(),
        Some("/mnt/c/work/file.png")
    );
    assert!(
        r.attachment_path(Path::new(r"\\wsl$\Other\home\file"))
            .is_err()
    );
}

#[cfg(unix)]
mod subprocess {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};
    fn executable(path: &Path, s: &str) {
        fs::write(path, s).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[test]
    fn lists_modern_and_legacy_distributions_and_bounds_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let wsl = tmp.path().join("wsl.exe");
        executable(
            &wsl,
            "#!/bin/sh\nprintf '%s' '{\"default\":\"Debian\",\"distributions\":[{\"name\":\"Debian\",\"version\":2},{\"name\":\"Ubuntu\"},{\"name\":\"../bad\"}]}'",
        );
        let rows = detect::list(wsl.as_os_str()).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].default);
        assert_eq!(rows[0].version, Some(2));
        executable(
            &wsl,
            "#!/bin/sh\nif [ \"$2\" = '--quiet' ]; then printf 'Debian\\nUbuntu\\n' ; else exit 1; fi",
        );
        assert_eq!(detect::list(wsl.as_os_str()).unwrap().len(), 2);
        executable(&wsl, "#!/bin/sh\nexec sleep 4");
        let start = std::time::Instant::now();
        assert!(detect::output(wsl.as_os_str(), &[], Duration::from_millis(50)).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    #[test]
    fn shell_keeps_metacharacters_literal_and_installs_verified_asset_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("dollar $(touch WRONG) and spaces '");
        fs::create_dir(&project).unwrap();
        let agent = root.join("guest agent");
        fs::create_dir(&agent).unwrap();
        let worker = root.join("worker $(touch WRONG)");
        executable(
            &worker,
            "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$PI_CODING_AGENT_DIR\" \"$1\"",
        );
        let runtime = Runtime {
            mode: "wsl".into(),
            distro: Some("QA".into()),
            worker_path: worker.to_str().unwrap().into(),
            ..Default::default()
        };
        let args = runtime
            .arguments(&project, &agent, &["$(touch WRONG)".into()])
            .unwrap();
        // macOS provides the same SHA-256 primitive under shasum, while WSL ships sha256sum.
        #[cfg(target_os = "macos")]
        executable(
            &root.join("sha256sum"),
            "#!/bin/sh\nexec /usr/bin/shasum -a 256 \"$@\"",
        );
        let search = std::env::join_paths(std::iter::once(root.clone()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let run = |args: &[String]| {
            Command::new(&args[3])
                .args(&args[4..])
                .current_dir(&root)
                .env("HOME", &root)
                .env("PATH", &search)
                .output()
                .unwrap()
        };
        let output = run(&args);
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "{}\n{}\n$(touch WRONG)\n",
                project.display(),
                agent.display()
            )
        );
        assert!(!project.join("WRONG").exists() && !root.join("WRONG").exists());
        let hash = Command::new("sha256sum")
            .env("PATH", &search)
            .arg(&worker)
            .output()
            .unwrap();
        let hash = String::from_utf8(hash.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        let mut bundled = args;
        bundled[9].clear();
        bundled[10] = worker.to_str().unwrap().into();
        bundled[11] = "a".repeat(64);
        assert!(!run(&bundled).status.success());
        bundled[11] = hash.clone();
        fs::set_permissions(&worker, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(run(&bundled).status.success());
        fs::remove_file(worker).unwrap();
        assert!(run(&bundled).status.success());
        assert!(
            root.join(".cache/pi-desktop/runtime")
                .join(hash)
                .join("pi-runtime")
                .is_file()
        );
    }
}

/// Opt-in acceptance on Windows. The selected distro must already be installed and the
/// supplied Linux worker executable must already be present. All SDK files use a temporary
/// Windows-mounted profile; the test reads no real agent credentials or session history.
#[cfg(windows)]
#[test]
#[ignore = "requires an installed WSL distribution and PI_WSL_TEST_DISTRO / PI_WSL_TEST_WORKER"]
fn installed_windows_distribution_runs_native_worker_rpc() {
    let distro = std::env::var("PI_WSL_TEST_DISTRO").expect("Set PI_WSL_TEST_DISTRO");
    let runtime = Runtime {
        mode: "wsl".into(),
        distro: Some(distro.clone()),
        worker_path: std::env::var("PI_WSL_TEST_WORKER")
            .expect("Set an absolute Linux path in PI_WSL_TEST_WORKER"),
        ..Default::default()
    };
    assert!(
        detect::list(&launcher())
            .unwrap()
            .iter()
            .any(|r| r.name == distro)
    );
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("WSL fixture with spaces");
    let agent = dir.path().join("fresh agent");
    std::fs::create_dir(&project).unwrap();
    std::fs::create_dir(&agent).unwrap();
    let paths = Paths {
        agent: agent.clone(),
        desktop: dir.path().join("desktop"),
    };
    let cmd = runtime.rpc_command(&paths, &project, None).unwrap();
    let args = cmd
        .get_args()
        .map(|s| s.to_str().unwrap())
        .collect::<Vec<_>>();
    let response = detect::output_with_input(
        cmd.get_program(),
        &args,
        Duration::from_secs(35),
        Some(b"{\"type\":\"get_state\",\"id\":\"smoke\"}\n"),
    )
    .unwrap();
    let state = response
        .lines()
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
        .find(|r| r["id"] == "smoke")
        .expect("Worker must answer the host get_state");
    assert_eq!(state["success"], true);
}
