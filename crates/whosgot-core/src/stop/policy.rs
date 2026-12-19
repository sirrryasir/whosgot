//! Who may override which refusal (spec 9.6 table, 7.4).

use super::RefusalCode;
use crate::engine::{Caller, CallerKind};

impl RefusalCode {
    /// No flag or privilege lifts this code (or, for `too-many`, force does not).
    pub fn is_hard(self) -> bool {
        matches!(
            self,
            RefusalCode::RulesUnavailable
                | RefusalCode::UnknownOwner
                | RefusalCode::SelfProcess
                | RefusalCode::Init
                | RefusalCode::Boundary
                | RefusalCode::OutOfScope
                | RefusalCode::TooMany
        )
    }

    /// Whether `caller` with `force` (`--force` on the CLI) may go ahead despite this code.
    /// MCP never overrides (7.4 rule 4). The TUI has no `--force`; elevated, it may stop
    /// other users' processes and what the OS refused before. `too-many` is lifted by
    /// `--many`, not by force. A boundary process is never stoppable (10.7).
    pub fn overridable_by(self, caller: &Caller, force: bool) -> bool {
        let cli = matches!(caller.kind, CallerKind::Cli);
        let tui = matches!(caller.kind, CallerKind::Tui);
        match self {
            RefusalCode::RulesUnavailable
            | RefusalCode::UnknownOwner
            | RefusalCode::SelfProcess
            | RefusalCode::Init
            | RefusalCode::Boundary
            | RefusalCode::OutOfScope
            | RefusalCode::TooMany => false,
            // `critical` also needs a typed port confirmation; the CLI asks for it.
            RefusalCode::Critical
            | RefusalCode::Protected
            | RefusalCode::ServiceManaged
            | RefusalCode::SystemPort => cli && force,
            // The TUI's way past it is restarting elevated (4.5 `e`, 4.12).
            RefusalCode::OtherUser => caller.elevated && ((cli && force) || tui),
            RefusalCode::NeedsElevation => (cli || tui) && caller.elevated,
        }
    }
}
