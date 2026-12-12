//! Spawn children with no console window on Windows.
//!
//! Packaged OpenPal builds are GUI-subsystem (`windows_subsystem = "windows"`
//! in `crates/app/src/main.rs`), so the app has no console of its own. Every
//! console-subsystem child it spawns — the bundled `llama-server`, the
//! `--list-devices`/`--help`/`--version` probes, `icacls` on the Portable
//! build's first launch, `powershell` for Wake-on-LAN — would otherwise get a
//! console window of its own: a flash for a short probe, and a window that
//! stays for as long as the engine runs. Closing that window kills the model
//! session, so it is never safe for the user to close it.
//!
//! `CREATE_NO_WINDOW` suppresses it. The flag exists only on Windows, so each
//! impl keeps the call behind `#[cfg(windows)]`; the call sites apply
//! [`HideConsole::hide_console`] unconditionally, and off Windows it is a
//! no-op. That lets platform-agnostic modules (`crates/app/src/portable.rs`)
//! keep their runtime `cfg!(windows)` style instead of growing `#[cfg]`s.
//!
//! Do not apply this to GUI-subsystem children (the app's own re-launches in
//! `factory_reset.rs`/`update_portable.rs`, or `explorer` on Windows): they
//! never open a console window in the first place.

/// Spawn a child without a console window. No-op off Windows.
pub trait HideConsole {
    /// Apply the platform's "no console window" creation flag, if any.
    fn hide_console(&mut self) -> &mut Self;
}

/// The process is a console application that is being run without a console
/// window: no console handles, and no window even if the parent has none.
/// Ignored by Windows for a non-console child, which is why GUI children are
/// safe to leave untouched.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

impl HideConsole for std::process::Command {
    fn hide_console(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }
}

impl HideConsole for tokio::process::Command {
    fn hide_console(&mut self) -> &mut Self {
        // tokio re-exposes the same flag (and ORs in
        // CREATE_UNICODE_ENVIRONMENT itself); use it rather than
        // `as_std_mut()` so the flag survives tokio's own spawn path.
        #[cfg(windows)]
        {
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::HideConsole;

    /// A program that exists and exits 0 on every platform this crate builds
    /// for (`cmd` twice, rather than a shell, so the Windows arm is testable
    /// on a Windows dev box — PR CI only runs the no-op Linux arm).
    fn trivial() -> (&'static str, &'static [&'static str]) {
        if cfg!(windows) {
            ("cmd", &["/C", "exit", "0"])
        } else {
            ("true", &[])
        }
    }

    #[test]
    fn hiding_the_console_leaves_a_std_command_runnable() {
        let (program, args) = trivial();
        let output = std::process::Command::new(program)
            .hide_console()
            .args(args)
            .output()
            .expect("spawn a trivial child");
        assert!(output.status.success());
    }

    #[tokio::test]
    async fn hiding_the_console_leaves_a_tokio_command_runnable() {
        let (program, args) = trivial();
        let output = tokio::process::Command::new(program)
            .hide_console()
            .args(args)
            .output()
            .await
            .expect("spawn a trivial child");
        assert!(output.status.success());
    }
}
