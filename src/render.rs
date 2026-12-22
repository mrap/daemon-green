//! Pure unit/plist renderers. No OS calls → compiled + unit-tested on every
//! platform (so the macOS plist is tested on Linux CI and vice-versa).

use crate::ServiceSpec;

/// The stop timeout in whole seconds: rounded up, at least 1, at most
/// `u32::MAX` (a valid plist integer and within systemd's range).
#[cfg(any(test, target_os = "macos", target_os = "linux"))]
fn exit_timeout_secs(spec: &ServiceSpec) -> Option<u64> {
    spec.exit_timeout.map(|d| {
        let whole = d.as_secs().saturating_add(u64::from(d.subsec_nanos() > 0));
        whole.clamp(1, u64::from(u32::MAX))
    })
}

/// XML-escape a string for inclusion in a plist `<string>` value.
#[cfg(any(test, target_os = "macos"))]
fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Render the macOS launchd LaunchAgent plist.
///
/// Critical invariants (see daemon-abstraction design):
/// - **NO `SessionCreate`** — it detaches the job from the Aqua login session and
///   BLOCKS the login keychain (verified rc=36). A plain gui/<uid> agent inherits it.
/// - The program is `ProgramArguments[0]` **directly** (absolute path), never a
///   `bash -c` wrapper, to keep the keychain-ACL identity clean.
#[cfg(any(test, target_os = "macos"))]
pub fn launchd_plist(spec: &ServiceSpec) -> String {
    let mut s = String::new();
    s.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    s.push_str("<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n");
    s.push_str("<plist version=\"1.0\">\n<dict>\n");
    s.push_str(&format!(
        "    <key>Label</key>\n    <string>{}</string>\n",
        xml(&spec.label)
    ));

    s.push_str("    <key>ProgramArguments</key>\n    <array>\n");
    s.push_str(&format!(
        "        <string>{}</string>\n",
        xml(&spec.program.to_string_lossy())
    ));
    for a in &spec.args {
        s.push_str(&format!("        <string>{}</string>\n", xml(a)));
    }
    s.push_str("    </array>\n");

    if !spec.associated_bundle_identifiers.is_empty() {
        s.push_str("    <key>AssociatedBundleIdentifiers</key>\n    <array>\n");
        for identifier in &spec.associated_bundle_identifiers {
            s.push_str(&format!("        <string>{}</string>\n", xml(identifier)));
        }
        s.push_str("    </array>\n");
    }

    if let Some(wd) = &spec.working_dir {
        s.push_str(&format!(
            "    <key>WorkingDirectory</key>\n    <string>{}</string>\n",
            xml(&wd.to_string_lossy())
        ));
    }

    if !spec.env.is_empty() {
        s.push_str("    <key>EnvironmentVariables</key>\n    <dict>\n");
        for (k, v) in &spec.env {
            s.push_str(&format!(
                "        <key>{}</key>\n        <string>{}</string>\n",
                xml(k),
                xml(v)
            ));
        }
        s.push_str("    </dict>\n");
    }

    if spec.run_at_load {
        s.push_str("    <key>RunAtLoad</key>\n    <true/>\n");
    }
    if spec.keep_alive {
        // Restart on crash, not on a clean (manual) stop.
        s.push_str("    <key>KeepAlive</key>\n    <dict>\n");
        s.push_str("        <key>SuccessfulExit</key>\n        <false/>\n");
        s.push_str("    </dict>\n");
    }

    if let Some(lp) = &spec.log_path {
        let p = xml(&lp.to_string_lossy());
        s.push_str(&format!(
            "    <key>StandardOutPath</key>\n    <string>{p}</string>\n"
        ));
        s.push_str(&format!(
            "    <key>StandardErrorPath</key>\n    <string>{p}</string>\n"
        ));
    }
    s.push_str(&format!(
        "    <key>ProcessType</key>\n    <string>{}</string>\n",
        spec.process_type.as_str()
    ));
    if let Some(secs) = exit_timeout_secs(spec) {
        s.push_str(&format!(
            "    <key>ExitTimeOut</key>\n    <integer>{secs}</integer>\n"
        ));
    }
    // NOTE: intentionally NO <key>SessionCreate</key>.
    s.push_str("</dict>\n</plist>\n");
    s
}

