//! Anti-cheat blocklist and strict per-process allowlist guardrails for Mode B
//! DLL hook injection.
//!
//! Vellum never injects globally. Injection is only permitted into an
//! explicitly allowlisted `.exe` process after the user has acknowledged the
//! anti-cheat risk warning, and processes matching the hardcoded anti-cheat
//! blocklist are unconditionally refused.

use std::fmt;

/// Pattern rule used by the hardcoded anti-cheat blocklist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockPattern {
    Exact(&'static str),
    Prefix(&'static str),
}

impl BlockPattern {
    fn label(self) -> &'static str {
        match self {
            Self::Exact(s) | Self::Prefix(s) => s,
        }
    }

    fn matches(self, normalized_exe: &str) -> bool {
        match self {
            Self::Exact(exact) => normalized_exe == exact,
            Self::Prefix(prefix) => normalized_exe.starts_with(prefix),
        }
    }
}

/// Hardcoded, non-overridable anti-cheat & competitive title blocklist.
/// All entries are matched case-insensitively against the normalized `.exe`
/// filename.
const ANTI_CHEAT_BLOCKLIST: &[BlockPattern] = &[
    BlockPattern::Prefix("vanguard"),
    BlockPattern::Prefix("vgc"),
    BlockPattern::Prefix("vgtray"),
    BlockPattern::Prefix("easyanticheat"),
    BlockPattern::Prefix("beservice"),
    BlockPattern::Prefix("battleye"),
    BlockPattern::Prefix("faceit"),
    BlockPattern::Prefix("ricochet"),
    BlockPattern::Exact("cs2.exe"),
    BlockPattern::Prefix("valorant"),
    BlockPattern::Prefix("fortnite"),
    BlockPattern::Prefix("r5apex"),
    BlockPattern::Prefix("cod"),
    BlockPattern::Prefix("pubg"),
    BlockPattern::Prefix("tslgame"),
    BlockPattern::Prefix("rainbowsix"),
    BlockPattern::Prefix("overwatch"),
    BlockPattern::Prefix("nprotect"),
    BlockPattern::Prefix("gameguard"),
    BlockPattern::Prefix("xigncode"),
    BlockPattern::Prefix("mhyprot"),
    BlockPattern::Prefix("hoyokprotect"),
    BlockPattern::Prefix("sguard"),
    BlockPattern::Prefix("ace-base"),
];

/// Errors returned when a target process fails Mode B injection guardrails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuardrailError {
    EmptyProcessName,
    InvalidExecutableExtension {
        process_name: String,
    },
    BlockedByAntiCheat {
        process_name: String,
        matched_rule: &'static str,
    },
    RiskWarningNotAcknowledged,
    NotInAllowlist {
        process_name: String,
    },
}

impl fmt::Display for GuardrailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyProcessName => write!(f, "target process name is empty"),
            Self::InvalidExecutableExtension { process_name } => {
                write!(f, "target process '{process_name}' must be an .exe filename")
            }
            Self::BlockedByAntiCheat {
                process_name,
                matched_rule,
            } => write!(
                f,
                "injection refused: '{process_name}' is protected by hardcoded anti-cheat rule '{matched_rule}'"
            ),
            Self::RiskWarningNotAcknowledged => {
                write!(f, "injection refused: user has not acknowledged the anti-cheat risk warning")
            }
            Self::NotInAllowlist { process_name } => {
                write!(f, "injection refused: '{process_name}' is not in the explicit Mode B allowlist")
            }
        }
    }
}

impl std::error::Error for GuardrailError {}

/// Extracts the basename (if a path is provided), trims whitespace, and
/// converts to ASCII lowercase.
pub fn normalize_process_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let basename = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    basename.to_ascii_lowercase()
}

/// Checks whether `process_name` matches the hardcoded anti-cheat blocklist.
///
/// Returns `Some(matched_rule)` if blocked, or `None` if not on the blocklist.
pub fn check_anticheat_blocklist(process_name: &str) -> Option<&'static str> {
    let normalized = normalize_process_name(process_name);
    if normalized.is_empty() {
        return None;
    }
    ANTI_CHEAT_BLOCKLIST
        .iter()
        .find(|rule| rule.matches(&normalized))
        .map(|rule| rule.label())
}

/// Strict per-process allowlist policy for Mode B DLL injection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowlistPolicy {
    pub user_acknowledged_risk: bool,
    allowed_executables: Vec<String>,
}

impl AllowlistPolicy {
    /// Builds a new allowlist policy from user acknowledgement state and
    /// explicitly allowlisted `.exe` names.
    pub fn new<I, S>(user_acknowledged_risk: bool, allowed_executables: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut normalized: Vec<String> = allowed_executables
            .into_iter()
            .map(|s| normalize_process_name(s.as_ref()))
            .filter(|s| !s.is_empty() && s.ends_with(".exe"))
            .collect();
        normalized.sort();
        normalized.dedup();
        Self {
            user_acknowledged_risk,
            allowed_executables: normalized,
        }
    }

