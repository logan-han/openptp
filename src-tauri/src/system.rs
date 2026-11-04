//! Describing the computer for the diagnostics view.

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tracing::debug;

/// `sw_vers` answers instantly; anything slower is stuck and gets killed.
const TOOL_TIMEOUT: Duration = Duration::from_secs(3);

/// OS name and version, e.g. "macOS 26.1 (25B78)" or "Ubuntu 24.04.1 LTS (Linux 6.8.0-45-generic)".
/// Falls back to the OS family when the details can't be read.
pub async fn os_description() -> String {
    if cfg!(target_os = "macos") {
        let output = tool_output("/usr/bin/sw_vers").await;
        output
            .as_deref()
            .and_then(parse_sw_vers)
            .unwrap_or_else(|| "macOS".to_string())
    } else if cfg!(target_os = "linux") {
        let mut release = read_text("/etc/os-release").await;
        if release.is_none() {
            release = read_text("/usr/lib/os-release").await;
        }
        let name = release
            .as_deref()
            .and_then(parse_os_release)
            .unwrap_or_else(|| "Linux".to_string());
        let kernel = read_text("/proc/sys/kernel/osrelease")
            .await
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        match kernel {
            Some(kernel) => format!("{name} (Linux {kernel})"),
            None => name,
        }
    } else {
        std::env::consts::OS.to_string()
    }
}

/// Standard output of `program` when it runs successfully within [`TOOL_TIMEOUT`].
async fn tool_output(program: &str) -> Option<String> {
    let run = Command::new(program)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(TOOL_TIMEOUT, run).await {
        Ok(Ok(output)) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        Ok(Ok(output)) => {
            debug!(program, status = %output.status, "the tool failed");
            None
        }
        Ok(Err(err)) => {
            debug!(program, error = %err, "couldn't run the tool");
            None
        }
        Err(_) => {
            debug!(program, "the tool didn't finish in time");
            None
        }
    }
}

async fn read_text(path: &'static str) -> Option<String> {
    tokio::task::spawn_blocking(move || std::fs::read_to_string(path))
        .await
        .ok()?
        .ok()
}

/// "macOS 26.1 (25B78)" from `sw_vers` output (`ProductName:`, `ProductVersion:`,
/// `BuildVersion:` lines). `None` without a version.
fn parse_sw_vers(output: &str) -> Option<String> {
    let field = |key: &str| {
        output.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            (name.trim() == key && !value.is_empty()).then_some(value)
        })
    };
    let version = field("ProductVersion")?;
    let name = field("ProductName").unwrap_or("macOS");
    Some(match field("BuildVersion") {
        Some(build) => format!("{name} {version} ({build})"),
        None => format!("{name} {version}"),
    })
}

/// The distribution from an os-release file: `PRETTY_NAME`, else `NAME` plus `VERSION` (or
/// `VERSION_ID`). `None` when neither is there.
fn parse_os_release(contents: &str) -> Option<String> {
    let fields: HashMap<&str, String> = contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim(), unquote(value.trim())))
        .collect();
    let field = |key: &str| {
        fields
            .get(key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    if let Some(pretty) = field("PRETTY_NAME") {
        return Some(pretty.to_string());
    }
    let name = field("NAME")?;
    Some(match field("VERSION").or_else(|| field("VERSION_ID")) {
        Some(version) => format!("{name} {version}"),
        None => name.to_string(),
    })
}

/// os-release values use shell quoting: "double" (backslash escapes), 'single' (literal) or bare.
fn unquote(raw: &str) -> String {
    if let Some(inner) = raw
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        let mut text = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(escaped) = chars.next() {
                    text.push(escaped);
                }
            } else {
                text.push(c);
            }
        }
        text
    } else if let Some(inner) = raw
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        inner.to_string()
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_from_sw_vers() {
        let output = "ProductName:\t\tmacOS\nProductVersion:\t\t26.1\nBuildVersion:\t\t25B78\n";
        assert_eq!(parse_sw_vers(output).as_deref(), Some("macOS 26.1 (25B78)"));

        let old = "ProductName:\tMac OS X\nProductVersion:\t10.15.7\n";
        assert_eq!(parse_sw_vers(old).as_deref(), Some("Mac OS X 10.15.7"));

        assert_eq!(parse_sw_vers("ProductName: macOS\n"), None);
        assert_eq!(parse_sw_vers(""), None);
    }

    #[test]
    fn linux_pretty_name() {
        let ubuntu = r#"PRETTY_NAME="Ubuntu 24.04.1 LTS"
NAME="Ubuntu"
VERSION_ID="24.04"
VERSION="24.04.1 LTS (Noble Numbat)"
ID=ubuntu
"#;
        assert_eq!(
            parse_os_release(ubuntu).as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
    }

    #[test]
    fn linux_name_and_version_without_pretty_name() {
        let fedora = "# comment\nNAME=Fedora Linux\nVERSION_ID=41\n";
        assert_eq!(parse_os_release(fedora).as_deref(), Some("Fedora Linux 41"));

        let with_version = "NAME='Debian GNU/Linux'\nVERSION=\"12 (bookworm)\"\nVERSION_ID=12\n";
        assert_eq!(
            parse_os_release(with_version).as_deref(),
            Some("Debian GNU/Linux 12 (bookworm)")
        );

        let arch = "NAME=\"Arch Linux\"\nPRETTY_NAME=\"\"\nID=arch\n";
        assert_eq!(parse_os_release(arch).as_deref(), Some("Arch Linux"));

        assert_eq!(parse_os_release("ID=mystery\n"), None);
        assert_eq!(parse_os_release(""), None);
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(unquote(r#""Say \"hi\" \\o/""#), r#"Say "hi" \o/"#);
        assert_eq!(unquote(r"'C:\literal'"), r"C:\literal");
        assert_eq!(unquote("bare"), "bare");
        assert_eq!(unquote("\""), "\"");
        assert_eq!(unquote("\"\""), "");
    }

    #[tokio::test]
    async fn describes_this_computer() {
        let description = os_description().await;
        assert!(!description.trim().is_empty());
        if cfg!(target_os = "macos") {
            assert!(description.starts_with("macOS") || description.starts_with("Mac OS"));
        }
    }
}