/// Render the Linux `systemd --user` `.service` unit.
#[cfg(any(test, target_os = "linux"))]
pub fn systemd_unit(spec: &ServiceSpec) -> String {
    let mut exec = spec.program.to_string_lossy().to_string();
    for a in &spec.args {
        exec.push(' ');
        if a.contains(char::is_whitespace) {
            exec.push('"');
            exec.push_str(a);
            exec.push('"');
        } else {
            exec.push_str(a);
        }
    }
    let mut s = String::new();
    s.push_str("[Unit]\n");
    s.push_str(&format!("Description={}\n", spec.label));
    s.push_str("After=network-online.target\nWants=network-online.target\n");
    s.push_str("StartLimitIntervalSec=60\nStartLimitBurst=5\n\n");

    s.push_str("[Service]\nType=simple\n");
    s.push_str(&format!("ExecStart={exec}\n"));
    if let Some(wd) = &spec.working_dir {
        s.push_str(&format!("WorkingDirectory={}\n", wd.to_string_lossy()));
    }
    for (k, v) in &spec.env {
        s.push_str(&format!("Environment={k}={v}\n"));
    }
    if spec.keep_alive {
        s.push_str("Restart=always\nRestartSec=2\n");
    }
    if let Some(secs) = exit_timeout_secs(spec) {
        s.push_str(&format!("TimeoutStopSec={secs}\n"));
    }
    if let Some(lp) = &spec.log_path {
        let p = lp.to_string_lossy();
        s.push_str(&format!(
            "StandardOutput=append:{p}\nStandardError=append:{p}\n"
        ));
    }
    s.push('\n');

    s.push_str("[Install]\n");
    if spec.run_at_load {
        s.push_str("WantedBy=default.target\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ServiceSpec;

    fn spec() -> ServiceSpec {
        ServiceSpec::new("com.example.daemon", "/usr/local/bin/exampled")
            .arg("serve")
            .env("EX_DIR", "/home/x")
            .log_path("/tmp/ex.log")
    }

    #[test]
    fn launchd_has_no_sessioncreate_and_direct_program() {
        let p = launchd_plist(&spec());
        assert!(
            !p.contains("SessionCreate"),
            "plist MUST NOT contain SessionCreate; got:\n{p}"
        );
        assert!(
            p.contains("<string>/usr/local/bin/exampled</string>"),
            "direct program; got:\n{p}"
        );
        assert!(!p.contains("bash"), "no bash wrapper; got:\n{p}");
        assert!(p.contains("<key>Label</key>"));
        assert!(p.contains("<string>com.example.daemon</string>"));
        assert!(p.contains("EX_DIR"));
        assert!(p.contains("RunAtLoad"));
        assert!(p.contains("KeepAlive"));
        assert!(p.contains("StandardOutPath"));
    }

    #[test]
    fn launchd_escapes_xml_in_values() {
        let s = ServiceSpec::new("com.x", "/bin/x").env("Q", "a&b<c>");
        let p = launchd_plist(&s);
        assert!(
            p.contains("a&amp;b&lt;c&gt;"),
            "values must be XML-escaped; got:\n{p}"
        );
    }

    #[test]
    fn launchd_omits_empty_associated_bundle_identifiers() {
        let p = launchd_plist(&spec());
        assert!(
            !p.contains("AssociatedBundleIdentifiers"),
            "empty association must be omitted; got:\n{p}"
        );
    }

    #[test]
    fn launchd_renders_escaped_associated_bundle_identifiers() {
        let s = spec().associated_bundle_identifiers(["com.example.owner", "com.x&<>"]);
        let p = launchd_plist(&s);
        let expected = "    <key>AssociatedBundleIdentifiers</key>\n    <array>\n        <string>com.example.owner</string>\n        <string>com.x&amp;&lt;&gt;</string>\n    </array>\n";
        assert!(
            p.contains(expected),
            "association must render as an escaped array; got:\n{p}"
        );
    }

    #[test]
    fn systemd_ignores_associated_bundle_identifiers() {
        let base = systemd_unit(&spec());
        let associated = systemd_unit(&spec().associated_bundle_identifiers(["com.example.owner"]));
        assert_eq!(
            base, associated,
            "Linux output must not contain macOS-only fields"
        );
    }

    #[test]
    fn systemd_has_execstart_restart_and_wantedby() {
        let u = systemd_unit(&spec());
        assert!(
            u.contains("ExecStart=/usr/local/bin/exampled serve"),
            "got:\n{u}"
        );
        assert!(u.contains("Restart=always"), "got:\n{u}");
        assert!(u.contains("WantedBy=default.target"), "got:\n{u}");
        assert!(u.contains("Environment=EX_DIR=/home/x"), "got:\n{u}");
        assert!(u.contains("StartLimitBurst=5"), "got:\n{u}");
    }

    #[test]
    fn keep_alive_false_omits_restart_directives() {
        let s = spec().keep_alive(false);
        assert!(!systemd_unit(&s).contains("Restart=always"));
        let p = launchd_plist(&s);
        assert!(!p.contains("KeepAlive"));
    }

    #[test]
    fn default_process_type_is_background() {
        let p = launchd_plist(&spec());
        assert!(
            p.contains("<key>ProcessType</key>\n    <string>Background</string>"),
            "default ProcessType must render as Background for backward compat; got:\n{p}"
        );
    }

    #[test]
    fn process_type_standard_renders_standard() {
        use crate::ProcessType;
        let s = spec().process_type(ProcessType::Standard);
        let p = launchd_plist(&s);
        assert!(
            p.contains("<key>ProcessType</key>\n    <string>Standard</string>"),
            "ProcessType::Standard must render as Standard; got:\n{p}"
        );
        assert!(
            !p.contains("<string>Background</string>"),
            "must not also render Background; got:\n{p}"
        );
    }

    /// harnesskill1222 (hex, 2026-12-22): with no ExitTimeOut key launchd on
    /// that Mac SIGKILLed the hex harness 5 s after SIGTERM, mid-drain, though
    /// its shutdown needs up to 20 s. A set stop timeout must reach launchd and
    /// systemd; an unset one must add no key, so other callers keep the default.
    #[test]
    fn exit_timeout_renders_only_when_set() {
        let set = spec().exit_timeout(std::time::Duration::from_secs(25));
        let p = launchd_plist(&set);
        assert!(
            p.contains("    <key>ExitTimeOut</key>\n    <integer>25</integer>\n"),
            "a set stop timeout must render as ExitTimeOut; got:\n{p}"
        );
        let u = systemd_unit(&set);
        assert!(
            u.contains("TimeoutStopSec=25\n"),
            "a set stop timeout must render as TimeoutStopSec; got:\n{u}"
        );
        let huge = spec().exit_timeout(std::time::Duration::MAX);
        assert!(
            launchd_plist(&huge).contains("<integer>4294967295</integer>"),
            "a huge stop timeout must clamp, never wrap to 1 s"
        );
        let unset = spec();
        assert!(!launchd_plist(&unset).contains("ExitTimeOut"));
        assert!(!systemd_unit(&unset).contains("TimeoutStopSec"));
    }
}
