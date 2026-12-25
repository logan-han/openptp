//! Keeping the computer from going to sleep by itself while a transfer runs.
//!
//! - macOS: a power assertion against idle sleep. The display may still turn off, and closing the
//!   lid or choosing Sleep still works. `pmset -g assertions` shows it while a transfer runs.
//! - Linux: an inhibitor lock from systemd-logind for idling and sleeping, which GNOME, KDE and
//!   the others honour. Asking for sleep meanwhile names OpenPTP as the reason it has to wait.
//!   `systemd-inhibit --list` shows it. The lock is a file descriptor, so it can't outlive OpenPTP.
//!
//! None of this is worth failing a transfer for: what goes wrong is logged, and the transfer runs
//! without it.

use tracing::{debug, warn};

/// Holds off idle sleep until it is dropped.
#[derive(Debug)]
pub(crate) struct KeepAwake {
    /// `None` when the system wouldn't give one.
    _lock: Option<platform::Lock>,
}

impl KeepAwake {
    /// `why` is what the system shows people who ask what keeps the computer awake.
    pub(crate) async fn start(why: &str) -> KeepAwake {
        let lock = match platform::lock(why).await {
            Ok(lock) => {
                debug!(why, "keeping the computer awake");
                Some(lock)
            }
            Err(err) => {
                warn!(%err, "couldn't keep the computer awake; it may go to sleep meanwhile");
                None
            }
        };
        KeepAwake { _lock: lock }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use core_foundation::base::TCFType;
    use core_foundation::string::{CFString, CFStringRef};

    /// `kIOPMAssertPreventUserIdleSystemSleep`
    const PREVENT_IDLE_SLEEP: &str = "PreventUserIdleSystemSleep";
    /// `kIOPMAssertionLevelOn`
    const LEVEL_ON: u32 = 255;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: CFStringRef,
            level: u32,
            name: CFStringRef,
            id: *mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    /// The id of a power assertion.
    #[derive(Debug)]
    pub(super) struct Lock(u32);

    pub(super) async fn lock(why: &str) -> Result<Lock, String> {
        let kind = CFString::from_static_string(PREVENT_IDLE_SLEEP);
        let name = CFString::new(why);
        let mut id = 0u32;
        // SAFETY: both strings and `id` outlive the call, which copies what it keeps.
        let status = unsafe {
            IOPMAssertionCreateWithName(
                kind.as_concrete_TypeRef(),
                LEVEL_ON,
                name.as_concrete_TypeRef(),
                &mut id,
            )
        };
        if status == 0 {
            Ok(Lock(id))
        } else {
            Err(format!(
                "IOPMAssertionCreateWithName answered {status:#010x}"
            ))
        }
    }

    impl Drop for Lock {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an assertion this process created and hasn't released yet.
            unsafe { IOPMAssertionRelease(self.0) };
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::time::Duration;

    use zbus::zvariant::OwnedFd;

    /// A transfer never waits longer than this for the lock.
    const PATIENCE: Duration = Duration::from_secs(2);

    /// Closing the descriptor gives the lock back.
    #[derive(Debug)]
    pub(super) struct Lock(#[allow(dead_code)] OwnedFd);

    pub(super) async fn lock(why: &str) -> Result<Lock, String> {
        tokio::time::timeout(PATIENCE, inhibit(why))
            .await
            .map_err(|_| "systemd-logind didn't answer in time".to_string())?
            .map(Lock)
            .map_err(|err| err.to_string())
    }

    async fn inhibit(why: &str) -> zbus::Result<OwnedFd> {
        let bus = zbus::Connection::system().await?;
        let reply = bus
            .call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "Inhibit",
                &("idle:sleep", "OpenPTP", why, "block"),
            )
            .await?;
        reply.body().deserialize()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    #[derive(Debug)]
    pub(super) struct Lock;

    pub(super) async fn lock(_why: &str) -> Result<Lock, String> {
        Err("not supported on this system".to_string())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn assertions() -> String {
        let output = std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[tokio::test]
    async fn holds_off_idle_sleep_until_dropped() {
        let why = format!("OpenPTP test {}", std::process::id());
        let awake = KeepAwake::start(&why).await;
        let held = assertions();
        let line = held
            .lines()
            .find(|line| line.contains(&why))
            .unwrap_or_else(|| panic!("not in {held}"));
        assert!(line.contains("PreventUserIdleSystemSleep"), "{line}");
        drop(awake);
        assert!(!assertions().contains(&why));
    }
}
