use std::{ffi::OsStr, process::Command};

pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let cmd = Command::new(program);
    #[cfg(target_os = "linux")]
    if linux::private_default() {
        let mut cmd = cmd;
        cmd.env_remove(linux::THREADS).env_remove(linux::OWNER);
        return cmd;
    }
    cmd
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::{
        env,
        os::unix::process::CommandExt,
        path::Path,
        process::{self, Command},
        sync::atomic::{AtomicBool, Ordering},
    };

    pub(super) const THREADS: &str = "LP_NUM_THREADS";
    pub(super) const OWNER: &str = "PI_DESKTOP_LLVMPIPE_OWNER";
    static PRIVATE: AtomicBool = AtomicBool::new(false);

    pub(super) fn private_default() -> bool {
        PRIVATE.load(Ordering::Relaxed)
    }

    pub(crate) fn terminal(cmd: &mut portable_pty::CommandBuilder) {
        if private_default() {
            cmd.env_remove(THREADS);
            cmd.env_remove(OWNER);
        }
    }

    pub(crate) fn configure_software_x11() {
        let owner = process::id().to_string();
        if env::var_os(THREADS).is_some() {
            PRIVATE.store(
                env::var(OWNER).as_deref() == Ok(owner.as_str()),
                Ordering::Relaxed,
            );
            return;
        }
        if env::var_os("DISPLAY").is_none()
            || env::var_os("WAYLAND_DISPLAY").is_some()
            || env::var_os("WAYLAND_SOCKET").is_some()
        {
            return;
        }
        let forced = env::var("LIBGL_ALWAYS_SOFTWARE")
            .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
        if !forced && (Path::new("/dev/dri").exists() || Path::new("/dev/nvidiactl").exists()) {
            return;
        }
        // llvmpipe starts its workers during GL initialization. Re-exec with a private default
        // rather than mutating the environment while GTK or driver threads are running.
        if let Ok(exe) = env::current_exe() {
            let error = Command::new(exe)
                .args(env::args_os().skip(1))
                .env(THREADS, "1")
                .env(OWNER, owner)
                .exec();
            eprintln!("Cannot apply the software renderer thread default: {error}");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn software_default_stays_in_the_ui_and_user_overrides_reach_children() {
            const CASE: &str = "PI_TEST_SOFTWARE_THREADS";
            if let Ok(case) = env::var(CASE) {
                configure_software_x11();
                let private = case == "private";
                assert_eq!(private_default(), private);
                assert_eq!(env::var(THREADS).unwrap(), if private { "1" } else { "3" });
                let output = crate::child_process::command("/bin/sh")
                    .args(["-c", r#"printf '%s %s' "${LP_NUM_THREADS-unset}" "${PI_DESKTOP_LLVMPIPE_OWNER-unset}""#])
                    .output().unwrap();
                assert!(output.status.success());
                let expected = if private { "unset unset" } else { "3 unset" };
                assert_eq!(output.stdout, expected.as_bytes());
                let mut shell = portable_pty::CommandBuilder::new("/bin/sh");
                terminal(&mut shell);
                assert_eq!(
                    shell.get_env(THREADS),
                    (!private).then_some(std::ffi::OsStr::new("3"))
                );
                assert!(shell.get_env(OWNER).is_none());
                return;
            }
            for case in ["private", "user"] {
                let mut cmd = Command::new(env::current_exe().unwrap());
                cmd.args(["--exact", "child_process::linux::tests::software_default_stays_in_the_ui_and_user_overrides_reach_children"])
                    .env(CASE, case).env("DISPLAY", ":999").env("LIBGL_ALWAYS_SOFTWARE", "1")
                    .env_remove("WAYLAND_DISPLAY").env_remove("WAYLAND_SOCKET")
                    .env_remove(THREADS).env_remove(OWNER);
                if case == "user" {
                    cmd.env(THREADS, "3");
                }
                assert!(cmd.status().unwrap().success());
            }
        }
    }
}