    /// Returns the normalized allowlisted `.exe` names.
    pub fn allowed_executables(&self) -> &[String] {
        &self.allowed_executables
    }

    /// Validates that `process_name` is safe and explicitly permitted for
    /// Mode B DLL injection.
    ///
    /// Order of checks:
    /// 1. Non-empty `.exe` filename.
    /// 2. Hardcoded anti-cheat blocklist (unconditional refusal).
    /// 3. User anti-cheat risk acknowledgement.
    /// 4. Explicit per-process allowlist membership.
    pub fn validate_target(&self, process_name: &str) -> Result<String, GuardrailError> {
        let normalized = normalize_process_name(process_name);
        if normalized.is_empty() {
            return Err(GuardrailError::EmptyProcessName);
        }
        if !normalized.ends_with(".exe") {
            return Err(GuardrailError::InvalidExecutableExtension {
                process_name: normalized,
            });
        }
        if let Some(matched_rule) = check_anticheat_blocklist(&normalized) {
            return Err(GuardrailError::BlockedByAntiCheat {
                process_name: normalized,
                matched_rule,
            });
        }
        if !self.user_acknowledged_risk {
            return Err(GuardrailError::RiskWarningNotAcknowledged);
        }
        if !self.allowed_executables.iter().any(|entry| entry == &normalized) {
            return Err(GuardrailError::NotInAllowlist {
                process_name: normalized,
            });
        }
        Ok(normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths_and_case() {
        assert_eq!(
            normalize_process_name(r"  C:\Program Files\Game\MyGame.EXE  "),
            "mygame.exe"
        );
        assert_eq!(
            normalize_process_name("/opt/games/HollowKnight.Exe"),
            "hollowknight.exe"
        );
    }

    #[test]
    fn blocks_all_required_anticheat_and_competitive_processes() {
        let blocked = [
            "vanguard.exe",
            "VanguardTray.exe",
            "vgc.exe",
            "vgtray.exe",
            "EasyAntiCheat.exe",
            "EasyAntiCheat_EOS.exe",
            "BEService.exe",
            "BEService_x64.exe",
            "BattlEye.exe",
            "FACEIT.exe",
            "faceitclient.exe",
            "Ricochet.exe",
            "cs2.exe",
            "CS2.EXE",
            "VALORANT-Win64-Shipping.exe",
            "valorant.exe",
            "FortniteClient-Win64-Shipping.exe",
            "r5apex.exe",
            "r5apex_dx12.exe",
            "cod.exe",
            "codmw2.exe",
        ];

        // Even if the user acknowledged risk AND explicitly added them to the allowlist,
        // the hardcoded anti-cheat blocklist must still refuse injection.
        let policy = AllowlistPolicy::new(true, blocked);
        for proc_name in blocked {
            let err = policy
                .validate_target(proc_name)
                .expect_err(&format!("{proc_name} must be blocked"));
            assert!(
                matches!(err, GuardrailError::BlockedByAntiCheat { .. }),
                "expected BlockedByAntiCheat for {proc_name}, got {err:?}"
            );
        }
    }

    #[test]
    fn refuses_when_risk_warning_not_acknowledged() {
        let policy = AllowlistPolicy::new(false, ["eldenring.exe"]);
        let err = policy.validate_target("eldenring.exe").unwrap_err();
        assert_eq!(err, GuardrailError::RiskWarningNotAcknowledged);
    }

    #[test]
    fn refuses_unlisted_processes_never_injects_globally() {
        let policy = AllowlistPolicy::new(true, ["eldenring.exe"]);
        let err = policy.validate_target("notepad.exe").unwrap_err();
        assert_eq!(
            err,
            GuardrailError::NotInAllowlist {
                process_name: "notepad.exe".to_string()
            }
        );

        let empty_policy = AllowlistPolicy::new(true, Vec::<String>::new());
        assert!(matches!(
            empty_policy.validate_target("eldenring.exe"),
            Err(GuardrailError::NotInAllowlist { .. })
        ));
    }

    #[test]
    fn allows_explicitly_allowlisted_exe_with_acknowledgement() {
        let policy = AllowlistPolicy::new(true, [r"C:\Games\EldenRing\eldenring.exe"]);
        let ok = policy.validate_target("ELDENRING.EXE").unwrap();
        assert_eq!(ok, "eldenring.exe");
    }

    #[test]
    fn rejects_empty_and_non_exe_targets() {
        let policy = AllowlistPolicy::new(true, ["eldenring.exe"]);
        assert_eq!(policy.validate_target("   "), Err(GuardrailError::EmptyProcessName));
        assert!(matches!(
            policy.validate_target("eldenring"),
            Err(GuardrailError::InvalidExecutableExtension { .. })
        ));
    }
}
